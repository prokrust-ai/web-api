import { expect, test, type Page, type Route } from '@playwright/test'
import { mockApi, resource } from './mock-api'

const access = { id: 'a'.repeat(64), namespace: 'team-a', service_account: 'editor' }
const target = { namespace: 'team-a', name: 'online', uid: 'online-uid', revisionDigest: 'current' }
const service = '**/prokrust.api.v1alpha1.PlaygroundService/'
const metadata = {
  entityDatatype: 'INT64',
  temporal: true,
  completeThroughNs: '1767225600000000000',
  tables: [
    {
      alias: 'events',
      maxRows: 1,
      columns: [
        { name: 'id', role: 'key', physicalType: 'Int64' },
        { name: 'ts', role: 'time', physicalType: 'TimestampNanosecondUtc' },
        { name: 'source', role: 'relation', destination: 'nodes', physicalType: 'Int64' },
        { name: 'target', role: 'relation', destination: 'targets', physicalType: 'Int64' },
      ],
    },
  ],
}
const key = (value: string) => ({ type: 'Int64', value })
const entityId = '9007199254740993'
const timestampNs = '1767225599123456789'
const row = (targets: string[]) => ({
  entityKey: key(entityId),
  observationTimeNs: timestampNs,
  forecastWindows: [],
  prediction: {
    kind: 'links',
    value: targets.map((value, i) => ({ key: key(value), rank: i + 1, score: 0.8 - i * 0.12 })),
  },
})

async function fixture(
  page: Page,
  predict: (route: Route) => Promise<void>,
  description: object = metadata,
  enabled = true,
) {
  const { records } = await mockApi(page, (headers) => headers['x-prokrust-context'] === access.id)
  await page.route('**/auth/providers', (route) =>
    route.fulfill({ json: { providers: [{ id: 'ory', login_url: '/auth/login/ory' }] } }),
  )
  await page.route('**/auth/session', (route) =>
    route.fulfill({
      json: {
        identity: {
          provider: 'ory',
          subject: 'playground',
          email: 'user@example.test',
          groups: [],
        },
        contexts: [access],
        expires_in_seconds: 3600,
      },
    }),
  )
  const query = records.PredictionQuery![0]!
  query.status.canonicalPql = 'PREDICT targets.id FOR EACH nodes.id'
  const endpoint = resource(target.name, {
    modelSource: {
      kind: 'Model',
      name: 'revenue-model',
      expected: { producerUid: 'revenue-model-uid' },
    },
    deploymentMode: 'Standard',
  })
  Object.assign(endpoint.status, {
    inferenceServiceRef: { kind: 'InferenceService', name: target.name, uid: 'service-uid' },
    desiredRevisionDigest: 'current',
    availableRevisionDigest: 'current',
  })
  records.InferenceEndpoint = [endpoint]
  const calls: object[] = []
  await page.route('**/ui/config/playground.json', (route) => route.fulfill({ json: { enabled } }))
  await page.route(service + '*', async (route) => {
    expect(route.request().method()).toBe('POST')
    expect(route.request().headers()).toMatchObject({
      'x-prokrust-context': access.id,
      'x-prokrust-csrf': '1',
    })
    calls.push(route.request().postDataJSON())
    if (route.request().url().endsWith('/Describe')) return route.fulfill({ json: description })
    return predict(route)
  })
  await page.goto(
    '/ui/queries/existing-query/predictions/endpoint/online?queryUid=existing-query-uid&uid=online-uid',
  )
  await expect(page.getByRole('region', { name: 'Online inference' })).toBeVisible()
  const panel = page.getByRole('region', { name: 'Playground' })
  const toggle = panel.getByRole('button', { name: 'Playground' })
  return { calls, panel, toggle }
}

