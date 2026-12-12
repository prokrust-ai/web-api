import { test, expect, type Locator, type Page } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'
const id = (name: string) => ({ name, physicalType: 'Int64', semanticType: 'Id', feature: false })
const num = (name: string) => ({ ...id(name), semanticType: 'Numerical' })
function table(name: string, cols: any[], actual = name) {
  return resource(name, {
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'public',
      },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'thelook_ecommerce', table: actual },
      },
    },
    columns: cols,
    primaryKey: 'id',
    featureTimePolicy: 'Static',
    futureSetting: { keep: true },
  })
}
async function openedListbox(page: Page, combo: Locator) {
  await expect(combo).toHaveAttribute('aria-controls', /\S+/)
  const id = await combo.getAttribute('aria-controls')
  const listbox = page
    .getByRole('listbox', { includeHidden: true })
    .and(page.locator(`[id="${id}"]`))
  await expect(listbox).toBeVisible()
  return listbox
}
async function choose(page: Page, label: string, value: string) {
  const combo = page.getByRole('combobox', { name: label, exact: true })
  await combo.click()
  const listbox = await openedListbox(page, combo)
  await listbox.getByRole('option', { name: value, exact: true }).click()
}
async function create(page: Page, names: string[]) {
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
  await expect(page.getByRole('dialog', { name: 'Create Graph', exact: true })).toHaveCount(0)
  await page.getByLabel('Graph name', { exact: true }).fill('draft-graph')
  const picker = page.getByRole('combobox', { name: 'Tables in this graph', exact: true })
  await expect(picker).toBeEnabled()
  await picker.focus()
  await page.keyboard.press('Space')
  const listbox = await openedListbox(page, picker)
  for (const name of names) await listbox.getByRole('option', { name, exact: true }).click()
  await picker.press('Escape')
  await expect(picker).toHaveAttribute('aria-expanded', 'false')
  await page.getByLabel('Graph name', { exact: true }).click()
  await expect(listbox).toBeHidden()
  await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Auto layout', exact: true })).toBeEnabled()
}
const node = (page: Page, alias: string) => page.locator('.vue-flow__node[data-id="' + alias + '"]')
async function positions(page: Page) {
  return page
    .locator('.vue-flow__node')
    .evaluateAll((es) =>
      Object.fromEntries(
        es.map((e) => [e.getAttribute('data-id'), (e as HTMLElement).style.transform]),
      ),
    )
}
async function dragNode(page: Page, alias: string, dx: number, dy: number) {
  const h = node(page, alias).locator('.table-card-header')
  const b = (await h.boundingBox())!
  await page.mouse.move(b.x + b.width / 2, b.y + 12)
  await page.mouse.down()
  await page.mouse.move(b.x + b.width / 2 + dx, b.y + 12 + dy, { steps: 7 })
  await page.mouse.up()
}
async function manual(page: Page, source: string, column: string, target: string) {
  await page.getByRole('button', { name: 'Add relationship', exact: true }).last().click()
  await choose(page, 'Source table', source)
  await choose(page, 'Source column', column + ' · Int64 · Id')
  await choose(page, 'Destination table', target)
  await page.getByRole('button', { name: 'Add link', exact: true }).click()
}
test('one live curved renderer follows drag before and after explicit Auto layout', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [
    table('orders', [id('id'), id('product_id')]),
    table('products', [id('id')]),
    table('users', [id('id')]),
  ]
  await create(page, ['orders', 'products', 'users'])
  const from = page.getByRole('button', { name: 'Link from orders.product_id', exact: true }),
    to = page.getByRole('button', { name: 'Primary key products.id', exact: true })
  const a = (await from.boundingBox())!,
    b = (await to.boundingBox())!
  await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2)
  await page.mouse.down()
  await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2, { steps: 8 })
  await expect(page.getByTestId('graph-drag-preview')).toBeVisible()
  await page.mouse.up()
  const edge = page.locator('.vue-flow__edge[data-id="0"] .vue-flow__edge-path')
  await expect(edge).toBeVisible()
  const first = await edge.getAttribute('d')
  expect(first).toContain(' C ')
  await dragNode(page, 'orders', 30, 35)
  await expect.poll(() => edge.getAttribute('d')).not.toBe(first)
  await page.getByRole('button', { name: 'Auto layout', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Auto layout', exact: true })).toBeEnabled()
  const arranged = await edge.getAttribute('d')
  expect(arranged).toContain(' C ')
  expect(arranged).not.toContain(' L ')
  const header = node(page, 'orders').locator('.table-card-header'),
    box = (await header.boundingBox())!
  await page.mouse.move(box.x + 50, box.y + 12)
  await page.mouse.down()
  await page.mouse.move(box.x + 90, box.y + 45, { steps: 7 })
  await expect.poll(() => edge.getAttribute('d')).not.toBe(arranged)
  await page.mouse.up()
  expect(api.calls.filter((c) => ['CreateGraph', 'UpdateGraph'].includes(c.method))).toHaveLength(0)
})
test('two-click Make Id saves only the Table role, retains Graph draft and canvas positions; conflicting repair stays explicit', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [
    table('orders', [id('id'), num('product_id'), num('supplier_code')]),
    table('products', [id('id')]),
  ]
  await create(page, ['orders', 'products'])
  await manual(page, 'orders', 'id', 'products')
  await dragNode(page, 'orders', 30, 20)
  const before = await positions(page)
  await page.getByRole('button', { name: 'Make orders.product_id Id', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Apply role change', exact: true })).toBeVisible()
  expect(api.calls.filter((c) => c.method === 'UpdateTable')).toHaveLength(0)
  await page.getByRole('button', { name: 'Apply role change', exact: true }).click()
  await expect.poll(() => api.calls.filter((c) => c.method === 'UpdateTable').length).toBe(1)
  await expect(page.getByRole('button', { name: 'Apply role change', exact: true })).toHaveCount(0)
  const body = api.calls.find((c) => c.method === 'UpdateTable')!.body
  expect(body.spec.primaryKey).toBe('id')
  expect(body.spec.columns[1].semanticType).toBe('Id')
  expect(body.spec.futureSetting).toEqual({ keep: true })
  expect(body.uid).toBe('orders-uid')
  expect(await positions(page)).toEqual(before)
  await expect(
    page.getByRole('listitem', { name: 'orders.id → products.id', exact: true }),
  ).toBeVisible()
  await page
    .getByRole('button', { name: 'Show compatible columns for orders', exact: true })
    .click()
  await page.getByRole('button', { name: 'Make orders.supplier_code Id', exact: true }).click()
  api.records.Table[0]!.spec.futureSetting = { keep: true, external: true }
  await page.getByRole('button', { name: 'Apply role change', exact: true }).click()
  await expect(
    page.getByRole('alert').filter({ hasText: 'saved definition changed' }),
  ).toBeVisible()
  expect(api.calls.filter((c) => c.method === 'UpdateTable')).toHaveLength(1)
  await expect(
    page.getByRole('listitem', { name: 'orders.id → products.id', exact: true }),
  ).toBeVisible()
  expect(api.calls.filter((c) => ['CreateGraph', 'UpdateGraph'].includes(c.method))).toHaveLength(0)
})
test('manual PK self-link, keyboard access, narrow zoomed canvas and full-page draft navigation guards', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [
    table('very-long-generated-table-name-42', [id('id'), id('parent_id'), num('email')], 'orders'),
  ]
  await create(page, ['orders'])
  const port = page.getByRole('button', { name: 'Link from orders.id', exact: true })
  await port.focus()
  await page.keyboard.press('Enter')
  await expect(page.getByRole('combobox', { name: 'Source column', exact: true })).toContainText(
    'id',
  )
  await page.getByRole('button', { name: 'Add link', exact: true }).click()
  await expect(
    page.getByRole('listitem', { name: 'orders.id → orders.id', exact: true }),
  ).toBeVisible()
  await page.setViewportSize({ width: 600, height: 900 })
  await page.getByRole('button', { name: 'Zoom in', exact: true }).click()
  await page.getByRole('button', { name: 'Zoom out', exact: true }).click()
  await page.getByRole('button', { name: 'Fit graph', exact: true }).click()
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1))
    .toBe(true)
  page.once('dialog', (d) => d.dismiss())
  await page.getByRole('button', { name: '← Back to graphs', exact: true }).click()
  await expect(
    page.getByRole('listitem', { name: 'orders.id → orders.id', exact: true }),
  ).toBeVisible()
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await expect(
    page.getByRole('region', { name: 'Graph definition review', exact: true }),
  ).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Relationships (1)', exact: true })).toBeVisible()
  await expect(
    page
      .getByRole('region', { name: 'Graph definition review', exact: true })
      .getByText('Unchanged', { exact: true }),
  ).toHaveCount(0)
  await expect(
    page
      .getByRole('region', { name: 'Graph definition review', exact: true })
      .getByRole('columnheader'),
  ).toHaveCount(0)
  expect(api.calls.filter((c) => c.method === 'CreateGraph')).toHaveLength(0)
  await page.getByRole('button', { name: 'Create graph', exact: true }).click()
  await expect.poll(() => api.calls.filter((c) => c.method === 'CreateGraph').length).toBe(1)
})
test('existing aliases/unknown fields survive save using latest status-only RV; foreign definition conflict retains review draft', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [table('generated-orders-42', [id('id'), id('parent_id')], 'orders')]
  api.records.Graph = [
    resource('saved-graph', {
      tables: {
        stable_alias: {
          tableRef: { name: 'generated-orders-42', futureRef: 'original-ref' },
          futureAlias: { keep: 1 },
        },
      },
      relations: [
        {
          name: 'self',
          source: { table: 'stable_alias', column: 'parent_id', futureEndpoint: 1 },
          destination: {
            table: 'stable_alias',
            column: 'id',
            futureDestination: 'original-destination',
          },
          missingDestination: 'Warning',
          futureRelation: { keep: 2 },
        },
      ],
      futureGraph: { keep: 3 },
    }),
  ]
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'saved-graph', exact: true }).click()
  await page
    .getByRole('navigation', { name: 'Graph editing steps' })
    .getByRole('button')
    .nth(1)
    .click()
  await page
    .getByRole('listitem', { name: 'stable_alias.parent_id → stable_alias.id', exact: true })
    .click()
  await page.getByLabel('Relationship name', { exact: true }).fill('renamed')
  api.records.Graph[0]!.resourceVersion = '9'
  let update: any
  let updates = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateGraph', (r) => {
    update = r.request().postDataJSON()
    updates++
    api.records.Graph[0] = { ...api.records.Graph[0]!, resourceVersion: '10', spec: update.spec }
    return r.fulfill({ json: api.records.Graph[0] })
  })
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  const review = page.getByRole('region', { name: 'Graph definition review', exact: true })
  await expect(review.getByRole('listitem', { name: 'renamed', exact: true })).toContainText(
    'Added',
  )
  await expect(review.getByRole('listitem', { name: 'self', exact: true })).toContainText('Removed')
  await expect(review).toContainText('Continue with warning')
  await page.getByRole('button', { name: 'Save graph', exact: true }).click()
  await expect.poll(() => update?.resourceVersion).toBe('9')
  expect(update.spec.tables.stable_alias.futureAlias).toEqual({ keep: 1 })
  expect(update.spec.tables.stable_alias.tableRef.futureRef).toBe('original-ref')
  expect(update.spec.relations[0].destination.futureDestination).toBe('original-destination')
  expect(update.spec.relations[0].source.futureEndpoint).toBe(1)
  expect(update.spec.relations[0].futureRelation).toEqual({ keep: 2 })
  expect(update.spec.futureGraph).toEqual({ keep: 3 })
  await expect(page.getByText('Saved graph', { exact: false })).toBeVisible()
  await page
    .getByRole('navigation', { name: 'Graph editing steps' })
    .getByRole('button')
    .nth(1)
    .click()
  await page
    .getByRole('listitem', { name: 'stable_alias.parent_id → stable_alias.id', exact: true })
    .click()
  await page.getByLabel('Relationship name', { exact: true }).fill('second-local-draft')
  api.records.Graph[0]!.spec.tables.stable_alias.futureAlias.keep = 11
  api.records.Graph[0]!.spec.tables.stable_alias.tableRef.futureRef = 'foreign-ref'
  api.records.Graph[0]!.spec.relations[0].source.futureEndpoint = 12
  api.records.Graph[0]!.spec.relations[0].destination.futureDestination = 'foreign-destination'
  api.records.Graph[0]!.spec.relations[0].futureRelation.keep = 13
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Save graph', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('saved definition changed')
  expect(updates).toBe(1)
  await page.getByText('Latest saved Graph comparison', { exact: true }).click()
  const saved = page.getByRole('region', { name: 'Saved Graph changes', exact: true })
  for (const [path, before, after] of [
    ['futureAlias.keep', '1', '11'],
    ['tableRef.futureRef', 'original-ref', 'foreign-ref'],
    ['source.futureEndpoint', '1', '12'],
    ['destination.futureDestination', 'original-destination', 'foreign-destination'],
    ['futureRelation.keep', '2', '13'],
  ]) {
    const field = saved
      .locator('.additional-change')
      .filter({ has: page.getByText(path!, { exact: true }) })
    await expect(field).toContainText('Before: ' + before)
    await expect(field).toContainText('After: ' + after)
  }
  await expect(saved.getByRole('columnheader')).toHaveCount(0)
  await page.setViewportSize({ width: 390, height: 900 })
  expect(await saved.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true)
  await page.screenshot({
    path: 'test-results/unknown-conflict-390.png',
    fullPage: true,
  })
  await page.getByRole('button', { name: 'Back to relationships', exact: true }).click()
  await expect(page.getByLabel('Relationship name', { exact: true })).toHaveValue(
    'second-local-draft',
  )
})

