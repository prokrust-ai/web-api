import { test, expect } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

test('workspace tabs retain a storage draft and reflect the selected URL', async ({ page }) => {
  await mockApi(page)
  await page.route('**/prokrust.api.v1alpha1.CatalogService/*', async (route) => {
    const method = route.request().url().split('/').at(-1)
    if (method === 'GetNamespaceSetup')
      return route.fulfill({ json: { artifactStore: { known: true, get: true, create: true } } })
    if (method === 'GetArtifactStore')
      return route.fulfill({ status: 404, json: { code: 'not_found', message: 'Absent' } })
    return route.fallback()
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await expect(page.getByRole('tab', { name: 'Artifact storage' })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  const bucket = page.getByRole('textbox', { name: 'S3 artifact storage Bucket', exact: true })
  await expect(bucket).toBeEnabled()
  await bucket.fill('draft-bucket')
  await expect(page.getByText('Unsaved draft', { exact: true })).toBeVisible()
  page.once('dialog', (dialog) => dialog.dismiss())
  await page.getByRole('tab', { name: 'Policy', exact: true }).click()
  await expect(bucket).toBeVisible()
  page.once('dialog', (dialog) => dialog.accept())
  await page.getByRole('tab', { name: 'Policy', exact: true }).click()
  await expect(page).toHaveURL(/\/settings\/workspace\/policy$/)
  await expect(bucket).toBeHidden()
  await page.goBack()
  await expect(page.getByRole('tab', { name: 'Artifact storage' })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(bucket).toHaveValue('draft-bucket')
  page.once('dialog', (dialog) => dialog.accept())
  await page.goForward()
  await expect(page).toHaveURL(/\/settings\/workspace\/policy$/)
  await page.getByRole('tab', { name: 'Policy', exact: true }).press('End')
  await expect(page.getByRole('tab', { name: 'Ballista' })).toBeFocused()
  await expect(page).toHaveURL(/\/settings\/workspace\/ballista$/)
  await expect(page.getByRole('tabpanel', { name: 'Ballista' })).toBeVisible()
  page.once('dialog', (dialog) => dialog.dismiss())
  await page.getByRole('link', { name: 'Installation', exact: true }).click()
  await expect(page.getByRole('tabpanel', { name: 'Ballista' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Workspace', exact: true })).toHaveAttribute(
    'aria-current',
    'true',
  )
})

test('connector inventory reflects catalog, including disabled providers and errors', async ({
  page,
}) => {
  await mockApi(page)
  let fail = false
  const requests: unknown[] = []
  await page.route(
    '**/prokrust.api.v1alpha1.ProviderCatalogService/ListConnectorProviders',
    async (route) => {
      requests.push(route.request().postDataJSON())
      if (fail)
        return route.fulfill({
          status: 403,
          json: { code: 'permission_denied', message: 'Catalog denied' },
        })
      return route.fulfill({
        json: {
          providers: [
            {
              id: 'alpha',
              displayName: 'Alpha',
              enabled: true,
              connections: [
                { displayName: 'Warehouse', type: { apiVersion: 'a/v1', kind: 'Warehouse' } },
              ],
            },
            { id: 'beta', displayName: 'Beta', enabled: false },
          ],
        },
      })
    },
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await page.getByRole('link', { name: 'Installation', exact: true }).click()
  await page.getByRole('tab', { name: 'Installed connectors' }).click()
  await expect(page.getByRole('tab', { name: 'Installed connectors' })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  const inventory = page.getByRole('region', { name: 'Installed connector providers' })
  await expect(inventory.getByRole('row', { name: /Alpha.*Enabled.*Warehouse/ })).toBeVisible()
  await expect(inventory.getByRole('row', { name: /Beta.*Disabled.*None/ })).toBeVisible()
  expect(requests).toContainEqual({ namespace: 'team-a' })
  fail = true
  await inventory.getByRole('button', { name: 'Refresh connectors' }).click()
  await expect(inventory.getByRole('alert')).toContainText('Catalog denied')
  await expect(inventory.getByRole('row', { name: /Alpha/ })).toHaveCount(0)
  await page.getByRole('tab', { name: 'License', exact: true }).click()
  await expect(page).toHaveURL(/\/settings\/installation\/license$/)
  await expect(page.getByRole('group', { name: 'License report scope' })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(/\/settings\/installation\/connectors$/)
  await expect(inventory).toBeVisible()
  await page.goForward()
  await expect(page.getByRole('group', { name: 'License report scope' })).toBeVisible()
})

test('signed-in users without workspaces can open installation and browser settings', async ({
  page,
}) => {
  await mockApi(page)
  await page.route('**/auth/providers', (route) =>
    route.fulfill({ json: { providers: [{ id: 'ory', login_url: '/auth/login/ory' }] } }),
  )
  await page.route('**/auth/session', (route) =>
    route.fulfill({
      json: {
        identity: { issuer: 'https://issuer.test', subject: 'user', provider: 'ory', groups: [] },
        contexts: [],
        expires_in_seconds: 3600,
      },
    }),
  )
  const requests: string[] = []
  page.on('request', (request) => {
    if (request.url().includes('/prokrust.api.')) requests.push(request.url())
  })
  await page.goto('/ui/data')
  await expect(page.getByRole('heading', { name: 'No workspaces available' })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Browser', exact: true })).toBeVisible()
  await page.getByRole('link', { name: 'Installation', exact: true }).click()
  await expect(
    page.getByText(
      'Your account does not have permission to read the installation license report.',
    ),
  ).toBeVisible()
  await page.getByRole('tab', { name: 'Installed connectors' }).click()
  await expect(
    page.getByText('The connector catalog requires an authorized workspace context.'),
  ).toBeVisible()
  await page
    .getByRole('navigation', { name: 'System' })
    .getByRole('link', { name: 'Browser', exact: true })
    .click()
  await page.getByRole('combobox', { name: 'Appearance' }).selectOption('dark')
  await page.reload()
  await expect(page.getByRole('combobox', { name: 'Appearance' })).toHaveValue('dark')
  await page.getByRole('link', { name: 'Workspace', exact: true }).click()
  await expect(page.getByText('You have no available workspaces.')).toBeVisible()
  await page.goto('/ui/license')
  await expect(page.getByRole('tab', { name: 'License', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await page.setViewportSize({ width: 375, height: 800 })
  await page.getByRole('button', { name: 'Menu', exact: true }).click()
  const menu = page.getByRole('dialog', { name: 'Workspace menu' })
  await expect(menu.getByRole('link', { name: 'Installation', exact: true })).toHaveCount(1)
  await menu.getByRole('link', { name: 'Browser', exact: true }).click()
  await expect(menu).toBeHidden()
  await expect(page.getByRole('combobox', { name: 'Appearance' })).toHaveValue('dark')
  expect(requests).toEqual([])
})
