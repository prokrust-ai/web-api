import { test, expect } from '@playwright/test'
import { readFile } from 'node:fs/promises'
import { mockApi, signIn, choose, fileData, resource, navigate, fillS3Connection } from './mock-api'

test('selecting a model cancels a slower linked model request', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Model!.push(resource('other-model'))
  let arrive!: () => void, release!: () => void, finish!: () => void
  const arrived = new Promise<void>((resolve) => {
      arrive = resolve
    }),
    released = new Promise<void>((resolve) => {
      release = resolve
    }),
    finished = new Promise<void>((resolve) => {
      finish = resolve
    })
  await page.route('**/prokrust.api.v1alpha1.TrainingService/GetModel', async (route) => {
    if (route.request().postDataJSON().name !== 'revenue-model') return route.fallback()
    arrive()
    await released
    await route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(mock.records.Model![0]),
    })
    finish()
  })
  await signIn(page)
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
  await navigate(page, '/model?name=revenue-model&uid=revenue-model-uid')
  await arrived
  await page.getByRole('link', { name: 'Back to models', exact: true }).click()
  await page.getByRole('button', { name: 'other-model', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'other-model', exact: true })).toBeVisible()
  release()
  await finished
  await expect(page.getByRole('heading', { name: 'other-model', exact: true })).toBeVisible()
  await expect(page.getByRole('heading', { name: 'revenue-model', exact: true })).toHaveCount(0)
})

