import { expect, test } from '@playwright/test'
import { choose, mockApi, navigate, resource, signIn } from './mock-api'

for (const study of [false, true]) {
  test(`ranking validation settings for ${study ? 'a study' : 'a run'}`, async ({ page }) => {
    const mock = await mockApi(page)
    const query = mock.records.PredictionQuery![0]!
    query.status.task = 'StaticLinkPrediction'
    query.status.mode = 'Static'
    await signIn(page)
    await navigate(page, '/train?create=1')
    if (!study) await page.getByRole('button', { name: 'Single run' }).click()
    await page.getByLabel(study ? 'Study name' : 'Run name', { exact: true }).fill('ranking-test')
    await choose(page, 'Query', 'existing-query')
    await choose(page, 'Training graph input resource', 'commerce-snapshot')
    await page.getByRole('combobox', { name: 'Selection objective' }).click()
    await page.getByRole('option', { name: 'NDCG@K', exact: true }).click()
    await page.getByText('Model settings and compute budget', { exact: true }).click()
    await expect(page.getByRole('combobox', { name: 'Model family' })).toHaveCount(0)
    const report = page.getByRole('checkbox', { name: /Report NDCG/ })
    await expect(report).toBeChecked()
    await expect(report).toBeDisabled()
    if (study) {
      await expect(page.getByRole('listbox')).toHaveCount(0)
      await page.getByRole('combobox', { name: 'Checkpoint metric' }).click()
      await page.getByRole('option', { name: 'ValidationLoss', exact: true }).click()
      await expect(report).toBeEnabled()
      await report.check()
    }
    await page.getByLabel('Validation interval in steps').fill('500')
    await page.getByLabel('Minimum improvement', { exact: true }).fill('1e-7')
    await page.getByRole('button', { name: 'Review training' }).click()
    const kind = study ? 'TrainingStudy' : 'TrainingRun'
    await page.getByRole('button', { name: `Create ${kind}`, exact: true }).click()
    const submitted = () => mock.calls.find((c) => c.method === `Create${kind}`)?.body.spec
    await expect.poll(submitted).toBeTruthy()
    const spec = submitted()
    const model = (study ? spec.template : spec).model
    expect(model.family).toBe('HeteroCountTimeV2')
    expect(model.validationIntervalSteps).toBe(500)
    expect(model.earlyStoppingMinDelta).toBe(1e-7)
    expect(model.validationMetric).toBe(study ? 'TaskLoss' : 'NdcgAtK')
    if (study) {
      expect(spec.objective).toBe('ValidationNdcgAtK')
      expect(model.reportRankingMetrics).toBe(true)
    }
  })
}