test('deferred reload blocks edits and navigation; subsequent dirty draft stays guarded', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [table('orders', [id('id')])]
  api.records.Graph = [
    resource('saved-graph', {
      tables: { orders: { tableRef: { name: 'orders' } } },
      relations: [],
    }),
  ]
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'saved-graph', exact: true }).click()
  let release!: () => void
  const pending = new Promise<void>((resolve) => {
    release = resolve
  })
  let requested = false
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetGraph', async (route) => {
    requested = true
    await pending
    await route.fulfill({ json: api.records.Graph[0] })
  })
  await page.getByRole('button', { name: 'Reload graph', exact: true }).click()
  await expect.poll(() => requested).toBe(true)
  await expect(page.getByRole('button', { name: '← Back to graphs', exact: true })).toBeDisabled()
  const picker = page.getByRole('combobox', { name: 'Tables in this graph', exact: true })
  await expect(picker).toBeDisabled()
  release()
  await expect(picker).toBeEnabled()
  await picker.focus()
  await page.keyboard.press('Space')
  const listbox = await openedListbox(page, picker)
  await listbox.getByRole('option', { name: 'orders', exact: true }).click()
  await page.getByRole('heading', { name: 'saved-graph', exact: true }).click()
  page.once('dialog', (d) => d.dismiss())
  await page.getByRole('button', { name: '← Back to graphs', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'saved-graph', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Discard draft', exact: true })).toBeEnabled()
})

