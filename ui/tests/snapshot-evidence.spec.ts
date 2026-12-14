import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, resource, choose } from './mock-api'
const evidence = 'test-results/snapshot-journey-ui'
for (const width of [1440, 390]) {
  test(`snapshot histories and preparation review remain readable at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 1000 })
    await page.addInitScript(() => {
      Object.defineProperty(crypto, 'randomUUID', { value: undefined })
    })
    const errors: string[] = []
    page.on('pageerror', (error) => errors.push(error.message))
    await mockApi(page)
    await signIn(page)
    for (const [title, name] of [
      ['Tables', 'orders'],
      ['Graphs', 'commerce'],
    ]) {
      if (width === 390) {
        await page.getByRole('button', { name: 'Menu', exact: true }).click()
        await page
          .getByRole('navigation', { name: 'Data navigation' })
          .getByRole('link', { name: title, exact: true })
          .click()
      } else {
        await page
          .getByRole('group', { name: 'Data resources' })
          .getByRole('button', { name: title, exact: true })
          .click()
      }
      const row = page
        .getByRole('row')
        .filter({ has: page.getByRole('button', { name, exact: true }) })
      await row.locator('button[aria-expanded="false"]').click()
      const history = page.getByRole('region', { name: name + ' snapshots' })
      await expect(history).toBeVisible()
      const rows = history.getByRole('group', { name: 'Snapshot rows' })
      if (width === 390) {
        expect(await rows.evaluate((element) => element.scrollWidth > element.clientWidth)).toBe(
          true,
        )
        await rows.focus()
        await expect(rows).toBeFocused()
      }
      await expect(
        history.getByRole('button', { name: name + '-snapshot', exact: true }),
      ).toBeVisible()
      await page.screenshot({
        path: `${evidence}/${title.toLowerCase()}-${width}.png`,
        fullPage: true,
        animations: 'disabled',
      })
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
        true,
      )
    }
    await navigate(page, '/train?create=1')
    await choose(page, 'Query', 'existing-query')
    await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
    const dialog = page.getByRole('dialog', { name: 'Prepare training data', exact: true })
    await dialog
      .getByLabel('Preparation complete through', { exact: true })
      .fill('2026-10-21T00:00')
    await dialog.getByLabel('Preparation name', { exact: true }).fill('commerce-training-data')
    await expect(dialog.getByRole('combobox', { name: 'orders snapshot action' })).toBeVisible()
    await page.screenshot({ path: `${evidence}/preparation-intent-${width}.png`, fullPage: false })
    await dialog
      .getByRole('button', { name: 'Create preparation', exact: true })
      .scrollIntoViewIfNeeded()
    await page.screenshot({
      path: `${evidence}/preparation-intent-actions-${width}.png`,
      fullPage: false,
      animations: 'disabled',
    })
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    expect(
      await dialog
        .locator('.p-dialog-content')
        .evaluate((element) => element.scrollWidth <= element.clientWidth + 1),
    ).toBe(true)
    expect(errors).toEqual([])
  })
}
test('snapshot counters do not flood the namespace when many definitions load; switching kind replaces counts', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Table = Array.from({ length: 15 }, (_, i) => resource(`orders-${i}`))
  let active = 0,
    peak = 0,
    completed = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListSnapshotHistory', async (route) => {
    active++
    peak = Math.max(peak, active)
    await new Promise((resolve) => setTimeout(resolve, 100))
    active--
    completed++
    const { snapshotKind } = route.request().postDataJSON()
    const counts =
      snapshotKind === 'GraphSnapshot'
        ? { totalCount: 3, runningCount: 0, failedCount: 2 }
        : { totalCount: 2, runningCount: 1, failedCount: 0 }
    await route.fulfill({ json: counts }).catch(() => {})
  })
  await signIn(page)
  const navigation = page.getByRole('group', { name: 'Data resources' })
  await navigation.getByRole('button', { name: 'Tables', exact: true }).click()
  await expect.poll(() => completed).toBe(15)
  expect(peak).toBeLessThanOrEqual(4)
  const tableCounts = page
    .getByRole('cell')
    .filter({ has: page.getByText('2 total', { exact: true }) })
    .filter({ has: page.getByText('1 running · 0 failed', { exact: true }) })
  await expect(tableCounts).toHaveCount(15)
  await navigation.getByRole('button', { name: 'Graphs', exact: true }).click()
  const graphRow = page.getByRole('row').filter({
    has: page.getByRole('button', { name: 'commerce', exact: true }),
  })
  const graphCounts = graphRow.getByRole('cell').filter({
    has: page.getByText('0 running · 2 failed', { exact: true }),
  })
  await expect(graphCounts.getByText('3 total', { exact: true })).toBeVisible()
  await expect(graphCounts.getByText('0 running · 2 failed', { exact: true })).toBeVisible()
  await expect(tableCounts).toHaveCount(0)
})
