import { test, expect } from '@playwright/test'
import {
  addTableKey,
  browseSourceRpc,
  inspectSourceRpc,
  mockApi,
  openSourceTable,
  providerReply,
  sourceCandidate,
  signIn,
} from './mock-api'

test('BigQuery dataset browsing retains the parent across pagination and saves the canonical selector', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const token = Buffer.from('next-page').toString('base64')
  const dataset = { kind: 'dataset', dataset: 'sales' }
  const table = (name: string) => ({ kind: 'table', dataset: 'sales', table: name })
  const calls: { parent?: object; pageToken?: string }[] = []
  await page.route(browseSourceRpc, (route) => {
    const body = route.request().postDataJSON()
    expect(body.connection).toEqual({
      type: { apiVersion: 'google.sources.prokrust.ai/v1beta1', kind: 'BigQueryConnection' },
      name: 'source',
      uid: 'source-uid',
    })
    calls.push({
      parent: body.parent && JSON.parse(Buffer.from(body.parent.configJson, 'base64').toString()),
      pageToken: body.pageToken,
    })
    return route.fulfill(
      providerReply(
        !body.parent
          ? { entries: [sourceCandidate('sales', dataset, false)] }
          : body.pageToken
            ? { entries: [sourceCandidate('sales.users', table('users'))] }
            : { entries: [sourceCandidate('sales.orders', table('orders'))], nextPageToken: token },
      ),
    )
  })
  await page.route(inspectSourceRpc, (route) => {
    const selector = route.request().postDataJSON().selector
    expect(selector.schemaVersion).toBe('v1')
    expect(JSON.parse(Buffer.from(selector.configJson, 'base64').toString())).toEqual(
      table('users'),
    )
    return route.fulfill(providerReply({ metadata: { estimatedRows: '25', basis: 'sales.users' } }))
  })
  const form = await openSourceTable(page, 'BigQueryConnection')
  await expect(form.getByRole('combobox', { name: 'Dataset', exact: true })).toContainText('sales')
  await expect(form.getByRole('combobox', { name: 'Source selector version' })).toHaveCount(0)
  await expect(form.getByRole('combobox', { name: 'Kind', exact: true })).not.toBeVisible()
  await expect(form.getByRole('button', { name: 'Inspect source metadata' })).toBeDisabled()
  await form.getByRole('button', { name: 'More tables' }).click()
  await form.getByRole('combobox', { name: 'Source table' }).click()
  await expect(page.getByRole('option', { name: 'sales.orders', exact: true })).toBeVisible()
  await page.getByRole('option', { name: 'sales.users', exact: true }).click()
  expect(calls).toEqual([
    { parent: undefined, pageToken: undefined },
    { parent: dataset, pageToken: undefined },
    { parent: dataset, pageToken: token },
  ])
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toContainText(
    'sales.users',
  )
  await form.getByLabel('Table name', { exact: true }).fill('bq-users')
  await addTableKey(page, form, 'id')
  await form.getByRole('button', { name: 'Review Table', exact: true }).click()
  await form.getByRole('button', { name: 'Create Table', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'bq-users', exact: true })).toBeVisible()
  const spec = mock.calls.find((call) => call.method === 'CreateTable')!.body.spec
  expect(spec.primaryKey).toBe('id')
  expect(spec.source).toEqual({
    connectionRef: {
      apiVersion: 'google.sources.prokrust.ai/v1beta1',
      kind: 'BigQueryConnection',
      name: 'source',
    },
    selector: { schemaVersion: 'v1', config: table('users') },
  })
})

test('selecting a single file keeps its source identity and creation failure preserves the reviewed draft', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const names = ['exports/one.csv', 'exports/two.csv']
  await page.route(browseSourceRpc, (route) =>
    route.fulfill(
      providerReply({
        entries: names.map((path) => sourceCandidate(path, { kind: 'object', path })),
      }),
    ),
  )
  const creations: string[] = []
  await page.route('**/prokrust.api.v1alpha1.CatalogService/CreateTable', (route) => {
    const body = route.request().postDataJSON()
    creations.push(body.name)
    if (creations.length === 1)
      return route.fulfill({
        status: 409,
        json: { code: 'already_exists', message: 'Table name exists' },
      })
    return route.fallback()
  })
  const form = await openSourceTable(page)
  await form.getByRole('button', { name: 'Browse sources' }).click()
  await expect(form.getByRole('button', { name: names[0]!, exact: true })).toBeVisible()
  await form.getByRole('button', { name: names[1]!, exact: true }).click()
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(names[1]!)
  expect(creations).toHaveLength(0)
  await form.getByLabel('Table name', { exact: true }).fill('two')
  await addTableKey(page, form, 'id')
  await form.getByRole('button', { name: 'Review Table', exact: true }).click()
  await form.getByRole('button', { name: 'Create Table', exact: true }).click()
  await expect(form.getByRole('alert')).toContainText('Table name exists')
  await form.getByRole('button', { name: 'Back to editor' }).click()
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(names[1]!)
  await form.getByLabel('Table name', { exact: true }).fill('two-renamed')
  await form.getByRole('button', { name: 'Review Table', exact: true }).click()
  await form.getByRole('button', { name: 'Create Table', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'two-renamed', exact: true })).toBeVisible()
  expect(creations).toEqual(['two', 'two-renamed'])
  expect(
    mock.calls.find((call) => call.method === 'CreateTable')!.body.spec.source.selector.config,
  ).toEqual({ kind: 'object', path: names[1] })
})

