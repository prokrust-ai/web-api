import { expect, test, type Page } from '@playwright/test'
import { frames, mockApi, navigate, resource, signIn } from './mock-api'

async function studyFixture(page: Page, count = 4) {
  const { records } = await mockApi(page)
  const query = records.PredictionQuery![0]!
  const queryRef = { name: query.name, uid: query.uid }
  const rates = [0.001, 0.003, 0.005, 0.01].slice(0, count / 2)
  const study = resource(
    'rank-sweep',
    {
      objective: 'ValidationNdcgAtK',
      seeds: ['44', '67'],
      template: { queryRef: { name: query.name } },
      grid: { learningRates: rates },
    },
    'Succeeded',
  )
  study.status.pinnedInputs = { query: queryRef }
  const runs = Array.from({ length: count }, (_, index) =>
    resource(
      'child-' + index,
      { queryRef: { name: query.name }, model: { learningRate: rates[Math.floor(index / 2)] } },
      'Succeeded',
    ),
  )
  const trials = runs.map(({ name, uid }, index) => ({
    trainingRun: { name, uid },
    modelRef: { name: 'model-' + index, uid: 'model-uid-' + index },
    phase: 'Succeeded',
    candidateIndex: Math.floor(index / 2),
    seed: index % 2 ? '67' : '44',
    validationScore: [0.152, 0.109, 0.143, 0.139, 0.135, 0.12, 0.118, 0.116][index]!,
  }))
  study.status.trials = trials
  study.status.winner = { ...trials[2], meanValidationScore: 0.141 }
  records.Model = trials.map((trial) => ({
    ...resource(trial.modelRef.name, {
      trainingRunRef: trial.trainingRun,
      task: 'CategoryRanking',
    }),
    uid: trial.modelRef.uid,
  }))
  records.TrainingStudy = [study]
  records.TrainingRun = runs
  let inflight = 0,
    peak = 0
  const state = { unavailable: '', incompatible: '', partial: '', wrong: '', live: '', revision: 1 }
  const calls: {
    scope: { uid: string }
    metricKeys?: string[]
    axis?: string
    maxPoints?: number
  }[] = []
  await page.route(
    /\.TrainingService\/(GetTrainingDiagnosticsSummary|GetTrainingMetricSeries)$/,
    async (route) => {
      const request = route.request()
      const body = request.postDataJSON()
      calls.push(body)
      const { uid, name, attemptUid } = body.scope
      const index = runs.findIndex((r) => uid === r.uid && name === r.name)
      expect(index).toBeGreaterThanOrEqual(0)
      if (body.maxPoints === 2000)
        return route.fulfill({ json: { resourceUid: uid, attemptUid, revision: '1', series: [] } })
      const common = {
        resourceUid: uid,
        attemptUid: 'current-' + uid,
        revision: String(uid === state.live ? state.revision : 1),
      }
      const send = (json: object) => route.fulfill({ json })
      inflight++
      peak = Math.max(peak, inflight)
      try {
        if (index === 0) await new Promise((resolve) => setTimeout(resolve, 35))
        if (request.url().endsWith('GetTrainingDiagnosticsSummary')) {
          if (uid === state.unavailable)
            return route.fulfill({
              status: 403,
              json: { code: 'permission_denied', message: 'History access denied' },
            })
          return send({
            ...common,
            trainingRunUid: uid,
            axes: ['epoch', 'elapsed'],
            phase: 'Succeeded',
            availability:
              uid === state.partial ? 'Partial' : uid === state.live ? 'Live' : 'Sealed',
            descriptors: [
              {
                key: 'train/loss',
                label: 'Training loss',
                split: 'Train',
                unit: 'nats',
                direction: 'minimize',
              },
              {
                key: 'validation/ndcg_at_k',
                label: 'NDCG@10',
                split: 'Validation',
                unit: uid === state.incompatible ? 'nats' : 'fraction',
                parameters: { k: '10' },
                direction: 'maximize',
              },
              { key: 'final/test/ndcg_at_k', label: 'Test NDCG@10', split: 'Test' },
            ],
          })
        }
        expect(attemptUid).toBe(common.attemptUid)
        expect(body.metricKeys).toHaveLength(1)
        expect(body.maxPoints).toBe(500)
        return send({
          ...common,
          resourceUid: uid === state.wrong ? 'replacement' : uid,
          series: [
            {
              key: body.metricKeys[0],
              points: Array.from({ length: 12 }, (_, i) => i + 1).map((epoch) => ({
                epoch,
                elapsedMs: String(epoch * 46000),
                sequence: String(epoch * 2),
                value:
                  body.metricKeys[0] === 'train/loss'
                    ? 0.72 * Math.exp(-epoch * (0.25 + index * 0.04)) + 0.06 + index * 0.005
                    : trials[index]!.validationScore *
                        (1 - 0.74 * Math.exp(-epoch * (0.24 + index * 0.065))) +
                      0.003 * Math.sin(index * 3 + epoch),
              })),
            },
          ],
          gaps: uid === state.partial ? [{ sequence: '3', kind: 'Gap' }] : [],
        })
      } finally {
        inflight--
      }
    },
  )
  await page.route('**/*.TrainingService/GetTrainingDiagnosticEvents', (route) => {
    const { uid, attemptUid } = route.request().postDataJSON().scope
    return route.fulfill({ json: { resourceUid: uid, attemptUid, revision: '1' } })
  })
  await signIn(page)
  return {
    runs,
    state,
    calls,
    peak: () => peak,
    open: () =>
      navigate(
        page,
        `/queries/${query.name}/runs/study/${study.name}?queryUid=${query.uid}&uid=${study.uid}`,
      ),
  }
}

