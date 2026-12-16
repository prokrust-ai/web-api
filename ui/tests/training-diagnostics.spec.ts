import { test, expect, type Locator, type Page, type Route } from '@playwright/test'
import { readFile } from 'node:fs/promises'
import { mockApi, navigate } from './mock-api'

const queryPath = '/queries/existing-query'
const runs = `${queryPath}/runs/run/existing-run?queryUid=existing-query-uid&uid=existing-run-uid`
const descriptor = (key: string, label: string, split: string, unit = 'dimensionless') => ({
  key,
  label,
  split,
  unit,
  direction: unit === 'fraction' ? 'maximize' : 'minimize',
  reduction: 'mean',
  countUnit: 'examples',
  semantics: split === 'train' ? 'online_objective' : 'validation',
})
const metrics = [
  descriptor('validation.loss', 'Validation log loss', 'validation'),
  descriptor('validation.f1', 'Validation Micro-F1', 'validation', 'fraction'),
  descriptor('training.loss', 'Online training objective', 'train'),
  descriptor('test.loss', 'Per-epoch test loss', 'test'),
  {
    ...descriptor('final/validation/loss', 'Final objective', 'validation', 'nats'),
    semantics: 'FinalEvaluation',
  },
]
const digest = 'sha256:' + 'a'.repeat(64)
const access = { id: 'a'.repeat(64), namespace: 'team-a', service_account: 'reader' }
const raw = '{"schemaVersion":1}\n{"sequence":1,"value":0.42}\n'

