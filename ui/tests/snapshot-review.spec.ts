import { test, expect } from '@playwright/test'
import { mockApi, signIn } from './mock-api'
test('a Table digest change after snapshot review keeps draft and prevents silently repinned creation', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Create snapshot', exact: true }).click()
  const form = page.getByRole('dialog', { name: 'Create TableSnapshot', exact: true })
  await form.getByLabel('Name', { exact: true }).fill('reviewed-snapshot')
  await form.getByLabel('Complete through (UTC)', { exact: true }).fill('2026-10-21T00:00')
  await page.getByRole('button', { name: 'Review creation →', exact: true }).click()
  const review = page.getByRole('dialog', { name: 'Review creation', exact: true })
  await expect(review).toBeVisible()
  mock.records.Table![0]!.status.semanticDigest = 'sha256:' + 'b'.repeat(64)
  await review.getByRole('button', { name: 'Create TableSnapshot', exact: true }).click()
  await expect(review.getByRole('alert')).toContainText('identity or digest changed after review')
  expect(mock.calls.some((c) => c.method === 'CreateTableSnapshot')).toBe(false)
  await review.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(form.getByLabel('Name', { exact: true })).toHaveValue('reviewed-snapshot')
  await expect(form.getByLabel('Complete through (UTC)', { exact: true })).toHaveValue(
    '2026-10-21T00:00',
  )
})
