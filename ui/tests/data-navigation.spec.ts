import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'

test('data resources, creation and snapshots use history and preserve identity on reload', async ({
  page,
}) => {
  await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await expect(page).toHaveURL(/\/ui\/data\/tables\/orders\?uid=orders-uid/)
  await expect(page.getByRole('button', { name: 'Close table' })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(/\/ui\/data\/tables$/)
  await expect(page.getByRole('button', { name: 'Close table' })).toHaveCount(0)
  await page.goForward()
  await expect(page.getByRole('button', { name: 'Close table' })).toBeVisible()
  await page.reload()
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('button', { name: 'Close table' })).toBeVisible()
  await page.getByRole('button', { name: 'Create snapshot', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/table-snapshots\?create=1/)
  await expect(page.getByRole('dialog', { name: 'Create TableSnapshot' })).toBeVisible()
  page.once('dialog', (dialog) => dialog.accept())
  await page.goBack()
  await expect(page).toHaveURL(/\/data\/tables\/orders\?uid=orders-uid/)
  await expect(page.getByRole('button', { name: 'Close table' })).toBeVisible()
})

test('connection inventory filters locally and opens an inspector by exact type and UID', async ({
  page,
}) => {
  await mockApi(page)
  const schema = Buffer.from(
    JSON.stringify({ type: 'object', properties: {}, additionalProperties: false }),
  ).toString('base64')
  const types = [
    { apiVersion: 'fixture/v1', kind: 'FirstConnection' },
    { apiVersion: 'fixture/v1', kind: 'SecondConnection' },
  ]
  const records = [resource('first-source'), resource('second-source')]
  const inventories = records.map((entry, index) => [
    entry,
    ...Array.from({ length: 12 }, (_, n) => resource(`type-${index}-source-${n + 1}`)),
  ])
  const listCalls: { type: string; pageSize: number; continueToken: string }[] = []
  records[0]!.status = {
    conditions: [{ type: 'RuntimeReady', status: 'True', observedGeneration: 1 }],
  }
  records[1]!.status = {
    conditions: [
      {
        type: 'RuntimeReady',
        status: 'False',
        observedGeneration: 1,
        reason: 'CredentialsUnavailable',
      },
    ],
  }
  await page.route('**/prokrust.api.v1alpha1.ProviderCatalogService/*', async (route) => {
    const method = route.request().url().split('/').at(-1)
    const body = route.request().postDataJSON()
    if (method === 'ListConnectorProviders')
      return route.fulfill({
        json: {
          providers: [
            {
              id: 'fixture',
              displayName: 'Fixture',
              enabled: true,
              connections: types.map((type) => ({
                type,
                displayName: type.kind,
                schemaJson: schema,
              })),
            },
          ],
        },
      })
    const index = types.findIndex((type) => type.kind === body.type?.kind)
    if (method === 'ListSourceConnections') {
      const pageSize = body.pageSize || 12
      const continueToken = body.continueToken || ''
      listCalls.push({ type: body.type?.kind, pageSize, continueToken })
      if (pageSize > 12)
        return route.fulfill({
          status: 400,
          json: { code: 'invalid_argument', message: 'Connection list bounds exceeded' },
        })
      const all = inventories[index] || []
      const start = continueToken ? Number(continueToken) : 0
      const next = start + pageSize
      return route.fulfill({
        json: {
          connections: all.slice(start, next),
          continueToken: next < all.length ? String(next) : '',
        },
      })
    }
    if (method === 'GetSourceConnection') return route.fulfill({ json: records[index] })
    return route.fallback()
  })
  await signIn(page)
  await page.getByRole('button', { name: 'Connections', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/connections$/)
  await expect(page.getByRole('button', { name: 'first-source', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'second-source', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'type-0-source-12', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'type-1-source-12', exact: true })).toBeVisible()
  expect(listCalls).toEqual(
    expect.arrayContaining([
      { type: 'FirstConnection', pageSize: 12, continueToken: '' },
      { type: 'FirstConnection', pageSize: 12, continueToken: '12' },
      { type: 'SecondConnection', pageSize: 12, continueToken: '' },
      { type: 'SecondConnection', pageSize: 12, continueToken: '12' },
    ]),
  )
  expect(listCalls.every((call) => call.pageSize <= 12)).toBe(true)
  await expect(page.getByRole('row').filter({ hasText: 'first-source' })).toContainText('Ready')
  await expect(page.getByRole('row').filter({ hasText: 'second-source' })).toContainText(
    'CredentialsUnavailable',
  )
  const search = page.getByRole('textbox', { name: 'Search connections by name', exact: true })
  await search.fill('SECOND-SOURCE')
  await expect(page.getByRole('button', { name: 'first-source', exact: true })).toHaveCount(0)
  const type = page.getByRole('combobox', { name: 'Filter connection type', exact: true })
  await type.click()
  await page.getByRole('option', { name: 'FirstConnection · Fixture', exact: true }).click()
  await expect(page.getByText('No connections match these filters.')).toBeVisible()
  await type.click()
  await page.getByRole('option', { name: 'SecondConnection · Fixture', exact: true }).click()
  const second = page.getByRole('button', { name: 'second-source', exact: true })
  await second.click()
  await expect(page).toHaveURL(/\/data\/connections\/second-source\?/)
  const inspector = page.getByRole('complementary', { name: 'Connection details' })
  await expect(inspector.getByRole('heading', { name: 'second-source', exact: true })).toBeVisible()
  await expect(inspector).toContainText('CredentialsUnavailable')
  await expect(second).toHaveAttribute('aria-current', 'page')
  await page.goBack()
  await expect(page.getByRole('heading', { name: 'second-source', exact: true })).toHaveCount(0)
  await page.goForward()
  await expect(page.getByRole('heading', { name: 'second-source', exact: true })).toBeVisible()
  await page.goBack()
  records[1]!.uid = 'replacement-uid'
  await page.goForward()
  await expect(page.getByRole('alert')).toContainText('This connection was replaced')
  await expect(page.getByRole('heading', { name: 'second-source', exact: true })).toHaveCount(0)
  await page.goBack()
  records[1]!.uid = 'second-source-uid'
  await page.goForward()
  await expect(page.getByRole('heading', { name: 'second-source', exact: true })).toBeVisible()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await page.getByRole('button', { name: 'Close connection' }).click()
  await page.getByRole('button', { name: 'Create connection', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/connections\?create=1/)
  await expect(page.getByRole('heading', { name: 'New connection', exact: true })).toBeVisible()
  await expect(page.getByLabel('Connection name')).toBeVisible()
  await expect(page.getByRole('region', { name: 'Source inventory' })).toHaveCount(0)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/connections$/)
  await expect(search).toHaveValue('SECOND-SOURCE')
})

test('stale graph identities never show a replacement resource', async ({ page }) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'commerce', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/graphs\/commerce\?uid=commerce-uid/)
  const uid = mock.records.Graph![0]!.uid
  mock.records.Graph![0]!.uid = 'replaced-uid'
  await page.reload()
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('alert')).toContainText('This resource was replaced')
  await expect(page.getByRole('heading', { name: 'commerce', exact: true })).toHaveCount(0)
  expect(uid).toBe('commerce-uid')
})