async function fixture(
  page: Page,
  artifactRead: (route: Route, respond: () => Promise<void>) => Promise<void> = (_, respond) =>
    respond(),
) {
  const mock = await mockApi(
    page,
    (headers, namespace) =>
      namespace === access.namespace &&
      headers['x-prokrust-context'] === access.id &&
      headers['x-prokrust-csrf'] === '1' &&
      !headers.authorization,
  )
  await page.route('**/auth/providers', (route) =>
    route.fulfill({
      json: { providers: [{ id: 'oidc', login_url: '/auth/login/oidc' }] },
    }),
  )
  await page.route('**/auth/session', (route) =>
    route.fulfill({
      json: {
        identity: {
          provider: 'oidc',
          issuer: 'https://auth.example.test/',
          subject: 'reader',
          email: null,
          groups: [],
        },
        contexts: [access],
        expires_in_seconds: 3600,
      },
    }),
  )
  const run = mock.records.TrainingRun![0]!
  const model = mock.records.Model![0]!
  await page.route(/\.PerformanceService\/(List|Targets)$/, (route) => {
    const request = route.request()
    expect(request.method()).toBe('POST')
    expect(request.headers()).toMatchObject({
      'x-prokrust-context': access.id,
      'x-prokrust-csrf': '1',
    })
    expect(request.postDataJSON()).toEqual({
      namespace: access.namespace,
      targetRef: { kind: 'TrainingRun', name: run.name, uid: run.uid },
    })
    return route.fulfill({
      json: request.url().endsWith('/List') ? { items: [] } : { targets: [] },
    })
  })
  const current = {
    interval: false,
    ranking: false,
    availability: 'Live',
    revision: 1,
    phase: 'Running',
    updatedAt: new Date().toISOString(),
    evaluationMode: 'Full',
    stopReason: '',
    stage: 'Fitting',
    epoch: 7,
    completedEpochs: 6,
    attemptUid: 'attempt-2',
    corrupt: false,
    wrongIdentity: false,
    axes: ['epoch', 'step', 'elapsed'],
    backend: 'CUDA',
  }
  const requests: { method: string; body: any }[] = []
  const selected = {
    sequence: '15',
    kind: 'CheckpointSelected',
    metricKey: 'validation.loss',
    elapsedMs: '1020000',
    optimizerStep: '2520',
    epoch: 6,
    value: 0.38,
    checkpointId: 'epoch-6',
  }
  await page.route(/\.TrainingService\/Get(?:Model|TrainingRun)Report$/, async (route) => {
    const isModel = route.request().url().endsWith('GetModelReport')
    const split = { meanLoss: 0.38, count: 63, taskMetrics: { microF1: 0.74 } }
    const empty = { rows: 0, nonemptyRows: 0, hits: 0, recallAtKNonempty: null }
    const ranking = {
      ...split,
      taskMetrics: {
        recallAtK: 0.125,
        ndcgAtK: 0.08,
        rankingDiagnostics: {
          k: 10,
          rows: 40,
          nonemptyRows: 10,
          hits: 5,
          temporal: {
            repeat: { relevant: 8, recommended: 10, hits: 4 },
            discovery: { relevant: 2, recommended: 10, hits: 1 },
            personalFrequency: {
              version: 1,
              ndcgAtK: 0.05,
              repeat: { relevant: 8, recommended: 20, hits: 3 },
              discovery: { relevant: 2, recommended: 0, hits: 0 },
            },
          },
          expectedRandomHits: 0.5,
          liftOverRandom: 10,
          recallAtKNonempty: 0.5,
          seenTrainingPairs: 1,
          distinctPositivePairs: 10,
          cohorts: {
            trainingPositive: { rows: 25, nonemptyRows: 10, hits: 5, recallAtKNonempty: 0.5 },
            trainingNegativeOnly: empty,
            newSource: { ...empty, rows: 15 },
          },
        },
      },
    }
    return artifactRead(route, () =>
      route.fulfill({
        json: {
          reportDigest: digest,
          trainingRunUid: isModel ? model.spec.trainingRunRef.uid : run.uid,
          evaluationMode: current.evaluationMode,
          reportJson: JSON.stringify({
            selectedEpoch: 6,
            ...(current.interval ? { selectedOptimizerStep: 2520 } : {}),
            train: split,
            validation: current.ranking ? ranking : split,
            test: current.ranking ? ranking : split,
          }),
        },
      }),
    )
  })
  await page.route(
    /\.TrainingService\/(?:GetTrainingDiagnosticsSummary|GetTrainingMetricSeries|GetTrainingDiagnosticEvents|ExportTrainingDiagnostics)$/,
    async (route) => {
      const method = route.request().url().split('/').at(-1)!
      const body = route.request().postDataJSON()
      const scope = body.scope
      requests.push({ method, body })
      expect(route.request().headers()['x-prokrust-context']).toBe(access.id)
      expect(scope.namespace).toBe('team-a')
      const isModel = scope.resourceKind === 'Model'
      const owner = isModel ? model : run
      expect(scope.name).toBe(owner.name)
      expect(scope.uid).toBe(owner.uid)
      const hasAttempt = ['Live', 'Partial', 'Sealed'].includes(current.availability)
      const attemptUid = scope.attemptUid || (hasAttempt ? current.attemptUid : '')
      const attempt = {
        resourceUid: current.wrongIdentity ? 'wrong-uid' : owner.uid,
        attemptUid,
        revision: String(current.revision),
      }
      const older = attemptUid === 'attempt-1'
      const send = (json: Record<string, unknown>) =>
        artifactRead(route, () => route.fulfill({ json }))
      if (current.corrupt)
        return route.fulfill({
          status: 500,
          json: { code: 'data_loss', message: 'Chunk checksum mismatch.' },
        })
      switch (method) {
        case 'GetTrainingDiagnosticsSummary': {
          const stateToken = `state-${current.revision}-${attemptUid}`
          const trainingRunUid = isModel ? model.spec.trainingRunRef.uid : run.uid
          if (body.ifStateToken === stateToken && body.ifRevision === attempt.revision) {
            return send({ ...attempt, trainingRunUid, notModified: true })
          }
          return send({
            ...attempt,
            trainingRunUid,
            stateToken,
            availability: older ? 'Partial' : current.availability,
            phase: older ? 'Failed' : current.phase,
            attempts: hasAttempt
              ? [
                  { uid: 'attempt-1', phase: 'Failed' },
                  { uid: 'attempt-2', phase: current.phase },
                ]
              : [],
            stage: current.stage,
            updatedAt: current.updatedAt,
            epoch: current.epoch,
            epochLimit: 12,
            completedEpochs: current.completedEpochs,
            elapsedMs: '1104000',
            optimizerStep: '2944',
            descriptors: hasAttempt ? metrics : [],
            selection: hasAttempt ? selected : undefined,
            axes: current.axes,
            evaluationMode: current.evaluationMode,
            stopReason: older ? 'Worker evicted' : current.stopReason,
            provenance: {
              engine: current.backend === 'CUDA' ? 'Burn' : 'Scalar',
              backend: current.backend,
              seed: '42',
              ...(current.interval ? { validationIntervalSteps: '120' } : {}),
            },
            finalReportDigest: current.availability === 'Sealed' && !older ? digest : '',
          })
        }
        case 'GetTrainingMetricSeries': {
          expect(scope.attemptUid).toBeTruthy()
          expect(body.maxPoints).toBe(2000)
          expect(body.metricKeys).not.toContain('test.loss')
          expect(body.metricKeys).not.toContain('final/validation/loss')
          const point = (epoch: number, value?: number) => ({
            epoch,
            value,
            sequence: String(epoch * 2),
            optimizerStep: String(epoch * 420),
            elapsedMs: String(epoch * 170000),
            count: String(epoch * 11),
          })
          const series = (body.metricKeys as string[]).map((key) => ({
            key,
            points: Array.from({ length: older ? 2 : current.completedEpochs }, (_, index) => {
              const epoch = index + 1
              if (key === 'training.loss' && epoch === 2) return point(epoch)
              const curve = [0.69, 0.56, 0.48, 0.43, 0.4, 0.38, 0.39, 0.42, 0.43, 0.45]
              return {
                ...point(epoch, key === 'validation.f1' ? 0.3 + epoch * 0.05 : curve[index]),
                ...(key === 'training.loss'
                  ? { weightSum: 12, windowStartElapsedMs: String(epoch * 170000 - 50) }
                  : {}),
              }
            }).filter((point) => {
              const coordinate =
                body.axis === 'epoch'
                  ? point.epoch
                  : body.axis === 'step'
                    ? point.optimizerStep
                    : point.elapsedMs
              return (
                (!body.cursor || point.epoch >= current.completedEpochs - 1) &&
                (!body.from || BigInt(coordinate) >= BigInt(body.from)) &&
                (!body.to || BigInt(coordinate) <= BigInt(body.to))
              )
            }),
          }))
          return send({
            ...attempt,
            series,
            gaps: [{ sequence: '9', kind: 'Gap', elapsedMs: '800000', droppedCount: '1' }],
            cursor: `series-${current.revision}`,
            downsampled: Boolean(body.from || body.to),
          })
        }
        case 'GetTrainingDiagnosticEvents':
          return send({
            ...attempt,
            cursor: `events-${current.revision}`,
            events: [
              { sequence: '1', kind: 'Stage', stage: 'Fitting', elapsedMs: '120000' },
              selected,
            ],
          })
        default:
          return send({
            ...attempt,
            jsonl: body.cursor ? raw.split('\n')[1] + '\n' : raw.split('\n')[0] + '\n',
            cursor: 'page-2',
            hasMore: !body.cursor,
          })
      }
    },
  )
  return { ...mock, run, model, current, requests }
}