test('guided data → query → study → model → prediction with exact preview and verified download', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const pageErrors: string[] = []
  page.on('pageerror', (e) => pageErrors.push(e.message))
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Create snapshot', exact: true }).click()
  await page.getByLabel('Name', { exact: true }).fill('orders-new')
  await choose(page, 'Table to snapshot', 'orders')
  await page.getByLabel('Complete through (UTC)', { exact: true }).fill('2026-10-01T00:00')
  await page.getByRole('button', { name: 'Review creation' }).click()
  await page
    .getByRole('dialog', { name: 'Review creation' })
    .getByRole('button', { name: 'Create TableSnapshot', exact: true })
    .click()
  await expect(page).toHaveURL(/\/data\/table-snapshots\/orders-new\?uid=orders-new-uid$/)
  await expect(page.getByRole('heading', { name: 'orders-new', exact: true })).toBeVisible()
  expect(
    mock.calls.find((c) => c.method === 'CreateTableSnapshot')!.body.spec.data.expectedTableDigest,
  ).toMatch(/^sha256:/)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'New query', exact: true }).click()
  await page.getByLabel('Query name', { exact: true }).fill('revenue-query')
  await choose(page, 'Graph definition', 'commerce')
  await page
    .getByLabel('Prediction Query Language', { exact: true })
    .fill('PREDICT orders.amount FOR EACH orders.order_id')
  await page.getByRole('button', { name: 'Review query' }).click()
  await page.getByRole('button', { name: 'Create PredictionQuery', exact: true }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect(page).toHaveURL(/\/queries\/revenue-query\/definition\?queryUid=revenue-query-uid/)
  await page.screenshot({ path: 'test-results/query-desktop.png', fullPage: true })
  await page.getByRole('button', { name: 'New training', exact: true }).click()
  await expect(page).toHaveURL(
    /\/queries\/revenue-query\/runs\?queryUid=revenue-query-uid&create=1/,
  )
  await expect(page.getByRole('heading', { name: 'New training', exact: true })).toBeVisible()
  await page.getByLabel('Study name', { exact: true }).fill('revenue-study')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await expect(
    page.getByRole('textbox', { name: 'Resource requirements (JSON)', exact: true }),
  ).toHaveCount(0)
  await page.getByText('Model settings and compute budget', { exact: true }).click()
  await page
    .getByRole('textbox', { name: 'Training resource budget CPU request', exact: true })
    .fill('750m')
  await page
    .getByRole('textbox', { name: 'Training resource budget Memory request', exact: true })
    .fill('3Gi')
  await page
    .getByRole('checkbox', { name: 'Training resource budget Set CPU limit', exact: true })
    .uncheck()
  await page
    .getByRole('textbox', {
      name: 'Training resource budget Additional resource name',
      exact: true,
    })
    .fill('example.com/accelerator')
  await page.getByRole('button', { name: 'Add resource', exact: true }).click()
  await page
    .getByRole('textbox', {
      name: 'Training resource budget example.com/accelerator request',
      exact: true,
    })
    .fill('1')
  await page.getByRole('button', { name: 'Review training' }).click()
  await expect(
    page.getByRole('alert').filter({ hasText: 'LicensedCpuLimitRequired' }),
  ).toBeVisible()
  expect(mock.calls.some((c) => c.method === 'CreateTrainingStudy')).toBe(false)
  await page
    .getByRole('checkbox', { name: 'Training resource budget Set CPU limit', exact: true })
    .check()
  await page
    .getByRole('textbox', { name: 'Training resource budget CPU limit', exact: true })
    .fill('1')
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingStudy', exact: true }).click()
  await expect.poll(() => mock.calls.some((c) => c.method === 'CreateTrainingStudy')).toBe(true)
  const study = mock.calls.find((c) => c.method === 'CreateTrainingStudy')!.body.spec
  expect(study.template.graphSnapshotSource).toEqual({
    kind: 'GraphSnapshot',
    name: 'commerce-snapshot',
    expected: {
      producerUid: 'commerce-snapshot-uid',
      output: {
        uid: 'commerce-snapshot-uid',
        artifactDigest: 'sha256:' + 'a'.repeat(64),
        dataIdentity: 'sha256:' + 'a'.repeat(64),
      },
    },
  })
  expect(study.seeds).toEqual(['42', '43'])
  expect(study.maxTrials).toBe(4)
  expect(study.template.resources).toEqual({
    requests: { cpu: '750m', memory: '3Gi', 'example.com/accelerator': '1' },
    limits: { cpu: '1', memory: '4Gi' },
  })
  expect(study.template.model.fanout).toEqual([16, 4])
  await page.getByRole('link', { name: 'Selected model', exact: true }).click()
  await expect(page).toHaveURL(
    /\/queries\/revenue-query\/models\/revenue-study-model\?queryUid=revenue-query-uid/,
  )
  await expect(
    page.getByText('Validation-only selection. Test data was not evaluated.'),
  ).toBeVisible()
  await page.getByRole('button', { name: 'New prediction', exact: true }).click()
  await expect(page).toHaveURL(/\/queries\/revenue-query\/predictions\?queryUid=revenue-query-uid/)
  const predictionParams = new URL(page.url()).searchParams
  expect(predictionParams.get('create')).toBe('1')
  expect(predictionParams.get('model')).toBe('revenue-study-model')
  expect(predictionParams.get('modelUid')).toBe('revenue-study-model-uid')
  await page.getByLabel('Name', { exact: true }).fill('revenue-batch')
  await expect(
    page.getByRole('combobox', { name: 'Model input resource', exact: true }),
  ).toContainText('revenue-study-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByText('Compute budget', { exact: true }).click()
  await page
    .getByRole('textbox', { name: 'Prediction resource budget CPU request', exact: true })
    .fill('500m')
  await page
    .getByRole('checkbox', { name: 'Prediction resource budget Set CPU limit', exact: true })
    .uncheck()
  await page
    .getByRole('checkbox', { name: 'Prediction resource budget Set Memory limit', exact: true })
    .uncheck()
  await page
    .getByRole('checkbox', { name: 'Prediction resource budget Set Memory request', exact: true })
    .uncheck()
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await expect(
    page.getByRole('alert').filter({ hasText: 'LicensedCpuLimitRequired' }),
  ).toBeVisible()
  expect(mock.calls.some((c) => c.method === 'CreatePredictionRun')).toBe(false)
  await page
    .getByRole('checkbox', { name: 'Prediction resource budget Set CPU limit', exact: true })
    .check()
  await page
    .getByRole('textbox', { name: 'Prediction resource budget CPU limit', exact: true })
    .fill('1')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect.poll(() => mock.calls.some((c) => c.method === 'CreatePredictionRun')).toBe(true)
  expect(mock.calls.find((c) => c.method === 'CreatePredictionRun')!.body.spec.resources).toEqual({
    requests: { cpu: '500m' },
    limits: { cpu: '1' },
  })
  await page.getByRole('button', { name: 'Preview rows', exact: true }).click()
  await expect(page.getByRole('cell', { name: '9223372036854775807', exact: true })).toBeVisible()
  await expect(page.getByRole('cell', { name: '1767225600000000001', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Next rows' }).click()
  await expect
    .poll(
      () => mock.calls.filter((c) => c.method === 'PreviewPredictionRun').at(-1)?.body.rowOffset,
    )
    .toBe('50')
  const downloading = page.waitForEvent('download')
  await page.getByRole('button', { name: 'Download file' }).click()
  const downloaded = await downloading
  expect(await readFile((await downloaded.path())!)).toEqual(fileData)
  await page.screenshot({ path: 'test-results/prediction-desktop.png', fullPage: true })
  expect(
    mock.calls.every(
      (c) =>
        c.authorization === 'Bearer test-token' &&
        (c.body.scope?.namespace ?? c.body.namespace) === 'team-a',
    ),
  ).toBe(true)
  expect(pageErrors).toEqual([])
})

test('permission errors, diagnostics, pagination, cancellation and token isolation', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.control.extraTablePage = true
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'Load more', exact: true }).click()
  await expect(page.getByRole('button', { name: 'second-page-table', exact: true })).toBeVisible()
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'existing-query', exact: true }).click()
  await page.getByRole('link', { name: 'Definition', exact: true }).click()
  await page.getByLabel('Prediction Query Language', { exact: true }).fill('SELECT broken')
  mock.control.failQuery = true
  await page.getByRole('button', { name: 'Review query' }).click()
  await page.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect(page.getByText(/PQL_SYNTAX: Expected PREDICT/)).toBeVisible()
  await expect(page.getByRole('button', { name: 'New training', exact: true })).toBeDisabled()
  const update = mock.calls.find((c) => c.method === 'UpdatePredictionQuery')!.body
  expect(update.uid).toBe('existing-query-uid')
  expect(update.resourceVersion).toBe('1')
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Training', exact: true })
    .click()
  await page
    .getByRole('region', { name: 'Training history' })
    .getByRole('link', { name: /^existing-run/ })
    .click()
  await page.getByRole('link', { name: 'Live logs', exact: true }).click()
  await expect(page.getByRole('log')).toContainText('Epoch 1 · validation loss 0.25')
  expect(
    mock.calls.filter((c) => c.method === 'GetTrainingRun' && c.body.name === 'existing-run'),
  ).not.toHaveLength(0)
  await page.getByRole('button', { name: 'Cancel run', exact: true }).click()
  await page.getByRole('button', { name: 'Confirm cancellation' }).click()
  expect(mock.calls.find((c) => c.method === 'CancelTrainingRun')!.body.uid).toBe(
    'existing-run-uid',
  )
  mock.control.denyArtifacts = true
  await page.getByRole('link', { name: 'Models', exact: true }).click()
  await page.getByRole('button', { name: 'study-trial', exact: true }).click()
  await expect(page.getByText(/Secret get denied/)).toBeVisible()
  const storage = await page.evaluate(() => ({
    local: { ...localStorage },
    session: { ...sessionStorage },
  }))
  expect(storage.local).toEqual({})
  expect(
    Object.keys(storage.session).every((key) => key.startsWith('prokrust.workspaceDraft.v2.')),
  ).toBe(true)
  expect(JSON.stringify(storage)).not.toContain('test-token')
  await page.getByRole('button', { name: 'Disconnect', exact: true }).click()
  await expect(page.getByLabel('Kubernetes bearer token', { exact: true })).toHaveValue('')
  await expect(page.getByRole('button', { name: 'study-trial', exact: true })).toHaveCount(0)
  await page.getByLabel('Namespace', { exact: true }).fill('team-b')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('new-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByText(/Token missing or expired/)).toBeVisible()
  expect(mock.calls.at(-1)!.authorization).toBe('Bearer new-token')
  expect(mock.calls.at(-1)!.body.namespace).toBe('team-b')
})

