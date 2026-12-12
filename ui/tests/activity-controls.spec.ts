import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'

const ref = (kind: string, name: string) => ({ namespace: 'team-a', kind, name, uid: name })
const node = (kind: string, name: string, state: string) => ({
  id: name,
  resourceRef: ref(kind, name),
  displayName: name,
  phase: state,
  displayState: state,
})
const edge = (from: string, to: string, label: string, kind = 2) => ({ from, to, label, kind })

test('visible activity controls preserve tree choices through polling and share exact preparation inputs', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const preparation = node('SnapshotPreparation', 'prep', 'Running')
  const finished = node('GraphSnapshot', 'a-finished', 'Ready')
  const attention = node('TrainingStudy', 'needs-review', 'NeedsReview')
  const graph = node('GraphSnapshot', 'graph', 'Ready')
  const build = node('SnapshotBuild', 'build', 'Ready')
  const tables = Array.from({ length: 30 }, (_, i) => node('TableSnapshot', `table-${i}`, 'Ready'))
  mock.records.GraphSnapshot = [{ ...resource('graph', {}, 'Ready'), uid: 'graph' }]
  let replaced = false
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetGraphSnapshot', (route) =>
    route.fulfill({
      json: { ...resource('graph', {}, 'Ready'), uid: replaced ? 'replacement' : 'graph' },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [finished, preparation, attention] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) => {
    const { uid } = route.request().postDataJSON().rootRef
    return route.fulfill({
      json:
        uid === 'prep'
          ? {
              nodes: [preparation, graph, build, ...tables],
              edges: [
                ...tables.map((table) => edge('prep', table.id, table.id, 3)),
                edge('prep', 'graph', '$graph'),
                edge('graph', 'build', 'lastBuildRef', 1),
                ...tables.map((table) => edge('graph', table.id, table.id)),
              ],
            }
          : { nodes: [uid === attention.id ? attention : finished] },
    })
  })
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution', (route) =>
    route.fulfill({ json: { unavailableReason: 'WorkflowUnavailable' } }),
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const queue = page.getByRole('region', { name: 'Activity queue' })
  const row = (id: string) => queue.locator(`[data-activity-id="${id}"]`)
  const toggle = (id: string) => row(id).locator(':scope > summary')
  const filter = (name: string) =>
    queue.getByRole('group', { name: 'Activity state' }).locator(`[data-filter="${name}"]`)
  const control = (name: string) => queue.getByRole('button', { name, exact: true })
  await expect(
    queue.locator('.activity-request').first().locator(':scope > details'),
  ).toHaveAttribute('data-activity-id', 'prep')
  await expect(filter('All')).toHaveText('All 3')
  await expect(filter('Active')).toHaveText('Active 1')
  await expect(filter('Needs attention')).toHaveText('Needs attention 1')
  await expect(filter('Finished')).toHaveText('Finished 1')
  await expect(row('prep')).toHaveAttribute('open', '')
  await expect(row('a-finished')).not.toHaveAttribute('open')
  await expect(row('needs-review')).not.toHaveAttribute('open')
  await expect(row('graph')).not.toHaveAttribute('open')
  await expect(row('table-0')).toBeVisible()
  await expect(row('table-29')).toBeVisible()
  await expect(row('table-29')).not.toHaveAttribute('open')
  await expect(row('build')).toBeHidden()
  await toggle('graph').locator('.activity-row-icons').click()
  await expect(row('build')).toBeVisible()
  await expect(row('build')).not.toHaveAttribute('open')
  await expect(row('table-29')).toHaveCount(1)
  await row('graph').getByText('30 shared table inputs · listed under preparation').click()
  await row('graph').getByRole('button', { name: 'table-29 · table-29' }).click()
  await expect(toggle('table-29')).toBeFocused()

  await filter('Needs attention').click()
  await expect(row('prep')).toBeHidden()
  await expect(row('needs-review')).toBeVisible()
  await control('Expand all').click()
  await expect(row('needs-review')).toHaveAttribute('open', '')
  await filter('Finished').click()
  await expect(row('needs-review')).toBeHidden()
  await expect(row('a-finished')).not.toHaveAttribute('open')
  await filter('Active').click()
  await expect(row('graph')).toHaveAttribute('open', '')
  await expect(row('build')).not.toHaveAttribute('open')
  await control('Expand all').click()
  await expect(row('build')).toHaveAttribute('open', '')
  await expect(row('build').locator('details.activity-execution')).not.toHaveAttribute('open')
  await control('Collapse all').click()
  await expect(row('prep')).not.toHaveAttribute('open')
  await control('Expand one level').click()
  await expect(row('prep')).toHaveAttribute('open', '')
  await expect(row('graph')).not.toHaveAttribute('open')
  preparation.phase = preparation.displayState = 'Ready'
  await control('Refresh activity').click()
  await expect(row('prep')).toBeHidden()
  await expect(filter('Active')).toHaveAttribute('aria-pressed', 'true')
  await expect(filter('Active')).toHaveText('Active 0')
  await expect(filter('Finished')).toHaveText('Finished 2')
  await filter('All').click()
  await expect(row('prep')).toHaveAttribute('open', '')
  await expect(row('graph')).not.toHaveAttribute('open')
  await expect(row('needs-review')).toHaveAttribute('open', '')

  await page.setViewportSize({ width: 390, height: 844 })
  await toggle('graph').locator('.activity-row-icons').click()
  const trigger = row('graph').locator(':scope > summary .activity-name')
  await trigger.click()
  const drawer = page.getByRole('dialog', { name: 'graph', exact: true })
  await expect(drawer).toHaveAttribute('aria-modal', 'true')
  await expect(drawer.getByRole('heading', { name: 'graph' })).toBeFocused()
  expect(await drawer.boundingBox()).toMatchObject({ x: 0, y: 0, width: 390, height: 844 })
  replaced = true
  await expect(drawer.getByRole('alert')).toContainText('Selected resource was replaced', {
    timeout: 8000,
  })
  await expect(drawer.getByRole('button', { name: 'Delete…' })).toHaveCount(0)
  await drawer.getByRole('button', { name: 'Back to activity' }).click()
  await expect(trigger).toBeFocused()
  await expect(row('graph')).toHaveAttribute('open', '')
})

