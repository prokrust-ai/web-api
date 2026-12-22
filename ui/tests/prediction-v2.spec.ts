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
  await expect(page.getByLabel('Use one NVIDIA GPU per serving replica')).toBeDisabled()
})

test('batch and endpoint scoring support factorized runs and studies and keep V1 on CPU', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const policy = resource('default')
  policy.status.placement = {
    cudaPredictor: { templates: { l4: { allowedRoles: ['predictor'] } } },
    cudaServing: { templates: { server: { allowedRoles: ['serving'] } } },
  }
  mock.records.ProkrustPolicy = [policy]
  const model = { family: 'IndependentTemporalV2' }
  const dense = { family: 'IndependentTemporalV1' }
  mock.records.TrainingRun = [
    resource('factorized-run', { model }),
    resource('dense-run', { model: dense }),
  ]
  mock.records.TrainingStudy = [
    resource('factorized-study', { template: { model } }),
    resource('dense-study', { template: { model: dense } }),
  ]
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
    await choose(page, 'Model input resource', name.replace('factorized', 'dense'))
    await expect(toggle).toBeDisabled()
    await expect(page.getByText(/IndependentTemporalV1 requires CPU scoring/)).toBeVisible()
    await choose(page, 'Model input resource', name)
    await expect(toggle).toBeEnabled()
  }
  await toggle.check()
  await page.getByRole('button', { name: 'Online endpoint', exact: true }).click()
  const online = page.getByLabel('Use one NVIDIA GPU per serving replica')
  await expect(online).not.toBeChecked()
  await choose(page, 'Model input resource', 'dense-study')
  await expect(online).toBeDisabled()
  await choose(page, 'Model input resource', 'factorized-study')
  await online.check()
  await page.getByRole('combobox', { name: 'Pod placement · Serving' }).click()
  await expect(page.getByRole('option', { name: 'l4', exact: true })).toHaveCount(0)
  await page.getByRole('option', { name: 'server', exact: true }).click()
  await page.getByLabel('Name', { exact: true }).fill('gpu-endpoint')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByRole('button', { name: 'Review endpoint' }).click()
  await page.getByRole('button', { name: 'Create InferenceEndpoint', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreateInferenceEndpoint')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  const spec = submitted()
  expect(spec.placementTemplateRef).toEqual({ name: 'server' })
  expect(spec.resources).toEqual({
    requests: { cpu: '1', memory: '4Gi', 'nvidia.com/gpu': '1' },
    limits: { cpu: '1', memory: '4Gi', 'nvidia.com/gpu': '1' },
  })
  expect(spec.predictorResources).toBeUndefined()
})

test('factorized GPU batch requires active discovery and leaves materialization on CPU', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const policy = resource('default')
  policy.status.placement = { cudaPredictor: { effective: {} } }
  mock.records.ProkrustPolicy = [policy]
  const source = (name: string, discovery: number) =>
    resource(name, {
      model: { family: 'IndependentTemporalV2', linkTraining: { experts: { discovery } } },
    })
  mock.records.TrainingRun = [source('repeat-only', 0), source('discovery-run', 1)]
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('gpu-discovery')
  await page
    .getByRole('group', { name: 'Model input' })
    .getByRole('combobox', { name: 'Source kind' })
    .click()
  await page.getByRole('option', { name: 'TrainingRun', exact: true }).click()
  await choose(page, 'Model input resource', 'repeat-only')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByText('Compute budget', { exact: true }).click()
  const toggle = page.getByLabel('Use one NVIDIA GPU for scoring')
  await expect(toggle).toBeDisabled()
  await choose(page, 'Model input resource', 'discovery-run')
  await toggle.check()
  await page
    .getByLabel('Anchor time (UTC, temporal queries only)', { exact: true })
    .fill('2025-11-03T00:00:00Z')
  await page.getByText('Override temporal expert strengths', { exact: true }).click()
  await page.getByRole('checkbox', { name: 'Override Discovery' }).check()
  const discovery = page.getByRole('slider', { name: 'Discovery' })
  await discovery.press('Home')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect(page.getByText(/requires positive Discovery/).first()).toBeVisible()
  await discovery.press('ArrowRight')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreatePredictionRun')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  const spec = submitted()
  expect(spec.expertOverrides).toEqual({ discovery: 0.01 })
  for (const section of ['requests', 'limits']) {
    expect(spec.resources[section]['nvidia.com/gpu']).toBeUndefined()
    expect(spec.predictorResources[section]['nvidia.com/gpu']).toBe('1')
  }
})
