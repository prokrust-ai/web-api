import { createHash } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'
import { mockApi, navigate, resource, signIn } from './mock-api'

async function openStudy(page: Page, withRanking = false) {
  const { records } = await mockApi(page)
  const { name, uid } = records.PredictionQuery![0]!
  const queryRef = { name, uid }
  const scores = [
    0.039765, 0.039844, 0.039705, 0.041284, 0.041208, 0.041147, 0.029695, 0.030355, 0.029682,
    0.019186, 0.019695, 0.019594,
  ]
  const plans = [
    [1, 1],
    [1, 0.25],
    [0.5, 1],
    [0.25, 1],
  ].flatMap(([repeat, discovery]) =>
    [1, 0.5, 0].map((seasonality) => ({ repeat, discovery, seasonality })),
  )
  const model = (experts: (typeof plans)[number]) => ({ batchSize: 256, linkTraining: { experts } })
  const study = resource(
    'ranking-study',
    {
      objective: 'ValidationNdcgAtK',
      seeds: ['44'],
      template: { queryRef: { name }, model: model(plans[0]!) },
      grid: { expertPlans: plans.slice(1) },
    },
    'Succeeded',
  )
  study.status.pinnedInputs = { query: queryRef }
  const runs = plans.map((plan, i) =>
    resource(
      'trial-' + (i + 1),
      { queryRef: { name }, model: model(plan), seed: '44' },
      'Succeeded',
    ),
  )
  const trials = runs.map(({ name, uid }, candidateIndex) => ({
    trainingRun: { name, uid },
    modelRef: { name: 'model-' + candidateIndex, uid: 'model-uid-' + candidateIndex },
    candidateIndex,
    seed: '44',
    phase: 'Succeeded',
    validationScore: scores[candidateIndex],
  }))
  study.status.trials = trials
  study.status.winner = { ...trials[3], meanValidationScore: scores[3] }
  records.TrainingStudy = [study]
  records.TrainingRun = runs
  records.Model = trials.map((t) => ({
    ...resource(t.modelRef.name, { trainingRunRef: t.trainingRun, task: 'CategoryRanking' }),
    uid: t.modelRef.uid,
  }))
  const metric = {
    split: 'Validation',
    unit: 'fraction',
    parameters: { k: '5' },
    direction: 'maximize',
  }
  await page.route(
    /\.TrainingService\/(GetTrainingDiagnosticsSummary|GetTrainingMetricSeries|GetTrainingRunReport)$/,
    (route) => {
      const request = route.request()
      const body = request.postDataJSON()
      const { uid, name } = body.scope ?? body
      const index = runs.findIndex((r) => r.uid === uid && r.name === name)
      expect(index).toBeGreaterThanOrEqual(0)
      // Candidate 6 leads on precision. Candidate 12 has a stale, higher score.
      const precisionAtK = index === 11 ? 0.99 : index === 5 ? 0.2 : 0.1
      const reportJson = JSON.stringify({
        validation: {
          taskMetrics: {
            ndcgAtK: scores[index],
            precisionAtK,
            ...(withRanking ? { rankingDiagnostics: { k: 5, rows: 100, nonemptyRows: 25 } } : {}),
          },
        },
      })
      const digest = 'sha256:' + createHash('sha256').update(reportJson).digest('hex')
      const common = { resourceUid: uid, attemptUid: 'attempt-' + uid, revision: '1' }
      if (request.url().endsWith('GetTrainingRunReport'))
        return route.fulfill({
          json: {
            trainingRunUid: uid,
            reportDigest: digest,
            reportJson,
            evaluationMode: 'ValidationOnly',
          },
        })
      if (request.url().endsWith('GetTrainingMetricSeries'))
        return route.fulfill({ json: { ...common, series: [] } })
      return route.fulfill({
        json: {
          ...common,
          trainingRunUid: uid,
          phase: 'Succeeded',
          availability: 'Sealed',
          axes: ['elapsed'],
          finalReportDigest: index === 11 ? 'sha256:' + 'f'.repeat(64) : digest,
          descriptors: [
            { ...metric, key: 'validation/ndcg_at_k', label: 'NDCG@5' },
            { ...metric, key: 'final/validation/precision_at_k', label: 'Precision@5' },
          ],
        },
      })
    },
  )
  await signIn(page)
  await navigate(page, `/queries/${name}/runs/study/${study.name}?queryUid=${uid}&uid=${study.uid}`)
  return {
    heatmap: page.getByRole('region', { name: 'Parameter heatmap' }),
    sensitivity: page.getByRole('region', { name: 'Parameter sensitivity' }),
    table: page.getByRole('region', { name: 'Study selection' }),
  }
}

