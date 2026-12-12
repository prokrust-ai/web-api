import { test, expect, type Page } from '@playwright/test'
import { mockApi, signIn } from './mock-api'
const challenge = {
  uid: 'activation-uid',
  resourceVersion: '1',
  ready: false,
  dnsName: '_prokrust.example.org',
  dnsValue: 'prokrust-verification=public-challenge',
  message: 'Waiting for the DNS TXT record',
  retryIntervalSeconds: 15,
}
async function setup(page: Page) {
  await mockApi(page)
  const report = {
    schemaVersion: 1,
    scope: 'LICENSE_REPORT_SCOPE_NAMESPACE',
    namespace: 'team-a',
    snapshotId: 'report',
    generatedAtUnixSeconds: String(Math.floor(Date.now() / 1000)),
    state: 'LICENSE_REPORT_STATE_PENDING',
    collectionSuccess: true,
    stale: false,
  }
  await page.route('**/prokrust.api.v1alpha1.LicensingService/*', async (route) => {
    const method = route.request().url().split('/').pop()
    await route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(
        method === 'GetLicenseStatus' ? { status: report } : { ...report, workloads: [] },
      ),
    })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await page.getByRole('link', { name: 'Installation', exact: true }).click()
}

test('admin can copy exact DNS challenge and observe pending activation become active', async ({
  page,
  context,
}) => {
  await setup(page)
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  let reads = 0
  await page.route(
    '**/prokrust.api.v1alpha1.LicensingService/GetLicenseActivation',
    async (route) => {
      expect(route.request().headers().authorization).toBe('Bearer test-token')
      expect(route.request().postDataJSON()).toEqual({})
      reads++
      await route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({ ...challenge, ready: reads >= 2 }),
      })
    },
  )
  expect(reads).toBe(0)
  await page.getByRole('button', { name: 'Load activation details (admin)', exact: true }).click()
  await expect(page.getByText(challenge.dnsName, { exact: true })).toBeVisible()
  await expect(page.getByText(challenge.dnsValue, { exact: true })).toBeVisible()
  await page
    .getByRole('region', { name: 'Installation activation administration', exact: true })
    .screenshot({ path: 'test-results/license-activation-txt.png', animations: 'disabled' })
  await page.getByRole('button', { name: 'Copy TXT name', exact: true }).click()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(challenge.dnsName)
  await page.getByRole('button', { name: 'Copy TXT value', exact: true }).click()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(challenge.dnsValue)
  await page
    .getByRole('button', { name: 'I created the record — check status', exact: true })
    .click()
  await expect(page.getByText('Last read status: Active', { exact: true })).toBeVisible()
  await expect(page.getByText('Activation confirmed.', { exact: false })).toBeVisible()
  expect(reads).toBe(2)
})

for (const code of ['permission_denied', 'not_found']) {
  test(`activation ${code} remains separate from usable namespace license report`, async ({
    page,
  }) => {
    await setup(page)
    await page.route(
      '**/prokrust.api.v1alpha1.LicensingService/GetLicenseActivation',
      async (route) => {
        await route.fulfill({
          status: code === 'permission_denied' ? 403 : 404,
          contentType: 'application/json',
          body: JSON.stringify({ code, message: 'Activation unavailable' }),
        })
      },
    )
    await page.getByRole('button', { name: 'Load activation details (admin)', exact: true }).click()
    const panel = page.getByRole('region', {
      name: 'Installation activation administration',
      exact: true,
    })
    await expect(panel.getByRole('alert')).toContainText(
      code === 'permission_denied'
        ? 'Installation administrator access is required'
        : 'LicenseActivation/default is not installed',
    )
    await expect(
      page.getByRole('heading', { name: 'Licensed capacity', exact: true }),
    ).toBeVisible()
    await expect(page.getByText('Awaiting activation', { exact: true })).toBeVisible()
  })
}

test('activation status polling is bounded and preserves exact last-read TXT values', async ({
  page,
}) => {
  await setup(page)
  await page.route(
    '**/prokrust.api.v1alpha1.LicensingService/GetLicenseActivation',
    async (route) => {
      await route.fulfill({ contentType: 'application/json', body: JSON.stringify(challenge) })
    },
  )
  await page.getByRole('button', { name: 'Load activation details (admin)', exact: true }).click()
  await expect(page.getByText(challenge.dnsName, { exact: true })).toBeVisible()
  await page.clock.install()
  await page
    .getByRole('button', { name: 'I created the record — check status', exact: true })
    .click()
  await expect(page.getByText('Checking activation for up to 60 seconds…')).toBeVisible()
  await page.clock.fastForward(60_001)
  await expect(
    page.getByText('Activation is still unconfirmed after 60 seconds.', { exact: false }),
  ).toBeVisible()
  await expect(
    page.getByRole('button', { name: 'I created the record — check status', exact: true }),
  ).toBeEnabled()
  await expect(page.getByText(challenge.dnsValue, { exact: true })).toBeVisible()
})

test('changing report scope aborts a late activation response', async ({ page }) => {
  await setup(page)
  let finish!: () => void
  const pending = new Promise<void>((resolve) => {
    finish = resolve
  })
  await page.route(
    '**/prokrust.api.v1alpha1.LicensingService/GetLicenseActivation',
    async (route) => {
      await pending
      await route
        .fulfill({ contentType: 'application/json', body: JSON.stringify(challenge) })
        .catch(() => {})
    },
  )
  const requested = page.waitForRequest(
    '**/prokrust.api.v1alpha1.LicensingService/GetLicenseActivation',
  )
  await page.getByRole('button', { name: 'Load activation details (admin)', exact: true }).click()
  await requested
  await page.getByRole('button', { name: 'Installation (admin)', exact: true }).click()
  finish()
  await expect(page.getByText(challenge.dnsName, { exact: true })).toHaveCount(0)
  await expect(
    page.getByRole('button', { name: 'Load activation details (admin)', exact: true }),
  ).toBeEnabled()
})
