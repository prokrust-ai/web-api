import { test, expect } from '@playwright/test'
import { mockApi, signIn, resource } from './mock-api'
async function choose(page: Parameters<typeof mockApi>[0], label: string, name: string) {
  await page.getByRole('combobox', { name: label, exact: true }).click()
  await page.getByRole('option', { name, exact: true }).click()
  await expect(page.getByRole('listbox')).toHaveCount(0)
}
async function openProfile(page: Parameters<typeof mockApi>[0]) {
  await page.getByRole('button', { name: 'Source profile', exact: true }).click()
  await page.getByRole('textbox', { name: 'Profile UID', exact: true }).fill('orders-profile')
  await page.getByRole('button', { name: 'Open profile', exact: true }).click()
}
async function setup(
  page: Parameters<typeof mockApi>[0],
  configure?: (mock: Awaited<ReturnType<typeof mockApi>>) => void,
) {
  const mock = await mockApi(page)
  mock.records.Table![0]!.spec.columns.push({
    name: 'customer_id',
    semanticType: 'Id',
    physicalType: 'Int64',
    feature: false,
  })
  mock.records.Table![0]!.spec.columns.push({
    name: 'billing_customer_id',
    semanticType: 'Id',
    physicalType: 'Int64',
    feature: false,
  })
  mock.records.Table!.push(
    resource('customers', {
      primaryKey: 'customer_id',
      columns: [{ name: 'customer_id', semanticType: 'Id', physicalType: 'Int64', feature: false }],
    }),
  )
  mock.records.Graph![0]!.spec.tables.customers = { tableRef: { name: 'customers' } }
  await page.route('**/prokrust.profile.v1.TableProfileService/GetTableProfile', (route) =>
    route.fulfill({
      json: {
        state: 'PROFILE_STATE_SUCCEEDED',
        profile: { sourceView: { versionId: 'pinned-v1' }, inspectedRows: '1' },
        previewJson: Buffer.from(
          JSON.stringify({
            columns: [
              { name: 'order_id', type: 'int64' },
              { name: 'customer_id', type: 'int64' },
            ],
            rows: [['9223372036854775807', null]],
          }),
        ).toString('base64'),
      },
    }),
  )
  configure?.(mock)
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  return mock
}
test('hovering table views leaves the tabs and columns in place', async ({ page }) => {
  await setup(page)
  const tabs = page.getByRole('group', { name: 'Table views' }).getByRole('button')
  const columns = page.getByRole('region', { name: 'Table columns' })
  await expect(tabs).toHaveCount(4)
  const controls = await tabs.all()
  const bounds = () => Promise.all([...controls, columns].map((item) => item.boundingBox()))
  for (const width of [1280, 375]) {
    await page.setViewportSize({ width, height: 900 })
    await page.getByRole('heading', { level: 1, name: 'orders' }).hover()
    const before = await bounds()
    for (const tab of controls) {
      await tab.hover()
      expect(await bounds()).toEqual(before)
    }
  }
})