test('study compares all trials and restores metric and axis after a child visit', async ({
  page,
}, info) => {
  const { open, peak } = await studyFixture(page)
  await open()
  const comparison = page.getByRole('region', { name: 'Trial curves' })
  await expect(comparison.getByRole('img')).toHaveAccessibleName(
    /NDCG@10 by epoch.*Candidate 2 · Seed 67/,
  )
  await expect(comparison).toContainText('4 of 4 trials plotted')
  const refresh = comparison.getByRole('button', { name: 'Refresh trial curves', exact: true })
  await expect(refresh).toHaveText('Refresh trial curves')
  await expect(refresh.locator('svg')).toHaveCount(0)
  expect(peak()).toBeLessThanOrEqual(2)
  await expect(comparison.getByRole('option', { name: /Test/ })).toHaveCount(0)
  const table = page.getByRole('region', { name: 'Study selection' })
  await expect(table).toContainText('Selection by mean validation NDCG@10')
  await expect(table.getByRole('link', { name: 'Selected model' })).toHaveAttribute(
    'href',
    /models\/model-2.*uid=model-uid-2/,
  )
  await expect(table.locator('.candidate:not(.labels)').first()).toContainText('Candidate 2')
  await expect(table.locator('.mean').first()).toContainText('0.141')
  await expect(table.getByRole('link', { name: /^Candidate / })).toHaveCount(4)
  await page.screenshot({ path: info.outputPath('study.png'), fullPage: true })
  await comparison.getByLabel('Chart metric').selectOption('train/loss')
  await comparison.getByLabel('X axis').selectOption('elapsed')
  await expect(comparison.getByRole('img')).toHaveAccessibleName(/Training loss by elapsed time/)
  await expect(table.getByRole('link', { name: 'Selected model' })).toHaveAttribute(
    'href',
    /studyUid=rank-sweep-uid.*studyMetric=train\/loss.*studyAxis=elapsed/,
  )
  await table.getByRole('link', { name: /Candidate 1 · Seed 67/ }).click()
  await expect(page).toHaveURL(/runs\/run\/child-1\?.*uid=child-1-uid/)
  await page.getByRole('link', { name: /All trials in rank-sweep/ }).click()
  await expect(comparison.getByLabel('Chart metric')).toHaveValue('train/loss')
  await expect(comparison.getByLabel('X axis')).toHaveValue('elapsed')
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(comparison.getByRole('img')).toBeVisible()
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await page.screenshot({ path: info.outputPath('study-mobile.png'), fullPage: true })
})

test('study isolates mismatched identities, units and denied histories and refreshes live trials', async ({
  page,
}) => {
  const { state, runs, calls, open } = await studyFixture(page, 6)
  state.partial = runs[0]!.uid
  state.incompatible = runs[1]!.uid
  state.unavailable = runs[2]!.uid
  state.wrong = runs[3]!.uid
  state.live = runs[4]!.uid
  await open()
  await expect(page.getByText(/3 of 6 trials plotted/)).toBeVisible()
  await expect(page.getByText('Partial history', { exact: true })).toBeVisible()
  await expect(page.getByText('No matching metric', { exact: true })).toBeVisible()
  await expect(page.getByText(/History access denied/)).toBeVisible()
  await expect(page.getByText(/Trial history changed/)).toBeVisible()
  expect(
    calls.filter((call) => call.metricKeys && call.scope.uid === state.incompatible),
  ).toHaveLength(0)
  state.revision++
  await expect
    .poll(() => calls.filter((call) => call.metricKeys && call.scope.uid === state.live).length, {
      timeout: 10000,
    })
    .toBeGreaterThan(1)
  expect(calls.filter((call) => call.metricKeys && call.scope.uid === state.partial)).toHaveLength(
    1,
  )
})

