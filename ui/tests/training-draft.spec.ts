import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, choose } from './mock-api'
async function restoreAuthenticatedWorkspace(page: Parameters<typeof mockApi>[0]) {
  // HTTP test server cannot issue Secure cookies. Recreate the already-tested
  // authenticated workspace state after reload; this test exercises draft restore,
  // not the separate HTTPS session handshake.
  await page.reload()
  await page.evaluate(async () => {
    const moduleUrl = performance
      .getEntriesByType('resource')
      .map((entry) => entry.name)
      .reverse()
      .find((name) => new URL(name).pathname === '/ui/src/api.ts')!
    if (!moduleUrl) throw new Error('Workspace API module was not loaded')
    const { connect } = await import(moduleUrl)
    connect('team-a', 'test-token')
  })
}
test('training form survives reload, re-fetches pinned resources and rejects same-name replacement', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const digest = 'sha256:' + 'a'.repeat(64)
  mock.records.PredictionQuery![0]!.status.graphDigest = digest
  mock.records.GraphSnapshot![0]!.spec.data.expectedGraphDigest = digest
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('restored-study')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await expect(
    page.getByRole('combobox', { name: 'Training graph input resource', exact: true }),
  ).toContainText('commerce-snapshot')
  await restoreAuthenticatedWorkspace(page)
  await expect(page.getByLabel('Study name', { exact: true })).toHaveValue('restored-study')
  await expect(page.getByRole('combobox', { name: 'Query', exact: true })).toContainText(
    'existing-query',
  )
  await expect(
    page.getByRole('combobox', { name: 'Training graph input resource', exact: true }),
  ).toContainText('commerce-snapshot')
  mock.records.GraphSnapshot![0]!.uid = 'replacement-uid'
  await restoreAuthenticatedWorkspace(page)
  await expect(page.getByLabel('Study name', { exact: true })).toHaveValue('restored-study')
  await expect(
    page.getByText('Saved graph snapshot was replaced or its definition changed.', {
      exact: false,
    }),
  ).toBeVisible()
  await expect(
    page.getByRole('combobox', { name: 'Training graph input resource', exact: true }),
  ).toContainText('Select a resource')
  expect(mock.calls.some((c) => /CreateTraining/.test(c.method))).toBe(false)
})
test('same-UID query definition change invalidates restored selection without erasing settings', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('settings-survive')
  await choose(page, 'Query', 'existing-query')
  mock.records.PredictionQuery![0]!.status.semanticDigest = 'sha256:' + 'b'.repeat(64)
  await restoreAuthenticatedWorkspace(page)
  await expect(page.getByLabel('Study name', { exact: true })).toHaveValue('settings-survive')
  await expect(
    page.getByText('Saved query identity or definition changed.', { exact: false }),
  ).toBeVisible()
  await expect(page.getByRole('combobox', { name: 'Query', exact: true })).toContainText(
    'Select a resource',
  )
})