async function canvasDrawn(chart: Locator) {
  await expect(chart).toBeVisible()
  await expect
    .poll(async () =>
      chart.evaluate((node: HTMLCanvasElement) => {
        const ctx = node.getContext('2d')!
        const rgba = ctx.getImageData(0, 0, node.width, node.height).data
        return rgba.some((alpha, index) => index % 4 === 3 && alpha > 0)
      }),
    )
    .toBe(true)
}

async function canvasUsesColor(chart: Locator, color: [number, number, number]) {
  await expect
    .poll(() =>
      chart.evaluate((node: HTMLCanvasElement, target) => {
        const rgba = node.getContext('2d')!.getImageData(0, 0, node.width, node.height).data
        return rgba.some(
          (_, index) =>
            index % 4 === 0 &&
            rgba[index + 3]! > 200 &&
            target.every((channel, offset) => Math.abs(rgba[index + offset]! - channel) < 5),
        )
      }, color),
    )
    .toBe(true)
}

for (const kind of ['TrainingRun', 'Model'] as const) {
  test(`${kind} loads final evaluation after the two initial artifact reads and retains it across axes`, async ({
    page,
  }) => {
    let releaseInitial!: () => void
    let releaseAxis!: () => void
    const initialHistory = new Promise<void>((resolve) => (releaseInitial = resolve))
    const axisHistory = new Promise<void>((resolve) => (releaseAxis = resolve))
    let activeReads = 0
    let axisReads = 0
    let reportReads = 0
    const rejected: string[] = []
    const { current, run, model, records } = await fixture(page, async (route, respond) => {
      const method = route.request().url().split('/').at(-1)!
      if (method.endsWith('Report')) reportReads++
      if (activeReads === 2) {
        rejected.push(method)
        return route.fulfill({ status: 429, json: { code: 'resource_exhausted' } })
      }
      activeReads++
      try {
        if (method === 'GetTrainingDiagnosticEvents') await initialHistory
        if (method === 'GetTrainingMetricSeries') {
          if (route.request().postDataJSON().axis === 'epoch') await initialHistory
          else {
            axisReads++
            await axisHistory
          }
        }
      } finally {
        activeReads--
      }
      await respond()
    })
    current.availability = 'Sealed'
    current.phase = run.status.phase = 'Succeeded'
    if (kind === 'Model') records.TrainingRun = []
    const path = kind === 'Model' ? `/model/${model.name}?uid=${model.uid}&view=diagnostics` : runs

    try {
      await page.goto(`/ui${path}&attempt=attempt-2`)
      await expect.poll(() => activeReads).toBe(2)
      await expect(page.getByRole('heading', { name: 'Final evaluation' })).toHaveCount(0)
      expect(reportReads).toBe(0)
      releaseInitial()

      const validation = page.getByRole('rowheader', { name: 'Validation', exact: true })
      await expect(validation).toBeVisible()
      expect(reportReads).toBe(1)
      const report = await page
        .getByRole('region', { name: 'Final evaluation results' })
        .elementHandle()
      await page.getByRole('radio', { name: 'Optimizer step' }).check()
      await expect.poll(() => axisReads).toBe(1)
      await expect(validation).toBeVisible()
      expect(await report.evaluate((element) => element.isConnected)).toBe(true)
      expect(reportReads).toBe(1)
      releaseAxis()
      await canvasDrawn(page.getByRole('img', { name: /Validation log loss by optimizer step/ }))
      expect(await report.evaluate((element) => element.isConnected)).toBe(true)
      expect(reportReads).toBe(1)
      expect(rejected).toEqual([])
    } finally {
      releaseInitial()
      releaseAxis()
    }
  })
}