test('crowded study shows individual curves for every child', async ({ page }, info) => {
  const { open } = await studyFixture(page, 8)
  await open()
  const curves = page.getByRole('region', { name: 'Trial curves' })
  await expect(curves).toContainText('8 of 8 trials plotted on shared scales')
  await expect(curves.getByRole('img')).toHaveCount(8)
  await page.screenshot({ path: info.outputPath('study-crowded.png'), fullPage: true })
})

test('live logs merge verified main pods, rediscover stages and stop after leaving the view', async ({
  page,
}, info) => {
  const { records } = await mockApi(page)
  const run = records.TrainingRun![0]!
  run.status.workflowRef = { name: 'wf', uid: 'workflow' }
  const samples: Record<string, string[]> = {
    'wf-prepare-12': [
      'Loaded 12,036 examples from the graph snapshot.',
      ...Array.from({ length: 60 }, (_, i) => `Preparing partition ${i}`),
      'x'.repeat(300),
    ],
    'wf-train-42': [
      'Epoch 5 · step 780 · validation loss 0.291',
      'Epoch 6 · step 936 · validation loss 0.265',
      'Selected checkpoint at epoch 6.',
    ],
    'wf-report-67': ['Computing validation metrics…'],
  }
  const calls: string[] = []
  let lookups = 0
  await page.route(/\.TrainingService\/ListTrainingRunLogTargets$/, (route) => {
    expect(route.request().postDataJSON().uid).toBe(run.uid)
    lookups++
    const target = { container: 'main', phase: 'Running' }
    return route.fulfill({
      json: {
        targets: [
          { ...target, podName: 'wf-train-42' },
          { ...target, podName: 'wf-train-42', container: 'wait' },
          { ...target, podName: 'wf-prepare-12', phase: 'Succeeded' },
          { ...target, podName: 'wf-report-67', phase: lookups > 1 ? 'Running' : 'Pending' },
        ],
      },
    })
  })
  await page.route(/\.TrainingService\/StreamTrainingRunLogs$/, (route) => {
    const body = JSON.parse(route.request().postDataBuffer()!.subarray(5).toString())
    expect(body).toMatchObject({ uid: run.uid, container: 'main', tailLines: '500' })
    calls.push(body.podName)
    return route.fulfill({
      contentType: 'application/connect+json',
      body: frames(
        samples[body.podName]!.map((line) => ({ podName: body.podName, container: 'main', line })),
      ),
    })
  })
  await signIn(page)
  await navigate(
    page,
    `/queries/existing-query/runs/run/${run.name}?queryUid=existing-query-uid&uid=${run.uid}&view=logs`,
  )
  const output = page.getByRole('log', { name: 'Main container logs' })
  await expect(output).toContainText('[train / wf-train-42]')
  await expect(output).toContainText('Loaded 12,036 examples')
  const tail = page.getByText('Latest 500 lines across all main containers', { exact: false })
  await expect(tail).toBeInViewport()
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(0)
  await page.evaluate(() => window.scrollTo(0, 0))
  await expect(tail).not.toBeInViewport()
  await expect(output).toContainText('Computing validation metrics', { timeout: 10000 })
  expect(await page.evaluate(() => window.scrollY)).toBe(0)
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 720 })
    expect(
      await output.evaluate(
        (node) =>
          node.clientHeight > window.innerHeight &&
          node.scrollHeight <= node.clientHeight + 1 &&
          node.scrollWidth <= node.clientWidth + 1 &&
          document.documentElement.scrollWidth <= window.innerWidth,
      ),
    ).toBe(true)
  }
  await page.setViewportSize({ width: 1280, height: 720 })
  expect(calls.filter((pod) => pod === 'wf-prepare-12')).toHaveLength(1)
  await expect(output.getByText('Selected checkpoint at epoch 6.', { exact: true })).toHaveCount(1)
  await page.screenshot({ path: info.outputPath('logs.png'), fullPage: true })
  await page.getByRole('link', { name: 'Charts', exact: true }).click()
  await expect(output).toHaveCount(0)
  const count = lookups
  await page.clock.install()
  await page.clock.fastForward(7000)
  expect(lookups).toBe(count)
})
