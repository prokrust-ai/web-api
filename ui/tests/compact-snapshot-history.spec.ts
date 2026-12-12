import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'

test('expanded snapshot history keeps counts in the parent and reveals definition help by keyboard', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page
    .getByRole('group', { name: 'Data resources' })
    .getByRole('button', { name: 'Tables', exact: true })
    .click()

  const row = page.getByRole('row').filter({
    has: page.getByRole('button', { name: 'orders', exact: true }),
  })
  const counts = row.getByRole('cell').filter({
    has: page.getByText('0 running · 0 failed', { exact: true }),
  })
  await expect(counts.getByText('1 total', { exact: true })).toBeVisible()
  await expect(counts.getByText('0 running · 0 failed', { exact: true })).toBeVisible()
  const refreshList = page.getByRole('button', { name: 'Refresh', exact: true })
  await expect(refreshList).toHaveText('')
  await expect(refreshList).toHaveAttribute('title', 'Refresh tables')
  await row.locator('button[aria-expanded="false"]').click()

  const history = row
    .locator('xpath=following-sibling::tr[1]')
    .getByRole('region', { name: 'orders snapshots' })
  await expect(history.getByRole('table')).toBeVisible()
  await expect(history.getByRole('heading')).toHaveCount(0)
  await expect(history.getByText(/1 (total|snapshots)|0 running · 0 failed/)).toHaveCount(0)
  await expect(history.getByRole('link', { name: 'Open direct link' })).toHaveAttribute(
    'href',
    /\/data\/table-snapshots\/orders-snapshot\?uid=orders-snapshot-uid$/,
  )

  const info = history.getByRole('button', { name: 'About snapshot definitions' })
  const explanation = history.getByText(/Snapshots may belong to an earlier resource/)
  await expect(info).toHaveAttribute('aria-expanded', 'false')
  await expect(explanation).toBeHidden()
  await info.focus()
  await page.keyboard.press('Enter')
  await expect(info).toHaveAttribute('aria-expanded', 'true')
  await expect(explanation).toBeVisible()
  await page.keyboard.press('Space')
  await expect(explanation).toBeHidden()

  mock.records.TableSnapshot!.push(
    resource('new-orders-snapshot', { tableRef: { name: 'orders' } }, 'Running'),
  )
  const refreshHistory = history.getByRole('button', { name: 'Refresh orders snapshots' })
  await expect(refreshHistory).toHaveText('')
  await expect(refreshHistory).toHaveAttribute('title', 'Refresh orders snapshots')
  await expect(refreshHistory.locator('svg')).toHaveCSS('width', '16px')
  await refreshHistory.click()
  await expect(
    history.getByRole('button', { name: 'new-orders-snapshot', exact: true }),
  ).toBeVisible()
  const refreshedCounts = row.getByRole('cell').filter({
    has: page.getByText('1 running · 0 failed', { exact: true }),
  })
  await expect(refreshedCounts.getByText('2 total', { exact: true })).toBeVisible()
  await expect(refreshedCounts.getByText('1 running · 0 failed', { exact: true })).toBeVisible()
})
