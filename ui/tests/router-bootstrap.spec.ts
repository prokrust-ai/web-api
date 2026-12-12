import { expect, test } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

test('legacy bookmark migration replaces the current history entry', async ({ page }) => {
  await mockApi(page)
  await page.goto('/ui/activity?prior=1')
  await expect(page).toHaveURL(/\/ui\/activity\?prior=1$/)
  const historyLength = await page.evaluate(() => history.length)

  await page.goto('/ui/?campaign=launch#/data/graphs/commerce?uid=exact#main')
  const migrated = /\/ui\/data\/graphs\/commerce\?campaign=launch&uid=exact#main$/
  await expect(page).toHaveURL(migrated)
  expect(await page.evaluate(() => history.length)).toBe(historyLength + 1)

  await page.goBack()
  await expect(page).toHaveURL(/\/ui\/activity\?prior=1$/)
  await page.goForward()
  await expect(page).toHaveURL(migrated)
})

test('workspace navigation uses clean paths and browser history', async ({ page }) => {
  await mockApi(page)
  await signIn(page)
  const start = page.url()
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  await expect(page).toHaveURL(/\/ui\/activity$/)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await expect(page).toHaveURL(/\/ui\/queries$/)
  await page.goBack()
  await expect(page).toHaveURL(/\/ui\/activity$/)
  await page.goBack()
  await expect(page).toHaveURL(start)
  await page.goForward()
  await expect(page).toHaveURL(/\/ui\/activity$/)
})
