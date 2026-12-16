import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, choose, resource } from './mock-api'

test('Study deletion preserves children by default and explicit removal carries exact reviewed identities', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const study = resource('reviewed-study', { template: {} }, 'Running')
  mock.records.TrainingStudy = [study]
  const children = [{ kind: 'TrainingRun', name: 'trial-1', uid: 'trial-uid' }]
  let selected: any
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ReviewDeletion', (route) =>
    route.fulfill({
      json: {
        allowed: true,
        permissionsKnown: true,
        resource: study,
        retentionNotice: 'Models, shared snapshots and stored artifacts are preserved.',
        studyChildren: { children, activeCount: 1, allowed: true, permissionsKnown: true },
      },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.TrainingService/DeleteTrainingStudy', (route) => {
    selected = route.request().postDataJSON()
    return route.fulfill({
      json: {
        deletionRequested: true,
        resource: { ...study, deletionTimestamp: '2026-10-30T12:00:00Z' },
      },
    })
  })
  await signIn(page)
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
  await navigate(page, '/train')
  await page.getByRole('button', { name: 'reviewed-study', exact: true }).click()
  const detail = page
    .locator('section.resource-detail-panel')
    .filter({ has: page.getByRole('heading', { name: 'reviewed-study', exact: true }) })
  await detail.getByLabel('More study actions').click()
  await detail.getByRole('button', { name: 'Delete…', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Delete TrainingStudy', exact: true })
  const checkbox = dialog.getByRole('checkbox', { name: 'Also delete child training runs (1)' })
  await expect(checkbox).not.toBeChecked()
  await expect(dialog).toContainText('1 child runs are active or still cleaning up')
  await checkbox.check()
  await dialog.getByLabel('Type reviewed-study to confirm resource deletion').fill('reviewed-study')
  await dialog.getByRole('button', { name: 'Confirm deletion', exact: true }).click()
  await expect.poll(() => selected).toBeTruthy()
  expect(selected).toMatchObject({
    uid: study.uid,
    resourceVersion: '1',
    studyChildren: { children },
  })
  expect(selected.studyChildren.requestId.length).toBeGreaterThanOrEqual(8)
  await expect(detail.getByRole('button', { name: 'Deletion pending', exact: true })).toBeDisabled()
  await expect(detail.getByRole('button', { name: 'Cancel', exact: true })).toHaveCount(0)
  expect(mock.calls.some((c) => /^(Cancel|Update|DeleteTrainingRun)/.test(c.method))).toBe(false)
})

test('preparation retry waits for Clean and preserves command identity after an unconfirmed response', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const prep = resource(
    'failed-preparation',
    {
      graphRef: { name: 'commerce' },
      coverage: { completeThrough: '2026-11-08T00:00:00Z' },
      tables: { orders: { snapshotTemplate: {} } },
    },
    'Failed',
  )
  prep.status.graphSnapshot = {
    phase: 'Failed',
    lastBuildRef: { name: 'graph-build', uid: 'build-uid', ordinal: 2 },
    attempt: 2,
  }
  prep.status.graphSnapshot.diagnosticCode = 'QueryBudgetExceeded'
  prep.status.tables = {
    orders: { phase: 'Running' },
    products: { phase: 'Failed', diagnosticCode: 'ChildBuildFailed', reused: true },
  }
  prep.status.observedCommandSequence = 0
  const build = { ...resource('graph-build', {}, 'Failed'), uid: 'build-uid' }
  build.status.failure = {
    code: 'QueryBudgetExceeded',
    message: 'Query exceeds the workspace scan budget.',
    suggestedAction: 'Reduce the requested date range.',
  }
  build.status.cleanup = 'Cleaning'
  mock.records.SnapshotPreparation = [prep]
  mock.records.SnapshotBuild = [build]
  const retries: any[] = []
  await page.route('**/prokrust.api.v1alpha1.CatalogService/RetrySnapshotPreparation', (route) => {
    retries.push(route.request().postDataJSON())
    return retries.length === 1 ? route.abort('failed') : route.fulfill({ json: prep })
  })
  await signIn(page)
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
  await navigate(page, '/train?create=1')
  await choose(page, 'Query', 'existing-query')
  await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Prepare training data', exact: true })
  await dialog.getByText('Inspect an existing preparation', { exact: true }).click()
  await choose(page, 'Saved preparations', 'failed-preparation')
  await dialog.getByRole('button', { name: 'Inspect preparation', exact: true }).click()
  const graphStep = dialog
    .getByRole('region', { name: 'Preparation steps', exact: true })
    .getByRole('row')
    .filter({ has: page.getByRole('rowheader', { name: 'Graph snapshot', exact: true }) })
  await expect(graphStep).toContainText('Failed')
  await expect(graphStep).toContainText('Attempt 2')
  await expect(graphStep).toContainText('QueryBudgetExceeded')
  await expect(graphStep).toContainText('Reduce the requested date range.')
  await expect(dialog.getByRole('row', { name: /orders Running/ })).toBeVisible()
  await expect(dialog.getByRole('row', { name: /products Failed/ })).toContainText(
    'ChildBuildFailed',
  )
  await dialog.getByRole('button', { name: 'Retry failed steps', exact: true }).click()
  await expect(dialog.getByRole('alert').filter({ hasText: 'cleanup to be Clean' })).toBeVisible()
  expect(retries).toHaveLength(0)
  build.status.cleanup = 'Clean'
  await dialog.getByRole('button', { name: 'Retry failed steps', exact: true }).click()
  await expect(dialog.getByText('Unconfirmed command retained.', { exact: false })).toBeVisible()
  await dialog.getByRole('button', { name: 'Retry failed steps', exact: true }).click()
  await expect.poll(() => retries.length).toBe(2)
  expect(retries[0]).toEqual(retries[1])
  expect(retries[1]).toMatchObject({
    uid: prep.uid,
    resourceVersion: '1',
    sequence: '1',
    failedBuildRefs: [{ name: 'graph-build', uid: 'build-uid', ordinal: 2 }],
  })
})

