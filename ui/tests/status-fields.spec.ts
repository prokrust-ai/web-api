import { test, expect } from '@playwright/test'
import { mockApi, signIn } from './mock-api'
test('structured status fields paginate large schemas and preserve collapsed state across order-only polls', async ({
  page,
}) => {
  const mock = await mockApi(page)
  for (let index = 0; index < 75; index++)
    mock.records.Table![0]!.spec.columns.push({
      name: 'extra_' + index,
      physicalType: 'Utf8',
      semanticType: 'Categorical',
      feature: false,
    })
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Definition', exact: true }).click()
  await page.getByText('Advanced definition and status', { exact: true }).click()
  const definition = page.getByRole('region', { name: 'Table definition fields', exact: true })
  const more = definition.getByRole('button', { name: 'Show more fields (50 of 77)', exact: true })
  await expect(more).toBeVisible()
  await more.click()
  await expect(definition.getByText('Entry 77', { exact: true })).toBeVisible()
  const columns = definition.locator('summary').filter({ hasText: /^Columns$/ })
  await columns.click()
  await expect(columns.locator('..')).not.toHaveAttribute('open', '')
  const before = await columns.boundingBox()
  const old = mock.records.Table![0]!
  mock.records.Table![0] = {
    ...old,
    spec: Object.fromEntries(Object.entries(old.spec).reverse()),
    status: { ...old.status, lastReconcileTime: '2026-10-21T19:30:00Z' },
  }
  // Keep the fields in place so their coordinates remain comparable across the refresh.
  await page
    .getByRole('button', { name: 'More table actions', exact: true })
    .evaluate((button) => (button as HTMLButtonElement).click())
  const refresh = page.getByRole('button', { name: 'Refresh Table', exact: true })
  await expect(refresh).toBeEnabled()
  await refresh.evaluate((button) => (button as HTMLButtonElement).click())
  await expect(
    page.getByRole('region', { name: 'Table status fields', exact: true }),
  ).toContainText('2026-10-21T19:30:00Z')
  await expect(columns.locator('..')).not.toHaveAttribute('open', '')
  const after = await columns.boundingBox()
  expect(Math.abs(before!.y - after!.y)).toBeLessThan(1)
  await expect(definition.locator('textarea,pre')).toHaveCount(0)
})