test('final scores drive a compact heatmap, sensitivity charts and sortable candidate rows', async ({
  page,
}, info) => {
  const { heatmap, sensitivity, table } = await openStudy(page)
  await expect(heatmap.getByRole('button')).toHaveCount(12)
  await expect(heatmap.locator('tbody tr')).toHaveCount(4)
  const winner = heatmap.getByRole('button', { name: /^Candidate 4 ·/ })
  await expect(winner).toContainText('0.041284')
  await expect(sensitivity.locator('.charts > *')).toHaveCount(3)
  const rows = table.locator('tr.candidate')
  await expect(rows).toHaveCount(12)
  await expect(rows.first()).toContainText('Candidate 4')
  await expect(rows.first()).toContainText('Winner')
  await expect(rows.first()).toContainText('+3.82%')
  await expect(rows.filter({ hasText: /Baseline/ })).toContainText('Candidate 1')
  await expect(table).toContainText(/vs baseline/i)
  await expect(table.getByRole('columnheader', { name: /seed/i })).toHaveCount(0)
  await expect(page.getByLabel('Validation metric')).toBeVisible()
  await expect(page.getByText('No recorded values')).toHaveCount(0)
  await expect(page.getByRole('region', { name: 'Trial curves' })).toHaveCount(0)
  await expect(table).toContainText('Discovery 1 → 0.25')
  await expect(sensitivity.locator('polyline')).toHaveCount(10)
  await page.screenshot({ path: info.outputPath('parameters.png'), fullPage: true })
  await page.getByRole('button', { name: 'Filters', exact: true }).click()
  await page.getByLabel('Filter by Discovery').selectOption('0.25')
  await expect(rows).toHaveCount(3)
  await expect(heatmap.getByRole('button')).toHaveCount(3)
  await page.getByLabel('Sensitivity parameter').selectOption({ label: 'Seasonality' })
  await expect(sensitivity.locator('.charts > *')).toHaveCount(1)
  await expect(sensitivity.locator('polyline')).toHaveCount(1)
  await page.getByRole('button', { name: 'Clear filters' }).click()
  await page.getByRole('button', { name: 'Filters', exact: true }).click()
  await page.getByLabel('Sensitivity parameter').selectOption('')
  await heatmap.getByLabel('Columns').selectOption({ label: 'Repeat' })
  await expect(heatmap.locator('tbody tr')).toHaveCount(6)
  await heatmap.getByLabel('Columns').selectOption({ label: 'Seasonality' })
  await table.getByRole('button', { name: 'Repeat', exact: true }).click()
  await expect(rows.first()).toContainText(/Candidate 1[012]/)
  await page.setViewportSize({ width: 390, height: 844 })
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await page.screenshot({ path: info.outputPath('parameters-mobile.png'), fullPage: true })
  await winner.click()
  await expect(page).toHaveURL(/runs\/run\/trial-4\?.*uid=trial-4-uid/)
})

test('switching validation metrics ranks only matching reports and keeps the study winner', async ({
  page,
}) => {
  const { table } = await openStudy(page)
  await page.getByLabel('Validation metric').selectOption('final/validation/precision_at_k')
  const rows = table.locator('tr.candidate')
  await expect(rows.first()).toContainText('Candidate 6')
  await expect(rows.filter({ hasText: /Winner/ })).toContainText('Candidate 4')
  await expect(table).not.toContainText('0.99')
})

test('verified ranking diagnostics show the row population and exclude stale reports', async ({
  page,
}) => {
  const { table } = await openStudy(page, true)
  const rows = table.locator('tr.candidate')
  await expect(rows.first()).toContainText('25% (25 of 100)')
  await expect(rows.first()).toContainText('0.041284 overall')
  await expect(rows.first()).toContainText('0.16514 on nonempty rows')
  await expect(rows.filter({ hasText: 'Candidate 12' })).not.toContainText('25 of 100')
})