test('actual BigQuery sources without path use compact names and distinct new aliases for duplicate table names', async ({
  page,
}) => {
  const api = await mockApi(page)
  api.records.Table = [
    table('generated-catalog-a-products-42', [id('id')], 'products'),
    table('generated-catalog-b-products-84', [id('id')], 'products'),
  ]
  api.records.Table[1]!.spec.source.selector.config.dataset = 'second_dataset'
  await signIn(page)
  await page.getByRole('button', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
  await page.getByLabel('Graph name', { exact: true }).fill('duplicate-products')
  const picker = page.getByRole('combobox', { name: 'Tables in this graph', exact: true })
  await expect(picker).toBeEnabled()
  await picker.focus()
  await page.keyboard.press('Space')
  const listbox = await openedListbox(page, picker)
  const options = listbox.getByRole('option', { name: 'products', exact: true })
  await expect(options).toHaveCount(2)
  await options.nth(0).click()
  await options.nth(1).click()
  await page.getByLabel('Graph name', { exact: true }).click()
  await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
  await expect(node(page, 'products')).toContainText('generated-catalog-a-products-42')
  await expect(node(page, 'products-2')).toContainText('generated-catalog-b-products-84')
  await expect(node(page, 'products-2')).toContainText('Alias: products-2')
  expect(api.calls.filter((c) => c.method === 'CreateGraph')).toHaveLength(0)
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Create graph', exact: true }).click()
  await expect.poll(() => api.calls.filter((c) => c.method === 'CreateGraph').length).toBe(1)
  expect(api.calls.find((c) => c.method === 'CreateGraph')!.body.spec.tables).toEqual({
    products: { tableRef: { name: 'generated-catalog-a-products-42' } },
    'products-2': { tableRef: { name: 'generated-catalog-b-products-84' } },
  })
})