test('source sample, explicit graph suggestion, draft and single guarded save', async ({
  page,
}) => {
  const mock = await setup(page)
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  await expect(page.getByRole('cell', { name: 'Primary key', exact: true })).toBeVisible()
  await expect(page.getByRole('heading', { name: 'orders', level: 1 })).toBeVisible()
  const filter = page.getByRole('textbox', { name: 'Find a column' })
  await filter.fill('customer_id')
  await expect(page.getByRole('rowheader', { name: 'customer_id', exact: true })).toBeVisible()
  await expect(page.getByRole('rowheader', { name: 'order_id', exact: true })).toHaveCount(0)
  await filter.clear()
  await openProfile(page)
  await expect(page.getByText('9223372036854775807', { exact: true })).toBeVisible()
  await page.getByText('Pinned source and definition', { exact: true }).click()
  await expect(page.getByText('pinned-v1', { exact: true })).toBeVisible()
  await expect(page.getByLabel('Null value', { exact: true })).toBeVisible()
  await choose(page, 'Graph context', 'commerce')
  await page.getByRole('button', { name: 'Relationships', exact: true }).click()
  await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
  await page.getByText(/^Suggested links ·/).click()
  await page.getByRole('button', { name: 'Add suggested link', exact: true }).first().click()
  await expect(page.getByText('Unsaved draft', { exact: false })).toBeVisible()
  await page.getByRole('button', { name: 'Add relationship', exact: true }).last().click()
  await choose(page, 'Source table', 'orders')
  await choose(page, 'Source column', 'billing_customer_id · Int64 · Id')
  await choose(page, 'Destination table', 'customers')
  await page
    .getByLabel('Relationship form', { exact: true })
    .getByRole('button', { name: 'Add link', exact: true })
    .click()
  expect(mock.calls.filter((c) => c.method === 'UpdateGraph')).toHaveLength(0)
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Save graph', exact: true }).click()
  await expect(page.getByText('Saved graph', { exact: false })).toBeVisible()
  const saved = mock.calls.find((c) => c.method === 'UpdateGraph')!.body
  expect(saved.uid).toBe('commerce-uid')
  expect(saved.resourceVersion).toBe('1')
  expect(saved.spec.relations).toHaveLength(2)
  expect(saved.spec.relations[0].missingDestination).toBe('Error')
  expect(saved.spec.relations[0].source.column).toBe('customer_id')
  expect(errors).toEqual([])
  await page.screenshot({ path: 'test-results/table-explorer-relationships.png', fullPage: true })
})
test('manual link from column, incompatible keys excluded, stale save preserves draft', async ({
  page,
}) => {
  const mock = await setup(page, (mock) => {
    mock.records.Table!.push(
      resource('text-customers', {
        primaryKey: 'customer_id',
        columns: [{ name: 'customer_id', semanticType: 'Id', physicalType: 'Utf8' }],
      }),
    )
    mock.records.Graph![0]!.spec.tables.text = { tableRef: { name: 'text-customers' } }
  })
  await choose(page, 'Graph context', 'commerce')
  await page.getByRole('button', { name: 'Link customer_id', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Add relationship', exact: true })).toBeVisible()
  await page.getByRole('combobox', { name: 'Destination table', exact: true }).click()
  await expect(page.getByRole('option', { name: 'text', exact: true })).toHaveAttribute(
    'aria-disabled',
    'true',
  )
  await page.getByRole('option', { name: 'customers', exact: true }).click()
  await page
    .getByLabel('Relationship form', { exact: true })
    .getByRole('button', { name: 'Add link', exact: true })
    .click()
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateGraph', (route) =>
    route.fulfill({
      status: 409,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'aborted', message: 'Resource version conflict' }),
    }),
  )
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Save graph', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText(
    /Resource version conflict|updating too quickly/,
  )
  await expect(page.getByText('Unsaved draft', { exact: false })).toBeVisible()
  await page
    .getByRole('navigation', { name: 'Graph editing steps', exact: true })
    .getByRole('button', { name: /Relationships/ })
    .click()
  await expect(
    page.getByRole('listitem', { name: 'orders.customer_id → customers.customer_id', exact: true }),
  ).toBeVisible()
  await page.getByRole('button', { name: 'Discard draft', exact: true }).click()
  await expect(page.getByText('Saved graph', { exact: false })).toBeVisible()
})
test('denied sample preserves readable columns; responsive views remain within viewport', async ({
  page,
}) => {
  await setup(page)
  await page.route('**/prokrust.profile.v1.TableProfileService/GetTableProfile', (route) =>
    route.fulfill({
      status: 403,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'permission_denied', message: 'Source Secret access denied' }),
    }),
  )
  await openProfile(page)
  await expect(page.getByRole('alert')).toContainText('Source Secret access denied')
  await page.getByRole('button', { name: 'Columns', exact: true }).click()
  await expect(page.getByRole('rowheader', { name: 'customer_id', exact: true })).toBeVisible()
  await choose(page, 'Graph context', 'commerce')
  await page.getByRole('button', { name: 'Relationships', exact: true }).click()
  for (const width of [1100, 736, 320]) {
    await page.setViewportSize({ width, height: 900 })
    await expect
      .poll(() => page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth))
      .toBe(true)
    await page.screenshot({ path: `test-results/table-explorer-${width}.png`, fullPage: true })
  }
})
