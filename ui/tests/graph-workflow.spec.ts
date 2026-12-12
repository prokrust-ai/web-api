import { test, expect, type Page } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'
function fixture(name: string, columns: Record<string, unknown>[], key = 'id') {
  return resource(name, {
    primaryKey: key,
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'public',
      },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'thelook_ecommerce', table: name },
      },
    },
    featureTimePolicy: 'Static',
    columns,
  })
}
const id = (name: string, type = 'Int64') => ({
  name,
  physicalType: type,
  semanticType: 'Id',
  feature: false,
})
async function select(page: Page, label: string, value: string) {
  const combo = page.getByRole('combobox', { name: label, exact: true })
  await combo.click()
  const list = page.locator('[id="' + (await combo.getAttribute('aria-controls')) + '"]')
  await list.getByRole('option', { name: value, exact: true }).click()
}
async function create(page: Page, names: string[]) {
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
  await page.getByRole('combobox', { name: 'Tables in this graph', exact: true }).focus()
  await page.keyboard.press('Space')
  for (const name of names) await page.getByRole('option', { name, exact: true }).click()
  await page.getByLabel('Graph name', { exact: true }).click()
  await page.getByLabel('Graph name', { exact: true }).fill('draft-graph')
  await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
}
test('manual non-suggested Id joins save, reload, edit and remove with full identity', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Table = [
    fixture('orders', [id('id'), id('external_reference')]),
    fixture('products', [id('id')]),
  ]
  await create(page, ['orders', 'products'])
  await expect(page.getByRole('heading', { name: 'Suggested links' })).toHaveCount(0)
  await page.getByRole('button', { name: 'Add relationship', exact: true }).last().click()
  await select(page, 'Source table', 'orders')
  await page.getByRole('combobox', { name: 'Source column', exact: true }).click()
  await page.getByRole('option', { name: 'external_reference · Int64 · Id', exact: true }).click()
  await select(page, 'Destination table', 'products')
  await expect(
    page.getByRole('combobox', { name: 'Destination primary key', exact: true }),
  ).toContainText('id')
  await page.getByRole('button', { name: 'Add link', exact: true }).click()
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Create graph', exact: true }).click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'CreateGraph').length).toBe(1)
  const spec = mock.calls.find((c) => c.method === 'CreateGraph')!.body.spec
  expect(spec.relations[0].source.column).toBe('external_reference')
  expect(spec.relations[0].destination.table).toBe('products')
  await page.getByRole('button', { name: 'Reload graph', exact: true }).click()
  await page
    .getByRole('navigation', { name: 'Graph editing steps' })
    .getByRole('button')
    .nth(1)
    .click()
  await page
    .getByRole('listitem', { name: 'orders.external_reference → products.id', exact: true })
    .click()
  await page.getByRole('button', { name: 'Edit endpoints', exact: true }).click()
  await select(page, 'Destination table', 'orders')
  await page.getByRole('button', { name: 'Apply link changes', exact: true }).click()
  await page.getByLabel('Relationship name', { exact: true }).fill('manual-link')
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Save graph', exact: true }).click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'UpdateGraph').length).toBe(1)
  const body = mock.calls.find((c) => c.method === 'UpdateGraph')!.body
  expect(body.uid).toBe('draft-graph-uid')
  expect(body.resourceVersion).toBe('1')
  expect(body.spec.relations[0].name).toBe('manual-link')
  await page
    .getByRole('navigation', { name: 'Graph editing steps' })
    .getByRole('button')
    .nth(1)
    .click()
  await page
    .getByRole('listitem', { name: 'orders.external_reference → orders.id', exact: true })
    .click()
  await page.getByRole('button', { name: 'Remove relationship', exact: true }).click()
  await expect(page.getByText('No links yet.', { exact: false })).toBeVisible()
})
test('default likely numerical keys require explicit Table repair; compatible escape hatch exposes other names', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Table = [
    fixture('orders', [
      id('id'),
      { name: 'product_id', physicalType: 'Int64', semanticType: 'Numerical', feature: false },
      { name: 'supplier_code', physicalType: 'Int64', semanticType: 'Numerical', feature: false },
      { name: 'amount', physicalType: 'Float64', semanticType: 'Numerical', feature: true },
    ]),
    fixture('products', [id('id')]),
  ]
  await create(page, ['orders', 'products'])
  await expect(
    page.getByRole('button', { name: 'Make orders.product_id Id', exact: true }),
  ).toBeVisible()
  await expect(
    page.getByRole('button', { name: 'Make orders.supplier_code Id', exact: true }),
  ).toHaveCount(0)
  await page
    .getByRole('button', { name: 'Show compatible columns for orders', exact: true })
    .click()
  await expect(
    page.getByRole('button', { name: 'Make orders.supplier_code Id', exact: true }),
  ).toBeVisible()
  await expect(
    page.getByRole('button', { name: 'Make orders.amount Id', exact: true }),
  ).toHaveCount(0)
  await page.getByRole('button', { name: 'Make orders.product_id Id', exact: true }).click()
  expect(mock.calls.filter((c) => c.method === 'UpdateTable')).toHaveLength(0)
  await page.getByRole('button', { name: 'Apply role change', exact: true }).click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'UpdateTable').length).toBe(1)
  await expect(page.getByRole('heading', { name: 'Add relationship', exact: true })).toBeVisible()
  expect(mock.calls.filter((c) => c.method === 'CreateGraph')).toHaveLength(0)
})
test('pointer drag, invalid drop and Escape use draft-only shared link validation', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Table = [
    fixture('orders', [id('id'), id('product_id'), id('opaque_id')]),
    fixture('products', [id('id')]),
    fixture('text', [id('id', 'Utf8')]),
  ]
  await create(page, ['orders', 'products', 'text'])
  const from = page.getByRole('button', { name: 'Link from orders.product_id', exact: true }),
    target = page.getByRole('button', { name: 'Primary key products.id', exact: true })
  await expect(page.getByRole('button', { name: 'Auto layout', exact: true })).toBeEnabled()
  await from.hover()
  await page.mouse.down()
  await target.hover()
  await expect(page.getByTestId('graph-drag-preview')).toBeVisible()
  await page.mouse.up()
  await expect(
    page.getByRole('listitem', { name: 'orders.product_id → products.id', exact: true }),
  ).toBeVisible()
  const other = page.getByRole('button', { name: 'Link from orders.opaque_id', exact: true }),
    wrong = page.getByRole('button', { name: 'Primary key text.id', exact: true })
  await other.hover()
  await page.mouse.down()
  await wrong.hover()
  await page.mouse.up()
  expect(mock.calls.filter((x) => ['CreateGraph', 'UpdateGraph'].includes(x.method))).toHaveLength(
    0,
  )
  await other.hover()
  await page.mouse.down()
  await wrong.hover()
  await expect(page.getByTestId('graph-drag-preview')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.getByTestId('graph-drag-preview')).toHaveCount(0)
  await page.mouse.up()
  await expect(page.getByRole('listitem', { name: /orders.opaque_id →/ })).toHaveCount(0)
})
test('one-table self link, name dirtiness and long schema controls remain usable at narrow effective zoom viewport', async ({
  page,
}) => {
  const mock = await mockApi(page),
    name = 'thelook-ecommerce-order-items-very-long-generated-alias-6'
  mock.records.Table = [
    fixture(name, [
      id('id'),
      id('parent_id'),
      ...Array.from({ length: 40 }, (_, i) => ({
        name: `long_compatible_field_${i}`,
        semanticType: 'Numerical',
        physicalType: 'Int64',
        feature: false,
      })),
    ]),
  ]
  await create(page, [name])
  await page.setViewportSize({ width: 600, height: 760 })
  await expect(page.getByRole('button', { name: 'Discard draft', exact: true })).toBeEnabled()
  await page.getByRole('button', { name: 'Add relationship', exact: true }).last().click()
  await select(page, 'Source table', name)
  await page.getByRole('combobox', { name: 'Source column', exact: true }).click()
  await page.getByRole('option', { name: 'parent_id · Int64 · Id', exact: true }).click()
  await select(page, 'Destination table', name)
  await page.getByRole('button', { name: 'Add link', exact: true }).click()
  await expect(
    page.getByRole('listitem', { name: `${name}.parent_id → ${name}.id`, exact: true }),
  ).toBeVisible()
  const diagram = page.getByRole('region', { name: 'Relationship diagram', exact: true })
  await expect(diagram).toBeVisible()
  expect(await diagram.evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true)
  await page.screenshot({
    path: test.info().outputPath('graph-narrow-effective-zoom.png'),
    fullPage: true,
  })
})
