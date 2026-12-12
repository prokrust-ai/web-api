import { expect, test, type Page, type Locator } from '@playwright/test'
import {
  browseSourceRpc,
  inspectSourceRpc,
  mockApi,
  providerReply,
  resource,
  selectTableConnection,
  sourceCandidate,
} from './mock-api'

type Config = Record<string, unknown>
type Source = {
  id: string
  kind: string
  apiVersion: string
  parent?: { label: string; category: string; config: Config; selectable: boolean }
  leaf: { label: string; category: string; config: Config }
}

const objects = (id: 's3' | 'gcs', kind: string, group: string): Source => ({
  id,
  kind,
  apiVersion: group + '.sources.prokrust.ai/v1beta1',
  parent: {
    label: 'exports',
    category: 'prefix',
    config: { kind: 'prefix', path: 'exports/' },
    selectable: true,
  },
  leaf: {
    label: 'orders.parquet',
    category: 'object',
    config: { kind: 'object', path: 'exports/orders.parquet' },
  },
})
const sources: Source[] = [
  objects('s3', 'S3Connection', 'aws'),
  objects('gcs', 'GCSConnection', 'google'),
  {
    id: 'iceberg',
    kind: 'IcebergConnection',
    apiVersion: 'apache.sources.prokrust.ai/v1beta1',
    parent: {
      label: 'catalog.sales',
      category: 'namespace',
      config: { namespace: ['catalog', 'sales'] },
      selectable: false,
    },
    leaf: {
      label: 'Orders',
      category: 'table',
      config: { namespace: ['catalog', 'sales'], table: 'Orders' },
    },
  },
  {
    id: 'paimon',
    kind: 'PaimonConnection',
    apiVersion: 'apache.sources.prokrust.ai/v1beta1',
    parent: {
      label: 'sales',
      category: 'database',
      config: { database: 'sales' },
      selectable: false,
    },
    leaf: {
      label: 'Purchases',
      category: 'table',
      config: { database: 'sales', table: 'Purchases' },
    },
  },
  {
    id: 'synthetic',
    kind: 'SyntheticConnection',
    apiVersion: 'sources.prokrust.ai/v1beta1',
    leaf: { label: 'Events', category: 'fixture', config: { dataset: 'events' } },
  },
  {
    id: 'iceberg',
    kind: 'IcebergConnection',
    apiVersion: 'apache.sources.prokrust.ai/v1beta1',
    leaf: { label: 'Configured Iceberg table', category: 'table', config: {} },
  },
]

function decode(value: string) {
  return JSON.parse(Buffer.from(value, 'base64').toString())
}
function entry(
  label: string,
  category: string,
  config: Config,
  selectable: boolean,
  canBrowseChildren: boolean,
) {
  return { ...sourceCandidate(label, config, selectable), category, canBrowseChildren }
}

async function choose(page: Page, form: Locator, control: string, option: string) {
  await form.getByRole('combobox', { name: control, exact: true }).click()
  await page.getByRole('option', { name: option, exact: true }).click()
}
async function installProvider(page: Page, source: Source) {
  const mock = await mockApi(page)
  const { id, kind, apiVersion } = source
  const type = { apiVersion, kind }
  const schemaJson = Buffer.from(JSON.stringify({ type: 'object' })).toString('base64')
  const catalog = '**/prokrust.api.v1alpha1.ProviderCatalogService/'
  await page.route(catalog + 'ListConnectorProviders', (route) =>
    route.fulfill({
      json: {
        providers: [
          {
            id: 'prokrust.ai/' + id,
            displayName: id,
            enabled: true,
            capabilities: ['browse', 'inspect'],
            connections: [{ type, displayName: kind, schemaJson }],
            selectors: [{ schemaVersion: 'v1', defaultForNew: true, schemaJson }],
          },
        ],
      },
    }),
  )
  const connection = resource('source')
  connection.status.runtime = { acceptsNewScans: true }
  connection.status.conditions.push({ type: 'RuntimeReady', status: 'True', observedGeneration: 1 })
  await page.route(catalog + 'ListSourceConnections', (route) =>
    route.fulfill({ json: { connections: [connection] } }),
  )
  await page.route(catalog + 'GetSourceConnection', (route) => route.fulfill({ json: connection }))
  return mock
}

