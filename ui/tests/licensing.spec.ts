import { test, expect, type Page } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

function frame() {
  return {
    schemaVersion: 1,
    scope: 'LICENSE_REPORT_SCOPE_NAMESPACE',
    namespace: 'team-a',
    snapshotId: 'snapshot-one',
    generatedAtUnixSeconds: String(Math.floor(Date.now() / 1000)),
    state: 'LICENSE_REPORT_STATE_ACTIVE',
    collectionSuccess: true,
    stale: false,
    admissionAllowed: true,
    allowance: {
      capacity: { cpuMillis: '9007199254740991', gpus: 8 },
      expiresAtUnixSeconds: String(Math.floor(Date.now() / 1000) + 3600),
      installationShared: true,
    },
    usage: { reserved: { cpuMillis: '2000', gpus: 0 }, allocated: { cpuMillis: '250', gpus: 0 } },
  }
}
const rows = [
  {
    namespace: 'team-a',
    kind: 'TrainingRun',
    name: 'reused-name',
    uid: 'old-uid',
    class: 'LICENSE_WORKLOAD_CLASS_TRAINING',
    reserved: { cpuMillis: '1000' },
    allocated: { cpuMillis: '250' },
    admittedWorkers: 1,
    allocatedWorkers: 1,
    runningWorkers: 1,
    closing: true,
  },
  {
    namespace: 'team-a',
    kind: 'TrainingRun',
    name: 'reused-name',
    uid: 'new-uid',
    class: 'LICENSE_WORKLOAD_CLASS_TRAINING',
    reserved: { cpuMillis: '1000' },
    allocated: { cpuMillis: '0' },
    admittedWorkers: 1,
    gatedWorkers: 1,
  },
]
async function openLicense(page: Page) {
  const menu = page.getByRole('button', { name: 'Menu', exact: true })
  const mobile = (page.viewportSize()?.width ?? Infinity) <= 700
  if (mobile) await menu.click()
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  if (mobile) {
    await expect(page.getByRole('dialog', { name: 'Workspace menu' })).toBeHidden()
    await menu.click()
  }
  await page
    .getByRole('navigation', { name: 'Settings scope' })
    .getByRole('link', { name: 'Installation', exact: true })
    .click()
}
async function setup(page: Page) {
  await mockApi(page)
  const state = {
    frame: frame(),
    aborted: 0,
    statusCalls: 0,
    requests: [] as { body: any; auth: string }[],
  }
  await page.route('**/prokrust.api.v1alpha1.LicensingService/*', async (route) => {
    const body = route.request().postDataJSON(),
      method = route.request().url().split('/').at(-1)
    state.requests.push({ body, auth: route.request().headers().authorization || '' })
    if (body.scope === 'LICENSE_REPORT_SCOPE_INSTALLATION')
      return route.fulfill({
        status: 403,
        contentType: 'application/json',
        body: JSON.stringify({
          code: 'permission_denied',
          message: 'Read permission for this license report is required',
        }),
      })
    if (method === 'GetLicenseStatus') {
      state.statusCalls++
      return route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({ status: state.frame }),
      })
    }
    if (state.aborted > 0) {
      state.aborted--
      return route.fulfill({
        status: 409,
        contentType: 'application/json',
        body: JSON.stringify({ code: 'aborted', message: 'License report changed' }),
      })
    }
    return route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify({
        workloads: rows,
        snapshotId: state.frame.snapshotId,
        generatedAtUnixSeconds: state.frame.generatedAtUnixSeconds,
        collectionSuccess: state.frame.collectionSuccess,
        stale: state.frame.stale,
        scope: state.frame.scope,
        namespace: state.frame.namespace,
      }),
    })
  })
  await signIn(page)
  await openLicense(page)
  return state
}
test('license view shows exact shared allowance and scoped workloads without global availability', async ({
  page,
}) => {
  const state = await setup(page)
  await expect(page.getByRole('heading', { name: 'Licensed capacity' })).toBeVisible()
  await expect(page.getByText('9007199254740.991 CPU · 8 GPU', { exact: true })).toBeVisible()
  await expect(page.getByText('UID old-uid', { exact: true })).toBeVisible()
  await expect(page.getByText('UID new-uid', { exact: true })).toBeVisible()
  const closing = page.getByRole('row').filter({ hasText: 'UID old-uid' })
  await expect(closing.getByText('Closing', { exact: true })).toBeVisible()
  await expect(closing.getByText('Reservation retained', { exact: true })).toBeVisible()
  await expect(
    page.getByText(/installation-wide usage and availability require admin access/i),
  ).toBeVisible()
  await expect(page.getByText('Available for reservation', { exact: true })).toHaveCount(0)
  expect(
    state.requests.every((r) => r.auth === 'Bearer test-token' && r.body.namespace === 'team-a'),
  ).toBe(true)
  const scope = page.getByRole('group', { name: 'License report scope' })
  await expect(
    scope.getByRole('button', { name: 'Namespace: team-a', exact: true }),
  ).toHaveAttribute('aria-pressed', 'true')
  const installationReport = scope.getByRole('button', {
    name: 'Installation (admin)',
    exact: true,
  })
  await installationReport.click()
  await expect(installationReport).toHaveAttribute('aria-pressed', 'true')
  await expect(page.getByRole('alert')).toContainText('Read permission')
  await expect(page.getByText('UID old-uid', { exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: 'Disconnect', exact: true }).click()
  await expect(page.getByLabel('Kubernetes bearer token', { exact: true })).toHaveValue('')
})
test('failed collection retains last known values and never reports free capacity', async ({
  page,
}) => {
  const state = await setup(page)
  await expect(page.getByText('UID old-uid', { exact: true })).toBeVisible()
  state.frame.collectionSuccess = false
  state.frame.stale = true
  await page.getByRole('button', { name: 'Refresh', exact: true }).click()
  await expect(page.getByText(/current capacity and admission status are unknown/i)).toBeVisible()
  await expect(page.getByText('Unknown (last known: Active)', { exact: true })).toBeVisible()
  await expect(page.getByText('9007199254740.991 CPU · 8 GPU', { exact: true })).toBeVisible()
  await expect(page.getByText('Allowed within shared capacity', { exact: true })).toHaveCount(0)
})
test('workload collection retries a changed frame and remains usable on narrow screens', async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 })
  const state = await setup(page)
  await expect(page.getByText('UID new-uid', { exact: true })).toBeVisible()
  const previous = state.statusCalls
  state.aborted = 1
  await page.getByRole('button', { name: 'Refresh', exact: true }).click()
  await expect.poll(() => state.statusCalls).toBe(previous + 2)
  await expect(page.getByRole('alert')).toHaveCount(0)
  await expect(page.getByText('UID old-uid', { exact: true })).toBeVisible()
  expect(
    state.requests
      .filter((r) => r.body.pageSize)
      .every((r) => r.body.expectedSnapshotId === 'snapshot-one'),
  ).toBe(true)
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  await page.screenshot({ path: 'test-results/license-mobile.png', fullPage: true })
})