test('empty pages can continue and denied browsing preserves manual source entry', async ({
  page,
}) => {
  await mockApi(page)
  let deny = false
  await page.route(browseSourceRpc, (route) => {
    if (deny)
      return route.fulfill({
        status: 403,
        json: { code: 'permission_denied', message: 'Listing denied' },
      })
    return route.fulfill(
      providerReply(
        route.request().postDataJSON().pageToken
          ? {
              entries: [
                sourceCandidate('orders.csv', { kind: 'object', path: 'exports/orders.csv' }),
              ],
            }
          : { entries: [], nextPageToken: Buffer.from('continue').toString('base64') },
      ),
    )
  })
  const form = await openSourceTable(page)
  await form.getByRole('button', { name: 'Browse sources' }).click()
  await expect(form.getByText('No source candidates on this page.')).toBeVisible()
  await form.getByRole('button', { name: 'More sources' }).click()
  await expect(form.getByRole('button', { name: 'orders.csv', exact: true })).toBeVisible()
  deny = true
  await form.getByRole('button', { name: 'Browse sources' }).click()
  await expect(form.getByRole('alert')).toContainText('Listing denied')
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/manual/')
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(
    'exports/manual/',
  )
})

test('a large file listing leaves table creation and selection explicit', async ({ page }) => {
  const mock = await mockApi(page)
  const entries = Array.from({ length: 26 }, (_, i) =>
    sourceCandidate('part-' + i + '.csv', { kind: 'object', path: 'exports/part-' + i + '.csv' }),
  )
  await page.route(browseSourceRpc, (route) => route.fulfill(providerReply({ entries })))
  const form = await openSourceTable(page)
  await form.getByRole('button', { name: 'Browse sources' }).click()
  await expect(
    form.getByRole('region', { name: 'Source candidates' }).getByRole('button'),
  ).toHaveCount(26)
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue('')
  await form.getByRole('button', { name: 'part-25.csv', exact: true }).click()
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(
    'exports/part-25.csv',
  )
  await form.getByRole('button', { name: 'Browse sources' }).click()
  await form.getByRole('button', { name: 'part-0.csv', exact: true }).click()
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(
    'exports/part-0.csv',
  )
  expect(mock.calls.some((call) => call.method === 'CreateTable')).toBe(false)
})

test('changing datasets clears the old table and only inspects an explicitly chosen table', async ({
  page,
}) => {
  await mockApi(page)
  const datasets = ['sales', 'archive']
  const inspected: unknown[] = []
  await page.route(browseSourceRpc, (route) => {
    const request = route.request().postDataJSON()
    if (!request.parent)
      return route.fulfill(
        providerReply({
          entries: datasets.map((dataset) =>
            sourceCandidate(dataset, { kind: 'dataset', dataset }, false),
          ),
        }),
      )
    const { dataset } = JSON.parse(Buffer.from(request.parent.configJson, 'base64').toString())
    return route.fulfill(
      providerReply({
        entries: [
          sourceCandidate('users', { kind: 'table', dataset, table: 'users' }),
          sourceCandidate('summary view', { kind: 'table', dataset, table: 'summary' }, false),
        ],
      }),
    )
  })
  await page.route(inspectSourceRpc, (route) => {
    inspected.push(
      JSON.parse(
        Buffer.from(route.request().postDataJSON().selector.configJson, 'base64').toString(),
      ),
    )
    return route.fulfill(
      providerReply({
        schema: { fields: [{ name: 'user_id', type: { kind: 'TYPE_KIND_INT64' } }] },
      }),
    )
  })
  const form = await openSourceTable(page, 'BigQueryConnection')
  const dataset = form.getByRole('combobox', { name: 'Dataset', exact: true })
  const table = form.getByRole('combobox', { name: 'Source table', exact: true })
  const inspect = form.getByRole('button', { name: 'Inspect source metadata' })
  for (const name of datasets) {
    await dataset.click()
    await page.getByRole('option', { name, exact: true }).click()
    await expect(inspect).toBeDisabled()
    await expect(table).toContainText('Select a table')
    await table.click()
    await expect(page.getByRole('option', { name: 'summary view' })).toHaveAttribute(
      'aria-disabled',
      'true',
    )
    await page.getByRole('option', { name: 'users', exact: true }).click()
  }
  await inspect.click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toContainText(
    'user_id',
  )
  expect(inspected).toEqual([{ kind: 'table', dataset: 'archive', table: 'users' }])
})

test('a saved table remains visible and editable after a dataset listing error', async ({
  page,
}) => {
  await mockApi(page)
  await page.route(browseSourceRpc, (route) =>
    route.fulfill({
      status: 403,
      json: { code: 'permission_denied', message: 'Dataset listing denied' },
    }),
  )
  await signIn(page)
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Definition', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('Could not list datasets')
  await expect(page.getByRole('combobox', { name: 'Dataset', exact: true })).toContainText('sales')
  await expect(page.getByRole('combobox', { name: 'Source table', exact: true })).toContainText(
    'orders',
  )
  await expect(page.getByRole('button', { name: 'Review Table changes' })).toBeDisabled()
  await page.getByText('Enter source manually', { exact: true }).click()
  await expect(page.getByRole('textbox', { name: 'Table', exact: true })).toHaveValue('orders')
  await page.getByRole('textbox', { name: 'Table', exact: true }).fill('')
  await expect(page.getByRole('button', { name: 'Inspect source metadata' })).toBeDisabled()
})
