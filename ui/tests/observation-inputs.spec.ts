import { test, expect } from '@playwright/test'
import { choose, mockApi, navigate, signIn } from './mock-api'

test('study compares expert profiles with the history control and budgets all trials', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.PredictionQuery![0]!.status.task = 'TemporalLinkPrediction'
  mock.records.PredictionQuery![0]!.status.mode = 'Temporal'
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('expert-study')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
  await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
  await page
    .getByRole('checkbox', { name: 'Include historical links on the target relation' })
    .check()
  await page.getByText('Model settings and compute budget', { exact: true }).click()
  await page.getByRole('checkbox', { name: 'Use temporal link experts' }).check()
  await page.getByRole('combobox', { name: 'Negative sampling' }).click()
  await expect(page.getByRole('option', { name: 'Automatic for temporal experts' })).toBeVisible()
  await expect(
    page.getByRole('option', { name: 'Balance prior and unseen candidates' }),
  ).toHaveCount(0)
  await page.getByRole('option', { name: 'Uniform among all eligible candidates' }).click()
  await page.getByRole('checkbox', { name: 'Use pair frequency and recency' }).check()
  await page.getByRole('button', { name: 'Add expert profile' }).click()
  await expect(page.getByText('8 of 16 trials', { exact: false })).toBeVisible()
  await page
    .getByRole('group', { name: 'Expert profile 2' })
    .getByRole('slider', { name: 'Discovery' })
    .press('ArrowLeft')
  await page.getByRole('heading', { name: 'Temporal link experts' }).click()
  await expect(page.getByText('12 of 16 trials', { exact: false })).toBeVisible()
  const compare = page.getByRole('checkbox', { name: /Include a trial without experts/ })
  await compare.uncheck()
  await expect(page.getByText('8 of 16 trials', { exact: false })).toBeVisible()
  await compare.check()
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreateTrainingStudy')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  const spec = submitted()
  expect(spec.template.model.linkTraining).toEqual({
    pairFeatures: 'HistoryV1',
    negativeSampling: 'UniformEligible',
  })
  expect(spec.grid.expertPlans.map((x: { discovery: number }) => x.discovery)).toEqual([1, 0.99])
  expect(spec.maxTrials).toBe(12)
})

test('repeat zero scopes a study to new links without a mismatched control', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.PredictionQuery![0]!.status.task = 'TemporalLinkPrediction'
  mock.records.PredictionQuery![0]!.status.mode = 'Temporal'
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('new-links')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
  await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
  await page
    .getByRole('checkbox', { name: 'Include historical links on the target relation' })
    .check()
  await page.getByText('Model settings and compute budget', { exact: true }).click()
  await page.getByRole('checkbox', { name: 'Use temporal link experts' }).check()
  await page.getByRole('slider', { name: 'Repeat' }).press('Home')
  await expect(page.getByRole('checkbox', { name: /Include a trial without experts/ })).toHaveCount(
    0,
  )
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreateTrainingStudy')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  const spec = submitted()
  expect(spec.template.model.linkTraining.experts).toMatchObject({
    repeat: 0,
    discovery: 1,
    seasonality: 1,
  })
  expect(spec.template.model.linkTraining.excludeSeen).toBeUndefined()
  expect(spec.template.model.linkTraining.pairFeatures).toBeUndefined()
  expect(spec.grid.expertPlans).toBeUndefined()
  expect(spec.maxTrials).toBe(4)
})

