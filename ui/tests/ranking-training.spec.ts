import { expect, test } from '@playwright/test'
import { choose, mockApi, navigate, signIn } from './mock-api'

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

for (const study of [false, true]) {
  test(`independent temporal experts for ${study ? 'a study' : 'a run'}`, async ({ page }) => {
    const mock = await mockApi(page)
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
    const optIn = page.getByLabel('Fit independent temporal experts (CPU)')
    await expect(optIn).not.toBeChecked()
    await optIn.check()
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
    const model = (study ? spec.template : spec).model
    expect(model.family).toBe('IndependentTemporalV1')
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