test('observed retry transition retains old attempt and separately identifies a terminal failure', async ({
  page,
}) => {
  await mockApi(page)
  const run = node('TrainingRun', 'run', 'Running')
  let phase = 'Running'
  let retryPhase = 'Running'
  let retryState = 'Retrying'
  let unrelatedFailure = false
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [run] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({ json: { nodes: [run] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution', (route) =>
    route.fulfill({
      json: {
        phase,
        nodes: [
          {
            id: 'retry',
            phase: retryPhase,
            stage: 'verify-inputs',
            progress: { nodeType: 'Retry' },
          },
          {
            id: 'attempt-1',
            phase: 'Failed',
            stage: 'verify-inputs(0)',
            message: 'Input service timed out.',
            progress: {
              nodeType: 'Pod',
              retryParentId: 'retry',
              attempt: 1,
              retryState,
              exitCode: '30',
              safeMessage: true,
            },
          },
          ...(unrelatedFailure
            ? [
                {
                  id: 'publish',
                  phase: 'Failed',
                  stage: 'publish-output',
                  message: 'RAW-SENSITIVE-BODY',
                  progress: { nodeType: 'Pod', exitCode: '42' },
                },
              ]
            : []),
        ],
      },
    }),
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const row = page.locator('[data-activity-id="run"]')
  const refresh = page.getByRole('button', { name: 'Refresh activity' })
  await expect(row.getByText('Transient error; retrying automatically')).toBeVisible()
  await expect(row.locator(':scope > summary .activity-failure')).toHaveCount(0)
  const execution = row.locator('.activity-execution')
  await expect(execution).not.toHaveAttribute('open')
  await row.locator(':scope > summary .activity-row-icons').click()
  await row.locator(':scope > summary .activity-row-icons').click()
  phase = 'Succeeded'
  retryPhase = 'Succeeded'
  retryState = 'Recovered'
  run.phase = run.displayState = 'Succeeded'
  await refresh.click()
  await expect(row.getByText('Recovered after 1 retry')).toBeVisible()
  await expect(row.locator(':scope > summary .activity-failure')).toHaveCount(0)
  await expect(row).toHaveAttribute('open', '')
  await row.locator(':scope > summary .activity-evidence-button').click()
  await execution.locator(':scope > summary').click()
  await expect(execution.getByText('Input service timed out.')).toBeVisible()
  await expect(execution.getByText('exit 30')).toBeVisible()
  await expect(execution.getByText('Earlier attempt')).toBeVisible()

  phase = 'Failed'
  run.phase = run.displayState = 'Failed'
  unrelatedFailure = true
  await refresh.click()
  await expect(row.getByText('Execution failed at publish-output (exit 42)')).toBeVisible()
  await expect(row.getByText('Recovered after 1 retry')).toBeVisible()
  await expect(row).not.toContainText('RAW-SENSITIVE-BODY')

  unrelatedFailure = false
  retryPhase = 'Failed'
  retryState = 'Unresolved'
  await refresh.click()
  await expect(row.getByText(/Execution failed at verify-inputs\(0\)/)).toBeVisible()
  await expect(row.getByText('Recovered after 1 retry')).toHaveCount(0)
})

test('the dark desktop inspector shows the selected run and its real execution actions', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await page.setViewportSize({ width: 1440, height: 1000 })
  await page.emulateMedia({ colorScheme: 'dark' })
  const run = node('TrainingRun', 'weekday-baseline', 'Running')
  const waiting = node('PredictionRun', 'weekday-prediction', 'WaitingForDependencies')
  mock.records.TrainingRun = [
    {
      ...resource(run.resourceRef.name, { queryRef: { name: 'weekday-demand' } }, 'Running'),
      uid: run.resourceRef.uid,
    },
  ]
  mock.records.PredictionRun = [
    {
      ...resource(
        waiting.resourceRef.name,
        { queryRef: { name: 'weekday-forecast' } },
        'WaitingForDependencies',
      ),
      uid: waiting.resourceRef.uid,
    },
  ]
  let failWaitingExecution!: () => void
  const waitingExecution = new Promise<void>((resolve) => {
    failWaitingExecution = resolve
  })
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [run, waiting] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({
      json: {
        nodes: [run, waiting].filter(({ id }) => id === route.request().postDataJSON().rootRef.uid),
      },
    }),
  )
  await page.route(
    '**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution',
    async (route) => {
      if (route.request().postDataJSON().ownerRef.uid !== run.id) {
        await waitingExecution
        return route.fulfill({
          status: 403,
          json: { code: 'permission_denied', message: 'Prediction execution denied' },
        })
      }
      return route.fulfill({
        json: {
          phase: 'Running',
          uiUrl: 'https://workflow.example.test/weekday',
          nodes: [
            {
              id: 'prepared',
              phase: 'Succeeded',
              stage: 'prepare-input',
              progress: { nodeType: 'Pod' },
            },
            {
              id: 'failed',
              phase: 'Failed',
              stage: 'old-input',
              progress: { nodeType: 'Pod', retryState: 'Recovered' },
            },
            {
              id: 'active',
              phase: 'Running',
              stage: 'fit-model',
              progress: { nodeType: 'Pod', attempt: 2 },
            },
          ],
        },
      })
    },
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const queue = page.getByRole('region', { name: 'Activity queue' })
  await expect(queue.locator('[data-filter="Active"]')).toHaveText('Active 2')
  const trigger = queue.locator(`[data-activity-id="${run.id}"] > summary .activity-name`)
  await trigger.click()
  const inspector = queue.getByRole('dialog', { name: run.resourceRef.name })
  await expect(inspector.getByRole('heading', { name: run.resourceRef.name })).toBeFocused()
  await expect(
    inspector.locator('.inspector-facts').getByText('weekday-demand', { exact: true }),
  ).toBeVisible()
  await expect(inspector.locator('.inspector-timeline')).toContainText('fit-model')
  await expect(inspector.locator('.inspector-timeline')).not.toContainText('old-input')
  await inspector.getByText('Earlier attempts (1)', { exact: true }).click()
  await expect(inspector.getByText('old-input', { exact: true })).toBeVisible()
  await expect(inspector.getByRole('link', { name: 'Open diagnostics' })).toHaveAttribute(
    'href',
    /weekday-baseline\?uid=weekday-baseline$/,
  )
  await expect(inspector.getByRole('link', { name: 'Open in Argo' })).toHaveAttribute(
    'href',
    'https://workflow.example.test/weekday',
  )
  await expect(inspector).toHaveCSS('background-color', 'rgb(23, 23, 25)')
  const tableBox = await queue.locator('.activity-table').boundingBox()
  const inspectorBox = await inspector.boundingBox()
  expect(inspectorBox!.x).toBeGreaterThan(tableBox!.x + tableBox!.width)
  await inspector.getByRole('button', { name: 'View run logs' }).click()
  await expect(inspector.getByRole('heading', { name: 'Live Pod logs' })).toBeVisible()
  await expect
    .poll(() =>
      mock.calls.some(
        ({ method, body }) =>
          method === 'ListTrainingRunLogTargets' && body.uid === run.resourceRef.uid,
      ),
    )
    .toBe(true)

  const waitingTrigger = queue.locator(
    `[data-activity-id="${waiting.id}"] > summary .activity-name`,
  )
  await waitingTrigger.click()
  const waitingInspector = queue.getByRole('dialog', { name: waiting.resourceRef.name })
  await expect(
    waitingInspector.locator('.inspector-facts').getByText('weekday-forecast', { exact: true }),
  ).toBeVisible()
  await expect(waitingInspector.getByText('Loading execution…', { exact: true })).toBeVisible()
  await expect(waitingInspector.getByRole('link', { name: 'Open in Argo' })).toHaveCount(0)
  await expect(waitingInspector.locator('.inspector-resource-details')).not.toHaveAttribute('open')
  failWaitingExecution()
  await expect(waitingInspector.getByText(/Prediction execution denied/)).toBeVisible()
  await expect(waitingInspector.getByText('fit-model', { exact: true })).toHaveCount(0)
  await expect(waitingInspector.getByRole('link', { name: 'Open in Argo' })).toHaveCount(0)
  await waitingInspector.getByRole('button', { name: 'Close inspection' }).click()
  await expect(waitingTrigger).toBeFocused()
})

test.describe('activity status glyphs', () => {
  test.use({ hasTouch: true })
  test('expose the state on hover, keyboard focus and tap without expanding the row', async ({
    page,
  }) => {
    await mockApi(page)
    const job = node('TrainingStudy', 'trial', 'NeedsReview')
    await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
      route.fulfill({ json: { roots: [job] } }),
    )
    await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
      route.fulfill({ json: { nodes: [job] } }),
    )
    await signIn(page)
    await page.getByRole('link', { name: 'Activity', exact: true }).click()
    const row = page.locator('[data-activity-id="trial"]')
    const glyph = row.getByRole('button', { name: 'Needs review', exact: true })
    const tip = page.getByRole('tooltip')
    await expect(glyph.locator('svg')).toBeVisible()
    await expect(tip).toHaveCount(0)
    await glyph.hover()
    await expect(tip).toHaveText('Needs review')
    await page.mouse.move(0, 0)
    await expect(tip).toHaveCount(0)
    await glyph.focus()
    await expect(tip).toHaveText('Needs review')
    await page.keyboard.press('Escape')
    await expect(tip).toHaveCount(0)
    await glyph.tap()
    await expect(tip).toHaveText('Needs review')
    await page.getByRole('heading', { name: 'Activity', exact: true }).tap()
    await expect(tip).toHaveCount(0)
    await expect(row).not.toHaveAttribute('open')
  })
})
