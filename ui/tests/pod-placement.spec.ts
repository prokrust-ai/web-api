import { expect, test } from '@playwright/test'
import { choose, mockApi, navigate, resource, signIn } from './mock-api'

test('training selects an eligible trainer template independently from materialization and GPU allocation', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const name = 'gpu-training'
  const rules = {
    nodeSelector: { 'example.com/pool': 'accelerated' },
    tolerations: [{ key: 'example.com/gpu', operator: 'Exists', effect: 'NoSchedule' }],
  }
  const p = resource('default')
  p.status.placement = {
    templates: {
      [name]: { allowedRoles: ['trainer'], ...rules },
      general: { allowedRoles: ['materialization'] },
    },
    effective: { trainer: { [name]: rules } },
    defaults: { materialization: { name: 'general' } },
  }
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetProkrustPolicy', (r) =>
    r.fulfill({ json: p }),
  )
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('scoped-placement')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await page.getByText('Model settings and compute budget', { exact: true }).click()
  const trainer = page.getByRole('combobox', { name: 'Pod placement · Trainer', exact: true })
  await trainer.click()
  await expect(page.getByRole('option', { name: 'general', exact: true })).toHaveCount(0)
  await page.getByRole('option', { name, exact: true }).click()
  const panel = page.getByRole('region', { name: 'Trainer pod placement' })
  await panel.getByText('Scheduling rules', { exact: true }).click()
  await expect(panel).toContainText('example.com/pool')
  await expect(
    page.getByRole('combobox', { name: 'Pod placement · Materialization' }),
  ).toContainText('Use workspace default · general')
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
  const writes = () => mock.calls.filter((c) => c.method === 'CreateTrainingStudy')
  await expect.poll(() => writes().length).toBe(1)
  const { template } = writes()[0]!.body.spec
  expect(template.placementTemplateRef).toEqual({ name })
  expect(template).not.toHaveProperty('materializationPlacementTemplateRef')
  expect(template.resources.limits).not.toHaveProperty('nvidia.com/gpu')
})

test('policy read failure keeps the workspace-default workload available', async ({ page }) => {
  await mockApi(page)
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetProkrustPolicy', (r) =>
    r.fulfill({ status: 403, json: { code: 'permission_denied', message: 'Policy read denied' } }),
  )
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByText('Model settings and compute budget', { exact: true }).click()
  const panel = page.getByRole('region', { name: 'Trainer pod placement' })
  await expect(panel).toContainText('Policy read denied')
  await expect(panel.getByRole('combobox')).toContainText('Use workspace default')
})