for (const mode of ['TrainingStudy', 'TrainingRun'] as const) {
  test(`submits event anchors and historical target links for ${mode}`, async ({ page }) => {
    const mock = await mockApi(page)
    mock.records.PredictionQuery![0]!.status.task = 'TemporalLinkPrediction'
    mock.records.PredictionQuery![0]!.status.mode = 'Temporal'
    await signIn(page)
    await navigate(page, '/train?create=1')
    if (mode === 'TrainingRun') await page.getByRole('button', { name: 'Single run' }).click()
    await page
      .getByLabel(mode === 'TrainingStudy' ? 'Study name' : 'Run name', { exact: true })
      .fill('after-orders')
    await choose(page, 'Query', 'existing-query')
    await choose(page, 'Training graph input resource', 'commerce-snapshot')
    await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
    await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
    await page.getByRole('combobox', { name: 'Anchor source' }).click()
    await page.getByRole('option', { name: 'Event', exact: true }).click()
    await expect(page.getByLabel('Anchor step', { exact: true })).toHaveCount(0)
    await page.getByLabel('Event table alias', { exact: true }).fill('orders')
    await page.getByLabel('Entity relation', { exact: true }).fill('orders-user_id-users')
    await page
      .getByRole('checkbox', { name: 'Include historical links on the target relation' })
      .check()
    await page.getByRole('combobox', { name: 'Selection objective' }).click()
    await page.getByRole('option', { name: 'NDCG@K', exact: true }).click()
    await page.getByText('Model settings and compute budget', { exact: true }).click()
    await page.getByRole('checkbox', { name: 'Add pairwise ranking loss' }).check()
    const sampling = page.getByRole('combobox', { name: 'Negative sampling' })
    await sampling.click()
    await page.getByRole('option', { name: 'Balance prior and unseen candidates' }).click()
    const history = page.getByRole('checkbox', { name: 'Use pair frequency and recency' })
    await history.check()
    const visibility = page.getByRole('checkbox', {
      name: 'Include historical links on the target relation',
    })
    await visibility.uncheck()
    await expect(history).toHaveCount(0)
    await visibility.check()
    await sampling.click()
    if (mode === 'TrainingRun') {
      await page.getByRole('option', { name: 'Balance prior and unseen candidates' }).click()
      await expect(history).not.toBeChecked()
      await history.check()
    } else {
      await page.getByRole('option', { name: 'Mix in hard negatives' }).click()
      await page.getByLabel('Hard negative pool size', { exact: true }).fill('6')
    }
    await page.getByRole('button', { name: 'Review training' }).click()
    await page.getByRole('button', { name: `Create ${mode}`, exact: true }).click()
    const method = `Create${mode}`
    await expect.poll(() => mock.calls.some((c) => c.method === method)).toBe(true)
    const spec = mock.calls.find((c) => c.method === method)!.body.spec
    const template = mode === 'TrainingStudy' ? spec.template : spec
    expect(template.anchors.event).toEqual({
      table: 'orders',
      entityRelation: 'orders-user_id-users',
    })
    expect(template.anchors.step).toBeUndefined()
    expect(template.model.relationVisibility).toEqual({ targetRelation: 'HistoricalOnly' })
    expect(template.model.validationMetric).toBe('NdcgAtK')
    expect(template.model.linkTraining).toEqual({
      loss: 'BprWithBce',
      ...(mode === 'TrainingRun'
        ? { negativeSampling: 'Stratified', pairFeatures: 'HistoryV1' }
        : { negativeSampling: 'MixedHard', hardPoolSize: 6 }),
    })
  })
}

test('endpoint review submits only the selected tables and context limits', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Model![0]!.spec.task = 'TemporalLinkPrediction'
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByRole('button', { name: 'Online endpoint', exact: true }).click()
  await page.getByLabel('Name', { exact: true }).fill('after-orders')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByRole('checkbox', { name: 'Allow request context' }).check()
  await page.getByLabel('Context table alias 1').fill('order_items')
  await page.getByRole('button', { name: 'Add context table' }).click()
  await page.getByLabel('Context table alias 2').fill('orders')
  await page.getByLabel('Maximum rows for table 2').fill('1')
  await page.getByLabel('Maximum staleness in seconds').fill('120')
  await page.getByRole('checkbox', { name: 'Exclude candidates in submitted facts' }).check()
  await page.getByRole('button', { name: 'Review endpoint' }).click()
  await page.getByRole('button', { name: 'Create InferenceEndpoint', exact: true }).click()
  await expect.poll(() => mock.calls.some((c) => c.method === 'CreateInferenceEndpoint')).toBe(true)
  const spec = mock.calls.find((c) => c.method === 'CreateInferenceEndpoint')!.body.spec
  expect(spec.requestContext).toEqual({
    tables: [
      { alias: 'order_items', maxRows: 32 },
      { alias: 'orders', maxRows: 1 },
    ],
    maxBytes: 65536,
    maxStalenessSeconds: 120,
    excludeContextCandidates: true,
  })
})

test('static link models cannot opt into request context', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Model![0]!.spec.task = 'StaticLinkPrediction'
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await page.getByRole('button', { name: 'Online endpoint', exact: true }).click()
  await choose(page, 'Model input resource', 'revenue-model')
  await expect(page.getByRole('checkbox', { name: 'Allow request context' })).toBeDisabled()
})