test('recovery keeps the reported step reason when a build was replaced', async ({ page }) => {
  const mock = await mockApi(page)
  const prep = resource('ongoing-preparation', {}, 'PreparingTables')
  prep.status.tables = {
    events: {
      phase: 'Failed',
      diagnosticCode: 'PlanScanFailed',
      lastBuildRef: { name: 'build-one', uid: 'old-uid', ordinal: 1 },
    },
    orders: { phase: 'Running' },
  }
  const replacement = resource('build-one', {}, 'Failed')
  replacement.status.failure = { code: 'UnrelatedFailure', message: 'Replacement build details.' }
  mock.records.SnapshotPreparation = [prep]
  mock.records.SnapshotBuild = [replacement]
  await signIn(page)
  await navigate(page, '/activity?preparation=' + prep.name + '&uid=' + prep.uid)
  const region = page.getByRole('region', { name: 'Preparation steps' })
  await expect(region.getByRole('row', { name: /events Failed/ })).toContainText('PlanScanFailed')
  await expect
    .poll(() => mock.calls.filter((c) => c.method === 'GetSnapshotBuild').length)
    .toBeGreaterThan(0)
  await expect(region).not.toContainText('UnrelatedFailure')
  await expect(region.getByRole('row', { name: /orders Running/ })).toBeVisible()
})

test('standalone graph retry requires exact current Clean cleanup before submission', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const snapshot = mock.records.GraphSnapshot![0]!
  snapshot.status = {
    phase: 'Failed',
    observedGeneration: 1,
    lastAttemptOrdinal: 1,
    lastBuildRef: { name: 'failed-graph-build', uid: 'failed-build', ordinal: 1 },
    conditions: [
      {
        type: 'Ready',
        status: 'False',
        observedGeneration: 1,
        reason: 'WorkflowFailed',
        message: 'Graph worker failed',
      },
    ],
  }
  const build = {
    ...resource(
      'failed-graph-build',
      {
        request: {
          snapshotRef: { kind: 'GraphSnapshot', name: snapshot.name, uid: snapshot.uid },
          ordinal: 1,
        },
      },
      'Failed',
    ),
    uid: 'failed-build',
  }
  build.status.cleanup = 'Cleaning'
  mock.records.SnapshotBuild = [build]
  await signIn(page)
  await navigate(page, `/data/graph-snapshots/${snapshot.name}?uid=${snapshot.uid}`)
  await page.getByRole('button', { name: 'Review another build…', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Retry snapshot build', exact: true })
  const submit = dialog.getByRole('button', { name: 'Start build', exact: true })
  await expect(submit).toBeDisabled()
  await expect(dialog).toContainText('verified Clean cleanup')
  build.status.cleanup = 'Clean'
  build.status.observedGeneration = 0
  await dialog.getByRole('button', { name: 'Refresh cleanup evidence', exact: true }).click()
  await expect(submit).toBeDisabled()
  expect(mock.calls.some((c) => c.method === 'RetrySnapshot')).toBe(false)
  build.status.observedGeneration = 1
  await dialog.getByRole('button', { name: 'Refresh cleanup evidence', exact: true }).click()
  await expect(submit).toBeEnabled()
  await submit.click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'RetrySnapshot').length).toBe(1)
  expect(mock.calls.find((c) => c.method === 'RetrySnapshot')!.body).toMatchObject({
    uid: snapshot.uid,
    kind: 'GraphSnapshot',
    resources: { requests: { cpu: '1', memory: '6Gi' }, limits: { memory: '8Gi' } },
  })
})