test('graph draft protects browser Back until discard is accepted', async ({ page }) => {
  await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
  const name = page.getByLabel('Graph name', { exact: true })
  await name.fill('unfinished-graph')
  let prompted = false
  page.once('dialog', async (dialog) => {
    prompted = true
    await dialog.dismiss()
  })
  await page.goBack()
  await expect.poll(() => prompted).toBe(true)
  await expect(name).toHaveValue('unfinished-graph')
  page.once('dialog', (dialog) => dialog.accept())
  await page.goBack()
  await expect(page).toHaveURL(/\/data\/graphs$/)
  await expect(name).toHaveCount(0)
})

test('a slow connection inventory never blocks leaving the page', async ({ page }) => {
  await mockApi(page)
  let arrived!: () => void
  const started = new Promise<void>((resolve) => {
    arrived = resolve
  })
  let finish!: () => void
  const hold = new Promise<void>((resolve) => {
    finish = resolve
  })
  const schema = Buffer.from(
    JSON.stringify({ type: 'object', properties: {}, additionalProperties: false }),
  ).toString('base64')
  await page.route('**/prokrust.api.v1alpha1.ProviderCatalogService/*', async (route) => {
    if (route.request().url().endsWith('/ListConnectorProviders'))
      return route.fulfill({
        json: {
          providers: [
            {
              id: 'fixture',
              enabled: true,
              connections: [
                {
                  type: { apiVersion: 'fixture/v1', kind: 'FixtureConnection' },
                  schemaJson: schema,
                },
              ],
            },
          ],
        },
      })
    if (route.request().url().endsWith('/ListSourceConnections')) {
      arrived()
      await hold
      return route.fulfill({ json: { connections: [] } }).catch(() => {})
    }
    return route.fallback()
  })
  await signIn(page)
  await page.getByRole('button', { name: 'Connections', exact: true }).click()
  await started
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/tables$/)
  finish()
})

test('legacy Data deep links open the same pinned resource at a clean URL', async ({ page }) => {
  await mockApi(page)
  await page.goto('/ui/#/data?kind=Table&name=orders&uid=orders-uid')
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page).toHaveURL(/\/ui\/data\/tables\/orders\?uid=orders-uid$/)
  await expect(page.getByRole('heading', { name: 'orders', exact: true })).toBeVisible()
})