test('not-yet-valid allowance never shows reservable capacity and malformed reports use license errors', async ({
  page,
}) => {
  await setup(page)
  await expect(page.getByText('UID old-uid', { exact: true })).toBeVisible()
  const pending = {
    ...frame(),
    scope: 'LICENSE_REPORT_SCOPE_INSTALLATION',
    namespace: '',
    state: 'LICENSE_REPORT_STATE_PENDING',
    admissionAllowed: false,
  }
  let malformed = false
  await page.route('**/prokrust.api.v1alpha1.LicensingService/*', async (route) => {
    if (malformed)
      return route.fulfill({
        status: 500,
        contentType: 'application/json',
        body: JSON.stringify({
          code: 'data_loss',
          message: 'License report is invalid; contact the installation administrator',
        }),
      })
    const method = route.request().url().split('/').at(-1)
    return route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(
        method === 'GetLicenseStatus'
          ? { status: pending }
          : {
              workloads: rows,
              snapshotId: pending.snapshotId,
              generatedAtUnixSeconds: pending.generatedAtUnixSeconds,
              collectionSuccess: true,
              scope: pending.scope,
            },
      ),
    })
  })
  await page.getByRole('button', { name: 'Installation (admin)', exact: true }).click()
  await expect(page.getByText('Blocked by license', { exact: true })).toBeVisible()
  await expect(page.getByText('Available for reservation', { exact: true })).toHaveCount(0)
  malformed = true
  await page.getByRole('button', { name: 'Refresh', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('License report is invalid')
  await expect(page.getByRole('alert')).not.toContainText('Artifact')
  await expect(page.getByText(/current capacity and admission status are unknown/i)).toBeVisible()
})

test('maximum-length namespace stays readable within a 320px license view', async ({ page }) => {
  const namespace = 'team-' + 'a'.repeat(58)
  await mockApi(page)
  await page.route('**/prokrust.api.v1alpha1.LicensingService/*', (route) => {
    const current = { ...frame(), namespace }
    const method = route.request().url().split('/').at(-1)
    return route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(
        method === 'GetLicenseStatus'
          ? { status: current }
          : {
              workloads: rows.map((row) => ({ ...row, namespace })),
              snapshotId: current.snapshotId,
              generatedAtUnixSeconds: current.generatedAtUnixSeconds,
              collectionSuccess: true,
              scope: current.scope,
              namespace,
            },
      ),
    })
  })
  await page.setViewportSize({ width: 320, height: 900 })
  await page.goto('/ui/')
  await page.getByLabel('Namespace', { exact: true }).fill(namespace)
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await openLicense(page)
  await expect(page.getByText('UID old-uid', { exact: true })).toBeVisible()
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
})