test('playground runs only on demand, keeps nanoseconds and compares event rankings', async ({
  page,
}) => {
  const baseline = row(['100', '200', '300'])
  const { calls, panel, toggle } = await fixture(page, (route) =>
    route.fulfill({
      json: {
        baseline,
        ...(route.request().postDataJSON().context
          ? { withEvent: row(['200', '400', '100']) }
          : {}),
      },
    }),
  )
  await expect(toggle).toHaveAttribute('aria-expanded', 'false')
  expect(calls).toEqual([])
  await toggle.click()
  const id = panel.getByLabel('Entity ID')
  await id.fill(entityId)
  const time = panel.getByLabel('Observation time (UTC)')
  await expect(time).toHaveValue('2026-01-01T00:00:00Z')
  await time.fill('2025-12-31T23:59:59.123456789Z')
  expect(calls).toEqual([target])
  await panel.getByText('Run prediction').click()
  const table = panel.getByRole('table')
  await expect(table).toContainText('200')
  expect(calls[1]).toEqual({ ...target, entityId, timestampNs })
  await panel.getByRole('checkbox', { name: 'Compare with an event', exact: true }).check()
  await expect(panel.getByRole('button', { name: 'Add row' })).toHaveCount(0)
  await expect(table).toHaveCount(0)
  const editor = panel.getByLabel('Event row (JSON)')
  await expect(editor).toHaveValue(/<new Int64 key>/)
  expect(JSON.parse(await editor.inputValue())).toMatchObject({ source: entityId, ts: timestampNs })
  await panel.getByText('Compare predictions').click()
  await expect(panel.getByRole('alert')).toContainText('Enter a value for id')
  const json =
    '{"id":9007199254740995,"ts":"1767225599123456789","source":"9007199254740993","target":25}'
  await editor.fill(json)
  await panel.getByText('Compare predictions').click()
  await expect(table).toContainText('Dropped')
  expect(calls[2]).toEqual({
    ...target,
    entityId,
    timestampNs,
    context: '{"events":[' + json + ']}',
  })
  for (const [value, change] of [
    ['100', 'Down 2'],
    ['200', 'Up 1'],
    ['400', 'New'],
    ['300', 'Dropped'],
  ])
    await expect(table.getByRole('row').filter({ hasText: value })).toContainText(change)
  await page.setViewportSize({ width: 390, height: 844 })
  expect(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await id.fill('2')
  await expect(table).toHaveCount(0)
  await page.reload()
  await expect(toggle).toHaveAttribute('aria-expanded', 'false')
  await toggle.click()
  await expect(id).toBeEmpty()
})

test('multiple events preserve exact keys and run as one comparison', async ({ page }) => {
  const { calls, panel, toggle } = await fixture(
    page,
    (route) => route.fulfill({ json: { baseline: row(['100']), withEvent: row(['200']) } }),
    { ...metadata, tables: [{ ...metadata.tables[0], maxRows: 2 }] },
  )
  await toggle.click()
  await panel.getByLabel('Entity ID').fill(entityId)
  await panel.getByLabel('Observation time (UTC)').fill(timestampNs)
  await panel.getByRole('checkbox', { name: 'Compare with events', exact: true }).check()
  const editor = panel.getByLabel('Event rows (JSON)')
  const add = panel.getByRole('button', { name: 'Add row' })
  const compare = panel.getByRole('button', { name: 'Compare predictions' })
  const template = await editor.inputValue()
  expect(JSON.parse(template)).toMatchObject({
    id: '<new Int64 key>',
    ts: timestampNs,
    source: entityId,
  })
  const first =
    '{"id":9007199254740995,"ts":"1767225599123456789","source":"9007199254740993","target":25}'
  const second =
    '{"id":9007199254740997,"ts":"1767225599123456789","source":"9007199254740993","target":26}'
  await editor.fill(first)
  await add.click()
  await expect(add).toBeDisabled()
  await expect(editor).toBeFocused()
  await expect(panel).toContainText('2 of 2 rows')
  const expanded = await editor.inputValue()
  expect(expanded).toContain('9007199254740995')
  expect(JSON.parse(expanded)[1]).toEqual(JSON.parse(template))
  await compare.click()
  await expect(panel.getByRole('alert')).toContainText(/row 2/i)
  await editor.fill('[' + [first, second, first].join(',') + ']')
  await compare.click()
  await expect(panel.getByRole('alert')).toContainText(/2 (event )?rows/i)
  expect(calls).toEqual([target])

  const events = '[' + first + ',' + second + ']'
  await editor.fill(events)
  await compare.click()
  await expect(panel.getByRole('columnheader', { name: 'With 2 events' })).toBeVisible()
  expect(calls).toEqual([
    target,
    { ...target, entityId, timestampNs, context: '{"events":' + events + '}' },
  ])
  await page.setViewportSize({ width: 390, height: 844 })
  expect(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await panel.getByRole('button', { name: 'Reset rows' }).click()
  await expect(editor).toHaveValue(template)
  await expect(add).toBeEnabled()
  await expect(panel.getByRole('region', { name: 'Prediction results' })).toHaveCount(0)
  expect(calls).toHaveLength(2)
})

test('static playground retries warming, shows scalar output and cancels overload retries', async ({
  page,
}) => {
  let count = 0
  const { calls, panel, toggle } = await fixture(
    page,
    (route) => {
      count++
      if (count === 1)
        return route.fulfill({
          status: 503,
          headers: { 'Retry-After': '0' },
          json: { code: 'TEMPORAL_INDEX_WARMING' },
        })
      if (count === 2)
        return route.fulfill({
          json: {
            baseline: {
              entityKey: { type: 'Utf8', value: '001' },
              observationTimeNs: null,
              prediction: { kind: 'regression', value: 42.75 },
              forecastWindows: [],
            },
          },
        })
      return route.fulfill({
        status: 429,
        headers: { 'Retry-After': '5' },
        json: { code: 'INFERENCE_OVERLOADED' },
      })
    },
    { entityDatatype: 'BYTES', temporal: false, tables: [] },
  )
  await toggle.click()
  await panel.getByLabel('Entity ID').fill('001')
  await expect(panel.getByRole('checkbox')).toHaveCount(0)
  await expect(panel.getByLabel('Observation time (UTC)')).toHaveCount(0)
  await panel.getByText('Run prediction').click()
  await expect(panel).toContainText('42.75')
  expect(calls.slice(1)).toEqual([
    { ...target, entityId: '001' },
    { ...target, entityId: '001' },
  ])
  await panel.getByText('Run prediction').click()
  await expect(panel).toContainText('Retrying')
  await panel.getByText('Cancel').click()
  await expect(panel.getByText('Run prediction')).toBeEnabled()
  await expect(panel).not.toContainText('42.75')
})

test('permission errors leave the endpoint URL and example available', async ({ page }) => {
  const { panel, toggle } = await fixture(page, (route) =>
    route.fulfill({
      status: 403,
      json: { code: 'PERMISSION_DENIED', message: 'Prediction permission required.' },
    }),
  )
  await toggle.click()
  await panel.getByLabel('Entity ID').fill('10')
  await panel.getByText('Run prediction').click()
  await expect(panel.getByRole('alert')).toContainText('Prediction permission required.')
  await page.getByText('Example request · Python 3').click()
  await expect(page.getByRole('button', { name: 'Copy URL' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Copy example' })).toBeVisible()
})

test('disabled playground makes no service requests', async ({ page }) => {
  const { panel, calls } = await fixture(page, (route) => route.abort(), metadata, false)
  await expect(panel).toHaveCount(0)
  expect(calls).toHaveLength(0)
})