for (const source of sources) {
  const { parent, leaf } = source
  test(`${source.kind} imports ${leaf.label} from its browsed location with its original selector`, async ({
    page,
  }) => {
    const mock = await installProvider(page, source)
    const context = {
      type: { apiVersion: source.apiVersion, kind: source.kind },
      name: 'source',
      uid: 'source-uid',
    }
    const requests: { parent?: Config; pageToken?: string }[] = []
    const inspected: Config[] = []
    const token = Buffer.from('next-page').toString('base64')
    await page.route(browseSourceRpc, (route) => {
      const body = route.request().postDataJSON()
      expect(body.connection).toEqual(context)
      const location = body.parent ? decode(body.parent.configJson) : undefined
      requests.push({ parent: location, pageToken: body.pageToken })
      if (parent && !location)
        return route.fulfill(
          providerReply({
            entries: [entry(parent.label, parent.category, parent.config, parent.selectable, true)],
          }),
        )
      expect(location).toEqual(parent?.config)
      return route.fulfill(
        providerReply(
          body.pageToken
            ? {
                entries: [entry(leaf.label, leaf.category, leaf.config, true, false)],
              }
            : { entries: [], nextPageToken: token },
        ),
      )
    })
    await page.route(inspectSourceRpc, (route) => {
      const q = route.request().postDataJSON()
      expect(q.connection).toEqual(context)
      expect(q.selector.schemaVersion).toBe('v1')
      inspected.push(decode(q.selector.configJson))
      return route.fulfill(
        providerReply({ schema: { fields: [{ name: 'id', type: { kind: 'TYPE_KIND_INT64' } }] } }),
      )
    })
    const form = await selectTableConnection(page, source.kind)
    await form.getByRole('button', { name: 'Browse sources', exact: true }).click()
    if (parent) {
      const open = form.getByRole('button', {
        name: parent.selectable ? 'Open ' + parent.label : parent.label,
        exact: true,
      })
      if (parent.selectable) {
        await form
          .getByRole('button', { name: 'Import ' + parent.label + ' as table', exact: true })
          .click()
        expect(requests.every((request) => !request.parent)).toBe(true)
        await form.getByRole('button', { name: 'Browse sources', exact: true }).click()
      }
      await open.click()
      await form.getByRole('button', { name: 'Back to parent', exact: true }).click()
      await open.click()
    }
    await form
      .getByRole('button', { name: 'Import tables from this location', exact: true })
      .click()
    await form
      .getByRole('button', { name: 'Select all tables in this location', exact: true })
      .click()
    await expect(form.getByRole('checkbox', { name: leaf.label, exact: true })).toBeChecked()
    expect(requests.filter((q) => q.pageToken)).toEqual([
      { parent: parent?.config, pageToken: token },
    ])
    expect(inspected).toEqual([])
    await form.getByRole('button', { name: 'Configure selected tables' }).click()
    await choose(page, form, 'Primary key', 'id')
    await choose(page, form, 'Feature time', 'Static')
    await form.getByRole('button', { name: 'Review definitions' }).click()
    expect(inspected).toEqual([leaf.config])
    expect(mock.calls.filter((c) => c.method === 'CreateTable')).toHaveLength(0)
    await form.getByRole('button', { name: 'Create reviewed definitions' }).click()
    await expect(form.getByRole('status')).toContainText('Created 1 of 1')
    const [creation] = mock.calls.filter((c) => c.method === 'CreateTable')
    expect(creation!.body.spec.source).toEqual({
      connectionRef: { ...context.type, name: 'source' },
      selector: { schemaVersion: 'v1', config: leaf.config },
    })
  })
}

test('a failed inspection can retry without erasing manual columns when the provider has no schema', async ({
  page,
}) => {
  const source = sources[0]!
  const mock = await installProvider(page, source)
  const prefix = source.parent!
  const entryAtRoot = entry(prefix.label, prefix.category, prefix.config, true, true)
  const attempted: Config[] = []
  await page.route(browseSourceRpc, (route) =>
    route.fulfill(providerReply({ entries: [entryAtRoot] })),
  )
  await page.route(inspectSourceRpc, (route) => {
    attempted.push(decode(route.request().postDataJSON().selector.configJson))
    if (attempted.length === 1)
      return route.fulfill({
        status: 503,
        json: { code: 'unavailable', message: 'Reader temporarily unavailable' },
      })
    return route.fulfill(
      providerReply({ diagnostics: [{ message: 'This prefix has no inferred schema.' }] }),
    )
  })
  const form = await selectTableConnection(page, source.kind)
  await form.getByRole('button', { name: 'Browse sources', exact: true }).click()
  await form.getByRole('button', { name: 'Import tables from this location', exact: true }).click()
  await form.getByRole('checkbox', { name: prefix.label, exact: true }).check()
  await form.getByRole('button', { name: 'Configure selected tables' }).click()
  await expect(form.getByText('Reader temporarily unavailable', { exact: false })).toBeVisible()
  await expect(form.getByRole('button', { name: 'Review definitions' })).toBeDisabled()
  await form.getByRole('button', { name: 'Add column', exact: true }).click()
  await form.getByLabel('Column 1 name', { exact: true }).fill('manual_id')
  await form.getByRole('button', { name: 'Retry inspection' }).click()
  await expect(form.getByText('This prefix has no inferred schema.')).toBeVisible()
  await expect(form.getByLabel('Column 1 name', { exact: true })).toHaveValue('manual_id')
  await choose(page, form, 'Primary key', 'manual_id')
  await choose(page, form, 'Feature time', 'Static')
  await form.getByRole('button', { name: 'Review definitions' }).click()
  await form.getByRole('button', { name: 'Create reviewed definitions' }).click()
  await expect(form.getByRole('status')).toContainText('Created 1 of 1')
  expect(attempted).toEqual([prefix.config, prefix.config])
  const [creation] = mock.calls.filter((c) => c.method === 'CreateTable')
  expect(creation!.body.spec.source.selector.config).toEqual(prefix.config)
  expect(creation!.body.spec.columns).toMatchObject([
    { name: 'manual_id', physicalType: 'Utf8', semanticType: 'Id' },
  ])
})
