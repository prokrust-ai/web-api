import { test, expect } from '@playwright/test'
import { mockApi, signIn, resource } from './mock-api'
for (const managed of [false, true]) {
  test(`Ballista setup preserves typed configuration and ${managed ? 'respects Helm ownership' : 'reviews edits before save'}`, async ({
    page,
  }) => {
    await mockApi(page)
    let saved: any
    const original = resource('default', {
      executorReplicas: 2,
      executorImage: 'executor@sha256:' + 'a'.repeat(64),
      advanced: { retained: true },
    })
    await page.route('**/prokrust.api.v1alpha1.CatalogService/GetNamespaceSetup', (route) =>
      route.fulfill({
        json: { ballistaCluster: { known: true, get: true, create: true, update: true } },
      }),
    )
    await page.route('**/prokrust.api.v1alpha1.CatalogService/GetBallistaCluster', (route) =>
      route.fulfill({
        json: { ...original, labels: managed ? { 'app.kubernetes.io/managed-by': 'Helm' } : {} },
      }),
    )
    await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateBallistaCluster', (route) => {
      saved = route.request().postDataJSON()
      return route.fulfill({ json: { ...original, spec: saved.spec } })
    })
    await signIn(page)
    await page.getByRole('link', { name: 'Settings', exact: true }).click()
    await page.getByRole('tab', { name: 'Ballista', exact: true }).click()
    const setup = page.getByRole('region', { name: 'Default BallistaCluster setup' })
    await expect(
      setup.getByRole('heading', { name: 'BallistaCluster/default', exact: true }),
    ).toBeVisible()
    await expect(
      setup
        .getByRole('region', { name: 'Resource health' })
        .getByRole('status')
        .getByText('Ready', { exact: true }),
    ).toBeVisible()
    await expect(setup.locator('textarea')).toHaveCount(0)
    const save = setup.getByRole('button', { name: 'Review Ballista save', exact: true })
    if (managed) {
      await expect(
        setup.getByText('GitOps or Helm owns this BallistaCluster.', { exact: false }),
      ).toBeVisible()
      await expect(save).toBeDisabled()
      await expect(
        setup.getByRole('button', { name: 'Export Ballista manifest', exact: true }),
      ).toBeEnabled()
    } else {
      const replicas = setup.getByRole('spinbutton', {
        name: 'Ballista Executor Replicas',
        exact: true,
      })
      await replicas.fill('3')
      await replicas.press('Tab')
      await save.click()
      expect(saved).toBeUndefined()
      const dialog = page.getByRole('dialog', { name: 'Review Ballista save', exact: true })
      await dialog.getByRole('button', { name: 'Confirm Ballista save', exact: true }).click()
      await expect(dialog).toHaveCount(0)
      expect(saved.spec.executorReplicas).toBe(3)
      expect(saved.spec.advanced).toEqual({ retained: true })
      expect(saved.uid).toBe(original.uid)
    }
  })
}

test('Ballista forbidden read is explicit and never inferred as permission to create', async ({
  page,
}) => {
  await mockApi(page)
  let reads = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetNamespaceSetup', (route) =>
    route.fulfill({
      json: { ballistaCluster: { known: true, get: false, create: true, update: true } },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetBallistaCluster', (route) => {
    reads++
    return route.fulfill({ status: 403, json: { code: 'permission_denied', message: 'Denied' } })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Ballista', exact: true }).click()
  const setup = page.getByRole('region', { name: 'Default BallistaCluster setup' })
  await expect(setup.getByText('Forbidden', { exact: true })).toBeVisible()
  await expect(
    setup.getByRole('button', { name: 'Review Ballista save', exact: true }),
  ).toBeDisabled()
  expect(reads).toBe(0)
})
