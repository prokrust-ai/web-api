import { test, expect } from '@playwright/test'
import { choose, mockApi, navigate, resource, signIn } from './mock-api'

test('batch prediction accepts a ready scoring query and explicit static population', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const scoring = resource('scoring-query', {
    graphRef: { name: 'commerce' },
    pql: 'PREDICT orders.amount FOR EACH orders.order_id',
  })
  mock.records.PredictionQuery!.push(scoring)
  await signIn(page)
  // Query context must still allow selecting a different compatible query.
  await navigate(page, '/queries/existing-query/predictions?queryUid=existing-query-uid&create=1')
  await page.getByLabel('Name', { exact: true }).fill('scoring-batch')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await choose(page, 'Optional scoring query', 'scoring-query')
  await page.getByRole('combobox', { name: 'Static node population' }).click()
  await page.getByRole('option', { name: 'All eligible rows', exact: true }).click()
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect
    .poll(() => mock.calls.some((call) => call.method === 'CreatePredictionRun'))
    .toBe(true)
  const spec = mock.calls.find((call) => call.method === 'CreatePredictionRun')!.body.spec
  expect(spec.queryRef).toEqual({ name: 'scoring-query' })
  expect(spec.population).toBe('AllEligible')
})

test('rejects a scoring query replaced after review', async ({ page }) => {
  const mock = await mockApi(page)
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('stale-query-batch')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await choose(page, 'Optional scoring query', 'existing-query')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  mock.records.PredictionQuery![0]!.uid = 'replacement-query-uid'
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect(page.getByRole('dialog').getByRole('alert')).toContainText('Scoring query changed')
  expect(mock.calls.some((call) => call.method === 'CreatePredictionRun')).toBe(false)
})

test('batch prediction omits scoring overrides by default', async ({ page }) => {
  const mock = await mockApi(page)
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('default-batch')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect
    .poll(() => mock.calls.some((call) => call.method === 'CreatePredictionRun'))
    .toBe(true)
  const spec = mock.calls.find((call) => call.method === 'CreatePredictionRun')!.body.spec
  expect(spec.queryRef).toBeUndefined()
  expect(spec.population).toBeUndefined()
  expect(spec.expertOverrides).toBeUndefined()
  expect(spec.predictorResources).toBeUndefined()
  expect(spec.resources.limits).not.toHaveProperty('nvidia.com/gpu')
})

test('batch temporal link prediction submits only adjusted strengths', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Model![0]!.spec.task = 'TemporalLinkPrediction'
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('seasonal-batch')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page
    .getByLabel('Anchor time (UTC, temporal queries only)', { exact: true })
    .fill('2025-11-03T00:00:00Z')
  await page.getByText('Override temporal expert strengths', { exact: true }).click()
  await expect(page.getByRole('slider', { name: 'Repeat' })).toBeDisabled()
  await page.getByRole('checkbox', { name: 'Override Seasonality' }).check()
  await page.getByRole('slider', { name: 'Seasonality' }).press('ArrowLeft')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreatePredictionRun')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  expect(submitted().expertOverrides).toEqual({ seasonality: 0.99 })
})

test('GPU scoring uses one predictor GPU and an independent placement', async ({ page }) => {
  const mock = await mockApi(page)
  const p = resource('default')
  p.status.placement = {
    defaults: { predictor: { name: 'cpu' }, materialization: { name: 'materialize' } },
    templates: {
      cpu: { allowedRoles: ['predictor'] },
      materialize: { allowedRoles: ['materialization'] },
    },
    cudaPredictor: { templates: { l4: { allowedRoles: ['predictor'] } } },
  }
  mock.records.ProkrustPolicy = [p]
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('gpu-batch')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByText('Compute budget', { exact: true }).click()
  const toggle = page.getByRole('checkbox', { name: 'Use one NVIDIA GPU for scoring' })
  const placement = page.getByRole('combobox', { name: 'Pod placement · Batch predictor' })
  await expect(toggle).not.toBeChecked()
  await expect(placement).toContainText('Use workspace default · cpu')
  await toggle.check()
  await expect(placement).not.toContainText('· cpu')
  await toggle.uncheck()
  await expect(placement).toContainText('Use workspace default · cpu')
  await toggle.check()
  await page.getByLabel('Prediction resource budget CPU limit', { exact: true }).fill('4')
  await placement.click()
  await expect(page.getByRole('option', { name: 'cpu', exact: true })).toHaveCount(0)
  await page.getByRole('option', { name: 'l4', exact: true }).click()
  await expect(
    page.getByRole('combobox', { name: 'Pod placement · Materialization' }),
  ).toContainText('Use workspace default · materialize')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect
    .poll(() => mock.calls.some((call) => call.method === 'CreatePredictionRun'))
    .toBe(true)
  const spec = mock.calls.find((call) => call.method === 'CreatePredictionRun')!.body.spec
  expect(spec.placementTemplateRef).toEqual({ name: 'l4' })
  expect(spec.resources).toEqual({
    requests: { cpu: '1', memory: '4Gi' },
    limits: { cpu: '4', memory: '4Gi' },
  })
  expect(spec.predictorResources).toEqual({
    requests: { ...spec.resources.requests, 'nvidia.com/gpu': '1' },
    limits: { ...spec.resources.limits, 'nvidia.com/gpu': '1' },
  })
})

test('workspace without a CUDA predictor keeps CPU scoring available', async ({ page }) => {
  await mockApi(page)
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByText('Compute budget', { exact: true }).click()
  await expect(
    page.getByRole('checkbox', { name: 'Use one NVIDIA GPU for scoring' }),
  ).toBeDisabled()
  await expect(
    page.getByText('GPU scoring requires a CUDA predictor image in the workspace policy.'),
  ).toBeVisible()
  await page.getByRole('button', { name: 'Online endpoint', exact: true }).click()
  await expect(page.getByRole('checkbox', { name: 'Use one NVIDIA GPU for scoring' })).toHaveCount(
    0,
  )
})

test('factorized runs and studies keep batch scoring on CPU', async ({ page }) => {
  const mock = await mockApi(page)
  const policy = resource('default')
  policy.status.placement = {
    cudaPredictor: { templates: { l4: { allowedRoles: ['predictor'] } } },
  }
  mock.records.ProkrustPolicy = [policy]
  const model = { family: 'IndependentTemporalV2' }
  mock.records.TrainingRun = [resource('factorized-run', { model })]
  mock.records.TrainingStudy = [resource('factorized-study', { template: { model } })]
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByText('Compute budget', { exact: true }).click()
  const toggle = page.getByRole('checkbox', { name: 'Use one NVIDIA GPU for scoring' })
  await expect(toggle).toBeEnabled()
  for (const [kind, name] of [
    ['TrainingRun', 'factorized-run'],
    ['TrainingStudy', 'factorized-study'],
  ] as const) {
    await page
      .getByRole('group', { name: 'Model input' })
      .getByRole('combobox', { name: 'Source kind' })
      .click()
    await page.getByRole('option', { name: kind, exact: true }).click()
    await choose(page, 'Model input resource', name)
    await expect(toggle).toBeDisabled()
    await expect(page.getByText(/IndependentTemporalV2 requires CPU scoring/)).toBeVisible()
  }
})