for (const [family, cuda] of [
  ['IndependentTemporalV1', false],
  ['IndependentTemporalV2', false],
  ['IndependentTemporalV2', true],
] as const) {
  for (const study of [false, true]) {
    test(`${family} ${cuda ? 'CUDA' : 'CPU'} experts for ${study ? 'a study' : 'a run'}`, async ({
      page,
    }) => {
      const mock = await mockApi(page)
      if (cuda) {
        const policy = resource('default')
        policy.status.placement = {
          cudaTrainerAvailable: true,
          cudaTrainer: { templates: { l4: { allowedRoles: ['trainer'] } } },
        }
        mock.records.ProkrustPolicy = [policy]
      }
      const query = mock.records.PredictionQuery![0]!
      query.status.task = 'TemporalLinkPrediction'
      query.status.mode = 'Temporal'
      await signIn(page)
      await navigate(page, '/train?create=1')
      if (!study) await page.getByRole('button', { name: 'Single run' }).click()
      await page
        .getByLabel(study ? 'Study name' : 'Run name', { exact: true })
        .fill('independent-test')
      await choose(page, 'Query', 'existing-query')
      await choose(page, 'Training graph input resource', 'commerce-snapshot')
      await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
      await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
      await page.getByText('Model settings and compute budget', { exact: true }).click()
      await page.getByRole('checkbox', { name: 'Add pairwise ranking loss' }).check()
      await page.getByLabel('Validation interval in steps').fill('50')
      const optIn = page.getByLabel('Fit independent temporal experts')
      await expect(optIn).not.toBeChecked()
      const discovery = page.getByRole('combobox', { name: 'Discovery model' })
      await expect(discovery).toHaveCount(0)
      await optIn.check()
      await expect(discovery).toContainText('IndependentTemporalV2 · Factorized')
      await expect(page.getByText(/scores every eligible destination on CPU/)).toBeVisible()
      if (family === 'IndependentTemporalV1') {
        await discovery.click()
        await page.getByRole('option', { name: 'IndependentTemporalV1 · Legacy' }).click()
        await expect(page.getByText(/V1 uses dense discovery/)).toBeVisible()
      }
      const addGpu = page.getByRole('button', { name: 'Add NVIDIA GPU', exact: true })
      if (cuda) {
        await addGpu.click()
        const count = page.getByRole('spinbutton', { name: 'NVIDIA GPUs', exact: true })
        await expect(count).toHaveValue('1')
        await count.fill('2')
        await count.press('Tab')
        await page.getByRole('button', { name: 'Review training' }).click()
        await expect(page.getByText(/V2 GPU training requires one NVIDIA GPU/)).toBeVisible()
        await count.fill('1')
        await count.press('Tab')
        await page.getByRole('combobox', { name: 'Pod placement · Trainer' }).click()
        await page.getByRole('option', { name: 'l4', exact: true }).click()
      } else {
        await expect(addGpu).toHaveCount(0)
      }
      await expect(page.getByLabel('Include historical links on the target relation')).toBeChecked()
      await expect(page.getByLabel('Use temporal link experts')).toBeChecked()
      await expect(page.getByLabel('Add pairwise ranking loss')).toBeDisabled()
      if (study) {
        await page.getByRole('button', { name: 'Add expert profile' }).click()
        await page
          .getByRole('group', { name: 'Expert profile 2' })
          .getByRole('slider', { name: 'Discovery' })
          .press('ArrowLeft')
        await page.getByRole('heading', { name: 'Temporal link experts' }).click()
        await expect(page.getByText('4 of 16 trials', { exact: false })).toBeVisible()
      }
      await page.getByRole('button', { name: 'Review training' }).click()
      const kind = study ? 'TrainingStudy' : 'TrainingRun'
      await page.getByRole('button', { name: `Create ${kind}`, exact: true }).click()
      const submitted = () => mock.calls.find((c) => c.method === `Create${kind}`)?.body.spec
      await expect.poll(submitted).toBeTruthy()
      const spec = submitted()
      const template = study ? spec.template : spec
      expect(template.resources.requests['nvidia.com/gpu']).toBe(cuda ? '1' : undefined)
      expect(template.resources.limits['nvidia.com/gpu']).toBe(cuda ? '1' : undefined)
      if (cuda) {
        expect(template.cpuWorkers).toBe(1)
        expect(template.placementTemplateRef).toEqual({ name: 'l4' })
      }
      const model = template.model
      expect(model.family).toBe(family)
      expect(model.validationMetric).toBe('NdcgAtK')
      expect(model.relationVisibility).toEqual({ targetRelation: 'HistoricalOnly' })
      expect(model.linkTraining.experts).toMatchObject({ repeat: 1, discovery: 1, seasonality: 1 })
      expect(model.linkTraining.loss).toBeUndefined()
      expect(model.validationIntervalSteps).toBeUndefined()
      if (study) {
        expect(spec.grid.hiddenDimensions).toBeUndefined()
        expect(spec.maxTrials).toBe(spec.seeds.length * 2)
        expect(spec.grid.expertPlans).toHaveLength(1)
        expect(spec.grid.expertPlans[0].discovery).toBe(0.99)
      }
    })
  }
}
test('study objectives and constraints are independent of the expert checkpoint', async ({
  page,
}, info) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  query.status.task = 'TemporalLinkPrediction'
  query.status.mode = 'Temporal'
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('constrained-study')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
  await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
  const add = page.getByRole('button', { name: 'Add constraint' })
  await expect(add).toHaveCount(0)
  await page.getByLabel('Fit independent temporal experts').check()
  await page.getByRole('combobox', { name: 'Selection objective' }).click()
  await page.getByRole('option', { name: 'Discovery recall@K', exact: true }).click()
  await expect(page.getByRole('listbox')).toHaveCount(0)
  await add.click()
  await page.getByRole('combobox', { name: 'Constraint 1 comparison' }).click()
  await page.getByRole('option', { name: 'Personal frequency ratio' }).click()
  await expect(page.getByRole('listbox')).toHaveCount(0)
  await page.getByLabel('Minimum ratio').fill('0.95')
  await add.click()
  await page.getByRole('combobox', { name: 'Constraint 2 metric' }).click()
  await page.getByRole('option', { name: 'Repeat share@K', exact: true }).click()
  await expect(page.getByRole('listbox')).toHaveCount(0)
  await page.getByLabel('Minimum', { exact: true }).fill('0.3')
  await page.getByLabel('Maximum', { exact: true }).fill('0.7')
  await page
    .getByRole('region', { name: 'Study constraints' })
    .screenshot({ path: info.outputPath('constraints.png'), animations: 'disabled' })
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
  const submitted = () => mock.calls.find((c) => c.method === 'CreateTrainingStudy')?.body.spec
  await expect.poll(submitted).toBeTruthy()
  expect(submitted()).toMatchObject({
    objective: 'ValidationDiscoveryRecallAtK',
    template: { model: { validationMetric: 'NdcgAtK' } },
    constraints: [
      { metric: 'ValidationNdcgAtK', baseline: 'PersonalFrequency', minRatio: 0.95 },
      { metric: 'ValidationRepeatShareAtK', min: 0.3, max: 0.7 },
    ],
  })
})