for (const width of [1440, 390]) {
  test(`run tabs stay in place when switching views at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 })
    await fixture(page)
    await page.goto('/ui' + runs)
    const navigation = page.getByRole('navigation', { name: 'Training run detail navigation' })
    const positions = () =>
      navigation.getByRole('link').evaluateAll((links) =>
        links.map((link) => {
          const { x, y, width, height } = link.getBoundingClientRect()
          return { x, y, width, height }
        }),
      )
    const diagnostics = page.getByText('6 of 12 epochs complete')
    await expect(diagnostics).toBeVisible()
    await page.evaluate(() => document.fonts.ready)
    const initial = await positions()
    for (const [name, content] of [
      ['Details', page.getByText('Resource specification and status', { exact: true })],
      ['Live logs', page.getByRole('heading', { name: 'Live Pod logs' })],
      ['Charts', diagnostics],
    ] as const) {
      const tab = navigation.getByRole('link', { name, exact: true })
      await tab.click()
      await expect(tab).toHaveAttribute('aria-current', 'page')
      await expect(content).toBeVisible()
      expect(await positions(), name).toEqual(initial)
    }
  })
}

test('live history follows committed revisions, preserves range on reload and exports raw records', async ({
  page,
}, info) => {
  const { current, requests } = await fixture(page)
  await page.setViewportSize({ width: 1440, height: 1050 })
  await page.goto('/ui' + runs)
  const validation = page.getByRole('img', { name: /Validation log loss by epoch/ })
  await canvasDrawn(validation)
  await canvasDrawn(page.getByRole('img', { name: /Online training objective by epoch/ }))
  await expect(page).toHaveURL(/attempt=attempt-2/)
  await expect(page.getByText('6 of 12 epochs complete')).toBeVisible()
  await expect(page.getByText('Best checkpoint so far', { exact: true })).toBeVisible()
  await expect(page.getByText('Epoch 6', { exact: true })).toBeVisible()
  await expect(page.getByText('Selected checkpoint', { exact: true })).toHaveCount(0)
  await expect(validation).toHaveAccessibleName(/Best so far · epoch 6/)
  await page.screenshot({ path: info.outputPath('running-desktop.png'), fullPage: true })

  await page.clock.install()
  await page.getByRole('button', { name: 'Pause updates', exact: true }).click()
  const reads = requests.length
  current.revision++
  current.completedEpochs = 7
  await page.clock.fastForward(7000)
  expect(requests).toHaveLength(reads)
  await expect(page.getByText('Updates paused. Training continues.')).toBeVisible()
  await page.getByRole('button', { name: 'Resume live updates', exact: true }).click()
  await expect(page.getByText('7 of 12 epochs complete')).toBeVisible()
  expect(requests.some((request) => request.body.ifStateToken === 'state-1-attempt-2')).toBe(true)
  await expect.poll(() => requests.some((request) => request.body.cursor === 'series-1')).toBe(true)
  await expect(validation).toHaveAccessibleName(/Latest recorded value 0.39/)
  await page.getByText('View recorded values', { exact: true }).click()
  await expect(
    page.getByRole('table', { name: /Validation log loss · exact/ }).getByRole('row'),
  ).toHaveCount(8)
  await page.getByText('View recorded values', { exact: true }).click()

  await page
    .getByRole('combobox', { name: 'Validation metric', exact: true })
    .selectOption('validation.f1')
  await page.getByRole('radio', { name: 'Optimizer step' }).check()
  const f1 = page.getByRole('img', { name: /Validation Micro-F1 by optimizer step/ })
  await canvasDrawn(f1)
  await expect(f1).not.toHaveAccessibleName(/Best so far/)
  await page.getByText('Chart range', { exact: true }).click()
  await page.getByLabel('From step').fill('2100')
  await page.getByLabel('To step').fill('2600')
  await page.getByRole('button', { name: 'Apply range' }).click()
  await expect.poll(() => requests.at(-1)?.body.from).toBe('2100')
  await page.reload()
  await expect(page.getByLabel('Validation metric')).toHaveValue('validation.f1')
  await expect(page.getByRole('radio', { name: 'Optimizer step' })).toBeChecked()
  await expect(page).toHaveURL(/from=2100&to=2600/)
  await page.getByText('View recorded values', { exact: true }).focus()
  await page.keyboard.press('Enter')
  await expect(page.getByRole('table', { name: /Validation Micro-F1 · exact/ })).toBeVisible()
  await expect(page.getByRole('cell', { name: /fraction/ }).first()).toBeVisible()
  const download = page.waitForEvent('download')
  await page.getByRole('button', { name: 'Download JSONL' }).click()
  const file = await download
  expect(file.suggestedFilename()).toBe('existing-run-attempt-2.jsonl')
  expect(await readFile((await file.path())!, 'utf8')).toBe(raw)
  await page.getByRole('link', { name: 'All logs' }).click()
  await expect(page.getByRole('heading', { name: 'Live Pod logs' })).toBeVisible()
  await expect(page).toHaveURL(/view=logs/)
})

test('completed and interrupted histories render in the same view, including retained Model and mobile dark mode', async ({
  page,
}, info) => {
  const { current, run, model, records } = await fixture(page)
  await page.setViewportSize({ width: 1440, height: 1050 })
  current.availability = 'Sealed'
  current.phase = 'Succeeded'
  current.completedEpochs = 10
  current.epoch = 10
  current.evaluationMode = 'ValidationOnly'
  current.stopReason = 'EarlyStopping'
  run.status.phase = 'Succeeded'
  await page.goto('/ui' + runs)
  await canvasDrawn(page.getByRole('img', { name: /Validation log loss by epoch/ }))
  await expect(page.getByText('Selected checkpoint', { exact: true })).toBeVisible()
  await expect(page.getByText('Epoch 6', { exact: true })).toBeVisible()
  await expect(page.getByText('10 of 12 epochs complete')).toBeVisible()
  await expect(page.getByText('Early Stopping', { exact: true })).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Final evaluation' })).toBeVisible()
  await expect(page.getByRole('rowheader', { name: 'Validation', exact: true })).toBeVisible()
  await expect(page.getByText('Test evaluation not run for this trial.')).toBeVisible()
  await expect(page.getByRole('rowheader', { name: 'Test', exact: true })).toHaveCount(0)
  const refresh = page.getByRole('button', { name: 'Refresh report', exact: true })
  await expect(refresh).toHaveText('Refresh report')
  await expect(refresh.locator('svg')).toHaveCount(0)
  await page.screenshot({ path: info.outputPath('completed-desktop.png'), fullPage: true })

  await page.getByLabel('Attempt', { exact: true }).selectOption('attempt-1')
  await expect(page.getByText('Worker evicted', { exact: true })).toBeVisible()
  await expect(page.getByText('Best checkpoint so far', { exact: true })).toBeVisible()
  await expect(page.getByText('Selected checkpoint', { exact: true })).toHaveCount(0)
  await expect(page.getByText(/Some observations could not be saved/)).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Final evaluation' })).toHaveCount(0)
  await page.goBack()
  await expect(page.getByRole('heading', { name: 'Final evaluation' })).toBeVisible()

  model.status.trainingQueryRef = { name: 'existing-query', uid: 'existing-query-uid' }
  model.spec.trainingRunRef = { name: run.name, uid: run.uid }
  records.TrainingRun = []
  await navigate(
    page,
    `${queryPath}/models/${model.name}?queryUid=existing-query-uid&uid=${model.uid}`,
  )
  await page.getByRole('link', { name: 'Training history', exact: true }).click()
  const validation = page.getByRole('img', { name: /Validation log loss by epoch/ })
  const online = page.getByRole('img', { name: /Online training objective by epoch/ })
  await canvasDrawn(validation)
  await page.emulateMedia({ colorScheme: 'light' })
  await canvasUsesColor(validation, [20, 105, 138])
  await canvasUsesColor(online, [211, 69, 22])
  await expect(page.getByRole('heading', { name: 'Final evaluation' })).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await expect(page.locator('html')).toHaveCSS('background-color', 'rgb(10, 10, 11)')
  await expect(page.getByRole('columnheader', { name: 'Split', exact: true })).toHaveCSS(
    'background-color',
    'rgb(36, 36, 39)',
  )
  await canvasUsesColor(validation, [96, 191, 224])
  await canvasUsesColor(online, [239, 143, 103])
  const main = page.locator('main.workspace')
  await expect.poll(() => main.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true)
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await page.screenshot({ path: info.outputPath('retained-model-mobile-dark.png'), fullPage: true })
})

test('pending, stale, disabled, unsupported and integrity states keep resource identity and read behavior', async ({
  page,
}) => {
  const { current, requests } = await fixture(page)
  current.availability = 'Pending'
  await page.goto('/ui' + runs)
  await expect(page.getByText('Training metrics will appear when fitting starts.')).toBeVisible()
  await expect(page.locator('canvas')).toHaveCount(0)
  expect(requests.every((request) => request.method === 'GetTrainingDiagnosticsSummary')).toBe(true)
  current.availability = 'Live'
  current.revision++
  current.updatedAt = '2026-01-01T00:00:00Z'
  current.axes = ['epoch']
  current.backend = 'CPU'
  await expect(page.getByText(/No recent updates/)).toBeVisible({ timeout: 10000 })
  await expect(page.getByRole('radio', { name: 'Epoch' })).toBeChecked()
  await expect(page.getByRole('radio', { name: 'Optimizer step' })).toBeDisabled()
  await canvasDrawn(page.getByRole('img', { name: /Validation log loss by epoch/ }))
  current.corrupt = true
  await expect(page.getByRole('alert')).toContainText('Chunk checksum mismatch.', {
    timeout: 15000,
  })
  await expect(page.locator('canvas')).toHaveCount(2)
  await expect(page.getByText('Showing the last verified observations.')).toBeVisible()
  current.corrupt = false
  current.wrongIdentity = true
  await page.getByRole('button', { name: 'Retry diagnostics' }).click()
  await expect(page.getByRole('alert')).toContainText('Training diagnostics identity changed')
  current.wrongIdentity = false
  for (const [availability, message] of [
    ['Disabled', 'Training diagnostics were disabled for this run.'],
    ['Unsupported', 'This Web API cannot read the recorded diagnostics schema version.'],
    ['NotRecorded', 'Learning-curve history was not recorded.'],
  ]) {
    current.availability = availability!
    if (availability === 'NotRecorded') current.phase = 'Succeeded'
    current.revision++
    await navigate(page, '/data')
    await navigate(page, runs)
    await expect(page.getByText(message!, { exact: true })).toBeVisible()
    await expect(page.locator('canvas')).toHaveCount(0)
  }
})

async function setHidden(page: Page, hidden: boolean) {
  await page.evaluate((hidden) => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: hidden })
    document.dispatchEvent(new Event('visibilitychange'))
  }, hidden)
}

test('terminal history reconciles after discovery and a hidden tab, then settles on seal', async ({
  page,
}) => {
  const { current, run, requests } = await fixture(page)
  current.phase = run.status.phase = 'Succeeded'
  current.availability = 'NotRecorded'
  await page.clock.install()
  await page.goto('/ui' + runs)
  await expect(page.getByText('Learning-curve history was not recorded.')).toBeVisible()

  current.availability = 'Partial'
  current.revision++
  await page.clock.fastForward(5500)
  await canvasDrawn(page.getByRole('img', { name: /Validation log loss by epoch/ }))
  await expect(page.getByText('Committed partial history')).toBeVisible()
  await setHidden(page, true)
  const beforeSeal = requests.length
  current.availability = 'Sealed'
  current.revision++
  await page.clock.fastForward(12000)
  expect(requests).toHaveLength(beforeSeal)
  await setHidden(page, false)
  await expect(page.getByText('Saved history', { exact: true })).toBeVisible()
  await expect(page.getByRole('rowheader', { name: 'Validation', exact: true })).toBeVisible()
  const afterSeal = requests.length
  await page.clock.fastForward(25000)
  expect(requests).toHaveLength(afterSeal)
})

test('terminal history discovery stops after five unresolved reads', async ({ page }) => {
  const { current, run, requests } = await fixture(page)
  current.phase = run.status.phase = 'Succeeded'
  current.availability = 'NotRecorded'
  await page.clock.install()
  await page.goto('/ui' + runs)
  await expect(page.getByText('Learning-curve history was not recorded.')).toBeVisible()
  const readCount = () =>
    requests.filter(({ method }) => method === 'GetTrainingDiagnosticsSummary').length
  for (let count = 2; count <= 5; count++) {
    current.revision++
    current.completedEpochs = 6 + count
    await page.clock.fastForward(5500)
    await expect.poll(readCount).toBe(count)
    await expect(page.getByText(`${current.completedEpochs} of 12 epochs complete`)).toBeVisible()
  }
  await setHidden(page, true)
  await setHidden(page, false)
  await page.clock.fastForward(30000)
  expect(readCount()).toBe(5)
})

test('interval training identifies the selected step within its epoch', async ({ page }) => {
  const { run, current } = await fixture(page)
  // Retained models and some run responses have only the diagnostics provenance.
  run.status.phase = 'Succeeded'
  current.phase = 'Succeeded'
  current.availability = 'Sealed'
  current.interval = true
  await page.goto('/ui' + runs)
  await expect(
    page.getByRole('img', { name: /Validation log loss by optimizer step.*epoch 6.*step 2,520/i }),
  ).toBeVisible()
  await expect(page.getByText('Step 2,520', { exact: true })).toBeVisible()
  await expect(page.getByText(/Selected checkpoint · epoch 6 · step 2,520/)).toBeVisible()
})

for (const mode of ['Full', 'ValidationOnly']) {
  test(`ranking diagnostics show only evaluated splits for ${mode}`, async ({ page }) => {
    const { run, current } = await fixture(page)
    run.status.phase = current.phase = 'Succeeded'
    current.availability = 'Sealed'
    current.ranking = true
    current.evaluationMode = mode
    await page.goto('/ui' + runs)
    const summary = page.getByRole('region', { name: 'Validation ranking diagnostics' })
    await expect(summary.getByText('Positive-label rate').locator('..')).toContainText('25%')
    await expect(summary.getByText('10 of 40 rows', { exact: true })).toBeVisible()
    await expect(summary.getByText('NDCG@10 on all rows').locator('..')).toContainText('0.08')
    await expect(summary.getByText('NDCG@10 on nonempty rows').locator('..')).toContainText('0.32')
    await expect(summary.getByText('10×', { exact: true })).toBeVisible()
    await expect(summary.getByText('5 hits · 0.5 expected at random')).toBeVisible()
    await expect(summary.getByText('1 of 10', { exact: true })).toBeVisible()
    await expect(summary.getByRole('definition').filter({ hasText: '50%' })).toBeVisible()
    await expect(
      summary.getByText('NDCG lift over personal frequency').locator('..'),
    ).toContainText('60%')
    const groups = summary.getByRole('region', { name: 'Validation repeat and discovery' })
    await expect(groups.getByRole('row', { name: /Repeat Model/ })).toContainText('40%')
    await expect(groups.getByRole('row', { name: /Discovery Personal frequency/ })).toContainText(
      'Unavailable',
    )
    await summary.getByText('Breakdown by source history').click()
    await expect(summary.getByRole('row', { name: /New to evaluation/ })).toContainText(
      'Unavailable',
    )
    await expect(page.getByRole('region', { name: 'Test ranking diagnostics' })).toHaveCount(
      mode === 'Full' ? 1 : 0,
    )
  })
}

test('sealed training without observations puts the final report above compact history', async ({
  page,
}) => {
  const { current, run } = await fixture(page)
  current.availability = 'Sealed'
  current.phase = run.status.phase = 'Succeeded'
  current.completedEpochs = 0
  current.epoch = 0
  current.axes = ['elapsed']
  await page.goto('/ui' + runs + '&view=logs')
  const report = page.getByRole('heading', { name: 'Final evaluation' })
  const history = page.getByText('No learning curve recorded.')
  await expect(report).toBeVisible()
  await expect(history).toBeVisible()
  expect((await report.boundingBox())!.y).toBeLessThan((await history.boundingBox())!.y)
  await expect(page.locator('.chart-panel')).toHaveCount(0)
  await expect(page.getByRole('link', { name: /^(Live|All) logs$/ })).toHaveCount(0)
  await expect(page.getByRole('log')).toHaveCount(0)
})

test('failed training with no points preserves failure evidence and offers no live logs', async ({
  page,
}) => {
  const { current, run } = await fixture(page)
  current.availability = 'Partial'
  current.phase = run.status.phase = 'Failed'
  current.completedEpochs = 0
  run.status.failure = { code: 'TrainingFailed', message: 'Training worker stopped unexpectedly.' }
  await page.goto('/ui' + runs)
  await expect(page.getByText(/Training worker stopped unexpectedly/).first()).toBeVisible()
  await expect(
    page.getByText('Training ended without recorded values for the selected curves.'),
  ).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Final evaluation' })).toHaveCount(0)
  await expect(page.locator('.chart-panel')).toHaveCount(0)
  await expect(page.getByRole('link', { name: /^(Live|All) logs$/ })).toHaveCount(0)
})
