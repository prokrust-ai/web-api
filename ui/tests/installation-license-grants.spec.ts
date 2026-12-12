import { expect, test, type Page } from '@playwright/test'

async function fixture(page: Page, report: boolean, activation: boolean) {
  const grants = { license_report: report, license_activation: activation }
  const methods: string[] = []
  let denyReport = false
  let denyActivation = false
  await page.route('**/auth/providers', (r) =>
    r.fulfill({ json: { providers: [{ id: 'sso', login_url: '/auth/login/sso' }] } }),
  )
  await page.route('**/auth/session', (r) =>
    r.fulfill({
      json: {
        identity: { issuer: 'https://issuer.test', subject: 'reader', provider: 'sso', groups: [] },
        contexts: [],
        installation_permissions: grants,
        expires_in_seconds: 3600,
      },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.LicensingService/*', async (r) => {
    const request = r.request()
    const method = request.url().split('/').pop()!
    methods.push(method)
    expect(request.headers()['x-prokrust-csrf']).toBe('1')
    expect(request.headers()['x-prokrust-context']).toBeUndefined()
    expect(request.headers().authorization).toBeUndefined()
    if (method === 'GetLicenseActivation') {
      expect(request.postDataJSON()).toEqual({})
      return denyActivation
        ? r.fulfill({
            status: 403,
            json: { code: 'permission_denied', message: 'Activation permission removed' },
          })
        : r.fulfill({
            json: {
              ready: true,
              uid: 'activation',
              resourceVersion: '1',
              message: 'Protected activation details',
            },
          })
    }
    expect(request.postDataJSON().scope).toBe('LICENSE_REPORT_SCOPE_INSTALLATION')
    expect(request.postDataJSON().namespace || '').toBe('')
    if (denyReport)
      return r.fulfill({
        status: 403,
        json: { code: 'permission_denied', message: 'Report permission removed' },
      })
    const frame = {
      scope: 'LICENSE_REPORT_SCOPE_INSTALLATION',
      collectionSuccess: true,
      snapshotId: 'fixture',
      generatedAtUnixSeconds: String(Math.floor(Date.now() / 1000)),
    }
    return r.fulfill({
      json:
        method === 'GetLicenseStatus'
          ? { status: { ...frame, state: 'LICENSE_REPORT_STATE_ACTIVE' } }
          : {
              ...frame,
              workloads: [
                { name: 'protected-workload', uid: 'sample-uid', namespace: 'thelook-ecommerce' },
              ],
            },
    })
  })
  return {
    grants,
    methods,
    revokeReport: () => {
      denyReport = true
    },
    revokeActivation: () => {
      denyActivation = true
    },
  }
}

const licenseURL = '/ui/settings/installation/license'
test('report reader without workspaces can reload the installation report and loses protected rows on denial', async ({
  page,
}) => {
  const f = await fixture(page, true, false)
  await page.goto(licenseURL)
  await expect(page.getByText('protected-workload', { exact: true })).toBeVisible()
  await page.reload()
  await expect(page.getByText('protected-workload', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: /Namespace:/ })).toHaveCount(0)
  await expect(page.getByRole('button', { name: /Load activation/ })).toHaveCount(0)
  f.revokeReport()
  await page.getByRole('button', { name: 'Refresh', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('does not have permission')
  await expect(page.getByText('protected-workload', { exact: true })).toHaveCount(0)
  f.grants.license_report = false
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(page.getByRole('button', { name: 'Refresh', exact: true })).toHaveCount(0)
  expect(new Set(f.methods)).toEqual(new Set(['GetLicenseStatus', 'ListLicenseWorkloads']))
})

test('activation-only reader can inspect and lose activation details independently', async ({
  page,
}) => {
  const f = await fixture(page, false, true)
  await page.goto(licenseURL)
  await expect(
    page.getByText(
      'Your account does not have permission to read the installation license report.',
    ),
  ).toBeVisible()
  const load = page.getByRole('button', { name: /Load activation/ })
  await load.click()
  await expect(page.getByText('Protected activation details')).toBeVisible()
  f.revokeActivation()
  await load.click()
  await expect(page.getByRole('alert')).toContainText('access is required')
  await expect(page.getByText('Protected activation details')).toHaveCount(0)
  expect(f.methods).toEqual(['GetLicenseActivation', 'GetLicenseActivation'])
})