test('narrow screens remain navigable and stale readiness is blocked', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Graph![0]!.generation = '2'
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/ui/')
  await page.screenshot({ path: 'test-results/connect-mobile.png', fullPage: true })
  await signIn(page)
  const menu = page.getByRole('button', { name: 'Menu', exact: true })
  await expect(page.getByRole('group', { name: 'Data resources' })).toBeHidden()
  await menu.click()
  const collections = page.getByRole('navigation', { name: 'Data navigation' })
  await expect(collections.getByRole('link', { name: 'Tables' })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await collections.getByRole('link', { name: 'Connections' }).click()
  await expect(page.getByRole('heading', { name: 'Connections', level: 1 })).toBeVisible()
  await expect(collections).toBeHidden()
  await menu.click()
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'New query', exact: true }).click()
  await page.getByRole('combobox', { name: 'Graph definition' }).click()
  await expect(page.getByRole('option', { name: /commerce · Reconciling/ })).toHaveAttribute(
    'aria-disabled',
    'true',
  )
  await page.keyboard.press('Escape')
  await expect(page.getByRole('listbox')).toHaveCount(0)
  await page.screenshot({ path: 'test-results/query-mobile.png', fullPage: true })
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  await menu.click()
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'existing-query', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'existing-run', exact: true })).toBeVisible()
  await expect(page.getByRole('navigation', { name: 'Query navigation' })).toBeHidden()
  await menu.click()
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Predictions', exact: true })
    .click()
  await expect(page.getByRole('heading', { name: 'Predictions', exact: true })).toBeVisible()
})

