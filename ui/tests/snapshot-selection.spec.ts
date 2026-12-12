import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, choose } from './mock-api'
test('input source remains explicit and accepts a future preparation name', async ({ page }) => {
  await mockApi(page)
  await signIn(page)
  await navigate(page, '/train?create=1')
  await choose(page, 'Query', 'existing-query')
  await expect(
    page.getByRole('combobox', { name: 'Training graph input resource', exact: true }),
  ).toContainText('Select a resource')
  await page.getByRole('combobox', { name: 'Source kind', exact: true }).click()
  await page.getByRole('option', { name: 'SnapshotPreparation', exact: true }).click()
  await page
    .getByLabel('Reference name (may be created later)', { exact: true })
    .fill('future-data')
  await page.getByLabel('Study name', { exact: true }).fill('future-study')
  await page.getByRole('button', { name: 'Review training' }).click()
  await expect(
    page.getByRole('button', { name: 'Create TrainingStudy', exact: true }),
  ).toBeVisible()
})
for (const changed of ['uid', 'artifactDigest', 'dataIdentity']) {
  test(`reviewed direct snapshot rejects changed ${changed} before create`, async ({ page }) => {
    const mock = await mockApi(page)
    await signIn(page)
    await navigate(page, '/train?create=1')
    await page.getByLabel('Study name', { exact: true }).fill('pinned-study')
    await choose(page, 'Query', 'existing-query')
    await choose(page, 'Training graph input resource', 'commerce-snapshot')
    await page.getByRole('button', { name: 'Review training' }).click()
    const resource = mock.records.GraphSnapshot![0]!
    if (changed === 'uid') resource.uid = 'replacement-uid'
    else if (changed === 'artifactDigest')
      resource.status.publication.artifactDigest = 'sha256:' + 'b'.repeat(64)
    else resource.status.dataIdentity = 'sha256:' + 'b'.repeat(64)
    await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
    await expect(page.getByRole('dialog').getByRole('alert')).toContainText('Reviewed')
    expect(mock.calls.some((c) => c.method === 'CreateTrainingStudy')).toBe(false)
  })
}