test('data definitions, graph snapshots, temporal runs and endpoints produce reviewable specs', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Connections', exact: true }).click()
  await page.getByRole('button', { name: 'Create connection', exact: true }).click()
  await page.getByLabel('Connection name', { exact: true }).fill('new-source')
  const connectionSpec = {
    bucket: 'warehouse',
    region: 'us-east-1',
    prefix: 'exports/',
    bucketOwner: '123456789012',
    expectedPrincipalArn: 'arn:aws:iam::123456789012:role/source-reader',
    credentialsSecretRef: { name: 'existing-secret' },
  }
  await fillS3Connection(page.getByRole('region', { name: 'Source connections' }), connectionSpec)
  await page.getByRole('button', { name: 'Save connection', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'new-source', exact: true })).toBeVisible()
  const createdConnection = mock.calls.find((call) => call.method === 'CreateSourceConnection')!
  expect(createdConnection.body.type).toEqual({
    apiVersion: 'aws.sources.prokrust.ai/v1beta1',
    kind: 'S3Connection',
  })
  expect(
    JSON.parse(Buffer.from(createdConnection.body.specJson, 'base64').toString('utf8')),
  ).toEqual(connectionSpec)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'Create Table', exact: true }).click()
  await page.getByLabel('Table name', { exact: true }).fill('new-table')
  await page.getByRole('combobox', { name: 'Table connection type', exact: true }).click()
  await page.getByRole('option', { name: 'S3Connection · Amazon S3', exact: true }).click()
  await page.getByRole('combobox', { name: 'Table source connection', exact: true }).click()
  await page.getByRole('option', { name: 'new-source', exact: true }).click()
  const source = page.getByRole('region', { name: 'Table source', exact: true })
  await source.getByRole('combobox', { name: 'Kind', exact: true }).click()
  await page.getByRole('option', { name: 'prefix', exact: true }).click()
  await source.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders/')
  await page.getByRole('button', { name: 'Add column', exact: true }).click()
  await page.getByLabel('Column 1 name', { exact: true }).fill('id')
  await page.getByRole('combobox', { name: 'Column 1 semantic role', exact: true }).click()
  await page.getByRole('option', { name: 'Id', exact: true }).click()
  await page.getByRole('combobox', { name: 'Definition primary key', exact: true }).click()
  await page.getByRole('option', { name: 'id', exact: true }).click()
  await page.getByRole('button', { name: 'Review Table', exact: true }).click()
  await page
    .getByRole('dialog', { name: 'Create Table' })
    .getByRole('button', { name: 'Create Table', exact: true })
    .click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  const createdTable = mock.calls.find((c) => c.method === 'CreateTable')!.body.spec
  expect(createdTable.primaryKey).toBe('id')
  expect(createdTable.source.connectionRef).toMatchObject({
    ...createdConnection.body.type,
    name: 'new-source',
  })
  expect(createdTable.source.selector).toEqual({
    schemaVersion: 'v1',
    config: { kind: 'prefix', path: 'exports/orders/' },
  })
  await page.getByRole('link', { name: 'Graphs', exact: true }).click()
  await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
  await page.getByLabel('Graph name', { exact: true }).fill('new-graph')
  await page.getByRole('combobox', { name: 'Tables in this graph', exact: true }).focus()
  await page.keyboard.press('Space')
  await page.getByRole('option', { name: 'orders', exact: true }).click()
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
  await page.getByRole('button', { name: 'Review graph', exact: true }).click()
  await page.getByRole('button', { name: 'Create graph', exact: true }).click()
  await expect(page).toHaveURL(/\/data\/graphs\/new-graph\?uid=new-graph-uid$/)
  await expect.poll(() => mock.calls.some((c) => c.method === 'CreateGraph')).toBe(true)
  await page.getByRole('button', { name: '← Back to graphs', exact: true }).click()
  await navigate(page, '/data?kind=GraphSnapshot&name=commerce-snapshot')
  await expect(page.getByRole('heading', { name: 'commerce-snapshot', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Create GraphSnapshot', exact: true }).click()
  await page.getByLabel('Name', { exact: true }).fill('new-graph-snapshot')
  await choose(page, 'Graph to snapshot', 'new-graph')
  await choose(page, 'orders snapshot', 'orders-snapshot')
  await page.getByRole('button', { name: 'Review creation' }).click()
  await page
    .getByRole('dialog', { name: 'Review creation' })
    .getByRole('button', { name: 'Create GraphSnapshot', exact: true })
    .click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  expect(
    mock.calls.find((c) => c.method === 'CreateGraphSnapshot')!.body.spec.data.tableSnapshots.orders
      .name,
  ).toBe('orders-snapshot')
  mock.records.PredictionQuery![0]!.status.mode = 'Temporal'
  await navigate(page, '/train?create=1')
  await page.getByRole('button', { name: 'Single run', exact: true }).click()
  await page.getByLabel('Run name', { exact: true }).fill('temporal-run')
  await choose(page, 'Query', 'existing-query')
  await choose(page, 'Training graph input resource', 'commerce-snapshot')
  await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2025-01-01T00:00')
  await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-01-01T00:00')
  await page.getByRole('button', { name: 'Review training' }).click()
  await page.getByRole('button', { name: 'Create TrainingRun', exact: true }).click()
  await expect.poll(() => mock.calls.some((c) => c.method === 'CreateTrainingRun')).toBe(true)
  await expect(page.getByRole('dialog')).toHaveCount(0)
  const run = mock.calls.find((c) => c.method === 'CreateTrainingRun')!.body.spec
  expect(run.split.type).toBe('TemporalRatio')
  expect(run.anchors.step).toBe('30d')
  expect(run.seed).toBe('42')
  expect(run.evaluationMode).toBe('Full')
  await navigate(page, '/predict?create=1')
  await page.getByRole('button', { name: 'Online endpoint', exact: true }).click()
  await page.getByLabel('Name', { exact: true }).fill('live-model')
  await choose(page, 'Model input resource', 'revenue-model')
  await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
  await page.getByRole('button', { name: 'Review endpoint' }).click()
  await page.getByRole('button', { name: 'Create InferenceEndpoint', exact: true }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  expect(
    mock.calls.find((c) => c.method === 'CreateInferenceEndpoint')!.body.spec.deploymentMode,
  ).toBe('Standard')
})

test('replacement identities are not adopted by open resource details', async ({ page }) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  mock.control.replaceGet = true
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await expect(
    page.getByText(
      'This resource was replaced. Select its current identity from the resource list.',
    ),
  ).toBeVisible()
  await expect(page.getByText('replacement-uid', { exact: true })).toHaveCount(0)
})

test('capacity queue explains why work waits without requesting cluster activation or secrets', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const queued = resource('capacity-wait', { resources: { limits: { cpu: '4' } } }, 'Pending')
  queued.status.conditions = [
    {
      type: 'Ready',
      status: 'False',
      observedGeneration: 1,
      reason: 'LicensePending',
      message: 'LicenseCapacityUnavailable: waiting for installation CPU/GPU allowance',
    },
  ]
  mock.records.PredictionRun!.push(queued)
  const forbidden: string[] = []
  page.on('request', (request) => {
    if (/LicenseActivation|LicenseRuntimeService|secrets|configmaps/i.test(request.url()))
      forbidden.push(request.url())
  })
  await signIn(page)
  await navigate(page, '/predict?create=1')
  await expect(
    page.getByText('Waiting for licensed capacity', { exact: true }).first(),
  ).toBeVisible()
  await page.getByRole('button', { name: 'capacity-wait', exact: true }).click()
  await expect(
    page.getByText('Existing admitted jobs and inference continue', { exact: false }),
  ).toBeVisible()
  expect(forbidden).toEqual([])
})
