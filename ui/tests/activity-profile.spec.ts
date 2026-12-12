import { test, expect } from '@playwright/test'
import { frames, mockApi, navigate, signIn, resource } from './mock-api'
const digest = 'sha256:' + 'a'.repeat(64)
test('shared activity keeps stable expansion, planned steps and unavailable execution explicit', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const rootRef = {
    namespace: 'team-a',
    kind: 'SnapshotPreparation',
    name: 'prepare-orders',
    uid: 'prep-uid',
  }
  const buildRef = {
    namespace: 'team-a',
    kind: 'SnapshotBuild',
    name: 'build-orders',
    uid: 'build-uid',
  }
  const root = {
    id: 'prep-uid',
    resourceRef: rootRef,
    phase: 'Failed',
    displayState: 'Failed',
    message: 'A table failed',
  }
  const build = {
    id: 'build-uid',
    resourceRef: buildRef,
    phase: 'Failed',
    displayState: 'Failed',
    reasonCode: 'SourceChanged',
    message: 'Pinned object changed',
  }
  const planned = {
    id: 'planned-graph',
    phase: 'Planned',
    displayState: 'Waiting for dependencies',
    message: 'Graph not created',
  }
  mock.records.SnapshotPreparation = [
    { ...resource(rootRef.name, { plan: { tables: {} } }, 'Failed'), uid: rootRef.uid },
  ]
  mock.records.SnapshotBuild = [
    { ...resource(buildRef.name, { request: {} }, 'Failed'), uid: buildRef.uid },
  ]
  let reads = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [root] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) => {
    reads++
    return route.fulfill({
      json: {
        nodes: reads % 2 ? [root, build, planned] : [planned, build, root],
        edges: [
          { from: root.id, to: build.id, kind: 1 },
          { from: root.id, to: planned.id, kind: 2 },
        ],
      },
    })
  })
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution', (route) =>
    route.fulfill({ json: { unavailableReason: 'WorkflowUnavailable' } }),
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const queue = page.getByRole('region', { name: 'Activity queue', exact: true })
  const rootRow = queue.locator('[data-activity-id="prep-uid"]')
  const buildRow = queue.locator('[data-activity-id="build-uid"]')
  await expect(rootRow).not.toHaveAttribute('open')
  await rootRow.locator(':scope > summary .activity-row-icons').click()
  await expect(buildRow).not.toHaveAttribute('open')
  await buildRow.locator(':scope > summary .activity-row-icons').click()
  await expect(queue.getByText('Graph not created', { exact: true })).toBeVisible()
  const workflow = buildRow.locator('details.activity-execution')
  await expect(workflow).not.toHaveAttribute('open')
  await buildRow.locator(':scope > summary .activity-evidence-button').click()
  await workflow.locator('summary').click()
  await expect(workflow).toContainText(
    'WorkflowUnavailable. Execution history and published readiness are separate.',
  )
  const trigger = buildRow.locator(':scope > summary .activity-name')
  await trigger.press('Enter')
  const drawer = page.getByRole('dialog', { name: 'build-orders', exact: true })
  const drawerTitle = drawer.getByRole('heading', { name: 'build-orders', exact: true })
  await expect(drawerTitle).toBeFocused()
  await expect(buildRow).toHaveClass(/selected/)
  const rootElement = await rootRow.elementHandle()
  const workflowElement = await workflow.elementHandle()
  await page.getByRole('button', { name: 'Refresh activity' }).click()
  await expect.poll(() => reads).toBeGreaterThan(1)
  expect(await rootElement!.evaluate((el) => el.isConnected)).toBe(true)
  expect(await workflowElement!.evaluate((el) => el.isConnected)).toBe(true)
  await expect(workflow).toHaveAttribute('open', '')
  await expect(drawer).toBeVisible()
  await drawerTitle.press('Escape')
  await expect(drawer).toHaveCount(0)
  await expect(trigger).toBeFocused()
  await page.screenshot({ path: 'test-results/activity-expanded-desktop.png', fullPage: true })
  await rootRow.locator(':scope > summary .activity-name').click()
  const recovery = page.getByRole('dialog', { name: 'Review or recover preparation', exact: true })
  await expect(
    recovery.getByRole('heading', { name: 'prepare-orders · Failed', exact: true }),
  ).toBeVisible()
  await expect(recovery.getByRole('region', { name: 'Activity queue', exact: true })).toHaveCount(0)
  expect(
    mock.calls.some(
      (call) => call.method === 'GetSnapshotPreparation' && call.body.name === rootRef.name,
    ),
  ).toBe(true)
  await recovery.getByRole('button', { name: 'Close', exact: true }).click()
  expect(mock.calls.filter((c) => /^(Create|Retry|Prepare|Cancel)/.test(c.method))).toHaveLength(0)
})
test('graph snapshot dates use exact publication pins and preserve nanoseconds and counts', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.GraphSnapshot![0]!.spec.data.tableSnapshots = {
    orders: {
      name: 'orders-snapshot',
      uid: 'orders-snapshot-uid',
      artifactDigest: digest,
      dataIdentity: digest,
    },
  }
  let mismatched = false
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetTableSnapshotProfile', (route) =>
    route.fulfill({
      json: {
        snapshotRef: {
          namespace: 'team-a',
          kind: 'TableSnapshot',
          name: 'orders-snapshot',
          uid: 'orders-snapshot-uid',
        },
        publishedArtifactDigest: mismatched ? 'sha256:' + 'b'.repeat(64) : digest,
        manifestDigest: digest,
        eventTimeColumn: 'at',
        minimumEventTime: '2026-10-28T00:00:00.000000001Z',
        maximumEventTime: '2026-10-28T23:59:59.999999999Z',
        rowCount: '9007199254740993',
        nullCount: '0',
        scope: 'FullSnapshot',
        declaredCoverage: { completeThrough: '2026-10-29T00:00:00.000000000Z' },
      },
    }),
  )
  await signIn(page)
  await navigate(page, '/data/graph-snapshots/commerce-snapshot?uid=commerce-snapshot-uid')
  await page.getByText('Observed dates for orders', { exact: true }).click()
  const profile = page.getByRole('region', { name: 'orders-snapshot snapshot dates' })
  await expect(profile).toContainText('2026-10-28T23:59:59.999999999Z')
  await expect(profile).toContainText('9007199254740993')
  await expect(profile).toContainText('2026-10-29T00:00:00.000000000Z')
  await page.getByRole('button', { name: 'Close details' }).click()
  mismatched = true
  await navigate(page, '/data/graph-snapshots/commerce-snapshot?uid=commerce-snapshot-uid')
  await page.getByText('Observed dates for orders', { exact: true }).click()
  await expect(profile).toContainText(
    'Profile does not match the exact pinned snapshot publication.',
  )
  await expect(profile).not.toContainText('9007199254740993')
})

test('all requests retain scroll and selection while failed exit stage and selected detail refresh', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const rootRef = {
    namespace: 'team-a',
    kind: 'SnapshotPreparation',
    name: 'prepare-commerce-generated',
    uid: 'prep',
  }
  const buildRef = {
    namespace: 'team-a',
    kind: 'SnapshotBuild',
    name: 'build-products-generated',
    uid: 'build',
  }
  const root = {
    id: 'prep',
    resourceRef: rootRef,
    displayName: 'commerce',
    displayState: 'NeedsReview',
    phase: 'NeedsReview',
    stage: 'Review required',
    message: '6 / 7 table snapshots ready · 1 failed',
    createdAt: '2026-10-30T12:00:00Z',
  }
  const build = {
    id: 'build',
    resourceRef: buildRef,
    displayName: 'thelook-ecommerce-products',
    displayState: 'Failed',
    phase: 'Failed',
    message: 'WorkflowFailed',
    progress: { reportedRetryable: false },
  }
  const child = { ...resource(buildRef.name, {}, 'Failed'), uid: 'build' }
  child.status.conditions = [
    {
      type: 'Ready',
      status: 'False',
      observedGeneration: 1,
      reason: 'WorkflowFailed',
      message: 'Original finalization failure',
    },
  ]
  child.status.failure = {
    code: 'ConnectorQueryBudgetExceeded',
    stage: 'PlanScan',
    message: 'Query exceeded its scan budget.',
    suggestedAction: 'Reduce the requested date range.',
  }
  mock.records.SnapshotBuild = [child]
  const shared = Array.from({ length: 8 }, (_, i) => ({
    id: `table-${i}`,
    displayName: `table-${i}`,
    resourceRef: {
      namespace: 'team-a',
      kind: 'TableSnapshot',
      name: `snapshot-generated-${i}`,
      uid: `table-${i}`,
    },
    displayState: 'Ready',
    phase: 'Ready',
    published: true,
  }))
  let reads = 0,
    executionReads = 0
  let failedMessage = 'onExit: process exited 30'
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({
      json: {
        roots: [
          root,
          {
            id: 'other',
            resourceRef: {
              namespace: 'team-a',
              kind: 'TrainingStudy',
              name: 'revenue-study',
              uid: 'other',
            },
            displayName: 'revenue-study',
            displayState: 'Running',
            phase: 'Running',
          },
        ],
      },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) => {
    reads++
    if (route.request().postDataJSON().rootRef.uid === 'other')
      return route.fulfill({
        json: {
          nodes: [
            {
              id: 'other',
              resourceRef: {
                namespace: 'team-a',
                kind: 'TrainingStudy',
                name: 'revenue-study',
                uid: 'other',
              },
              displayName: 'revenue-study',
              displayState: 'Running',
              phase: 'Running',
            },
          ],
        },
      })
    return route.fulfill({
      json: {
        nodes: [root, build, ...shared],
        edges: [
          { from: 'prep', to: 'build', kind: 1, label: 'products' },
          ...shared.map((node) => ({
            from: 'prep',
            to: node.id,
            kind: 3,
            label: node.displayName,
          })),
        ],
      },
    })
  })
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution', (route) => {
    executionReads++
    return route.fulfill({
      json: {
        phase: 'Failed',
        workflowRef: {
          namespace: 'team-a',
          kind: 'Workflow',
          name: 'workflow-products',
          uid: 'wf',
        },
        uiUrl: 'https://argo.example/workflows/team-a/workflow-products',
        nodes: [
          {
            id: 'wf-root',
            phase: 'Failed',
            stage: 'workflow-products',
            progress: { nodeType: 'DAG' },
          },
          {
            id: 'wf-exit',
            phase: 'Failed',
            stage: 'finalize',
            message: failedMessage,
            progress: { nodeType: 'Pod', attempt: 2, exitCode: '30', safeMessage: true },
          },
          {
            id: 'wf-retry',
            phase: 'Failed',
            stage: 'finalize retry',
            progress: { nodeType: 'Retry', attemptChildren: 2 },
          },
        ],
      },
    })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const queue = page.getByRole('region', { name: 'Activity queue', exact: true })
  const products = queue.locator('[data-activity-id="build"]')
  const sharedRow = queue.locator('[data-activity-id="table-0"]')
  await expect(queue.locator('[data-activity-id="other"]')).toBeVisible()
  const requests = queue.locator('.activity-request')
  await expect(requests.first().locator(':scope > details')).toHaveAttribute(
    'data-activity-id',
    'other',
  )
  const prep = queue.locator('[data-activity-id="prep"]')
  await expect(prep).not.toHaveAttribute('open')
  await prep.locator(':scope > summary .activity-row-icons').click()
  await expect(products).toContainText(
    'Execution failed at finalize (exit 30) · onExit: process exited 30',
  )
  await expect(products.locator('.activity-execution')).not.toHaveAttribute('open')
  await expect(queue.locator('[data-activity-id="table-1"]')).toBeVisible()
  await expect(sharedRow).not.toHaveAttribute('open')
  await products.locator(':scope > summary .activity-row-icons').click()
  await products.locator(':scope > summary .activity-evidence-button').click()
  await products.locator('.activity-execution > summary').click()
  await products.locator(':scope > summary .activity-name').click()
  const reported = page.getByRole('region', { name: 'Reported failure' })
  await expect(reported).toContainText('ConnectorQueryBudgetExceeded')
  await expect(reported).toContainText('Reduce the requested date range.')
  const nodeHandle = await products.elementHandle()
  const executionHandle = await products.locator('.activity-execution').elementHandle()
  await page.evaluate(() => window.scrollTo(0, 350))
  const scroll = await page.evaluate(() => window.scrollY)
  const initialReads = reads,
    initialExecutionReads = executionReads
  failedMessage = 'onExit: bounded provider exchange failed, exit 30'
  child.status.conditions[0]!.message = 'Updated finalization evidence'
  child.resourceVersion = '2'
  await expect.poll(() => reads, { timeout: 8000 }).toBeGreaterThan(initialReads)
  await expect.poll(() => executionReads, { timeout: 8000 }).toBeGreaterThan(initialExecutionReads)
  expect(await nodeHandle!.evaluate((el) => el.isConnected)).toBe(true)
  expect(await executionHandle!.evaluate((el) => el.isConnected)).toBe(true)
  await expect(sharedRow).not.toHaveAttribute('open')
  await expect(products.locator('.activity-execution')).toHaveAttribute('open', '')
  await expect(products).toHaveClass(/selected/)
  await expect(products).toContainText(failedMessage)
  await expect(products).toContainText('attempt 2')
  await expect(products).toContainText('exit 30')
  await expect(queue.locator('time').first()).toHaveAttribute('title', '2026-10-30T12:00:00Z')
  await expect(page.getByRole('dialog', { name: buildRef.name })).toContainText(
    'Updated finalization evidence',
  )
  expect(Math.abs((await page.evaluate(() => window.scrollY)) - scroll)).toBeLessThan(5)
  await page.evaluate(() => window.scrollTo(0, 0))
  await page.screenshot({
    path: 'test-results/activity-desktop.png',
    fullPage: true,
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.screenshot({
    path: 'test-results/activity-mobile.png',
    fullPage: true,
  })
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  )
  expect(mock.calls.some((c) => /^(Retry|Create|Cancel|Delete|Prepare)/.test(c.method))).toBe(false)
})

test('slow failed selection never pairs previous resource with new kind actions', async ({
  page,
}) => {
  await mockApi(page)
  const rootRef = {
    namespace: 'team-a',
    kind: 'SnapshotPreparation',
    name: 'selection',
    uid: 'selection',
  }
  const root = { id: 'selection', resourceRef: rootRef, displayState: 'Running' }
  const table = {
    id: 'table',
    resourceRef: {
      namespace: 'team-a',
      kind: 'TableSnapshot',
      name: 'orders-snapshot',
      uid: 'orders-snapshot-uid',
    },
    displayName: 'orders',
    displayState: 'Ready',
  }
  const graph = {
    id: 'graph',
    resourceRef: {
      namespace: 'team-a',
      kind: 'GraphSnapshot',
      name: 'commerce-snapshot',
      uid: 'commerce-snapshot-uid',
    },
    displayName: 'commerce',
    displayState: 'Ready',
  }
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [root] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({
      json: {
        nodes: [root, table, graph],
        edges: [
          { from: root.id, to: table.id, kind: 2 },
          { from: root.id, to: graph.id, kind: 2 },
        ],
      },
    }),
  )
  let finish!: () => void, arrive!: () => void
  const pending = new Promise<void>((resolve) => {
      finish = resolve
    }),
    arrived = new Promise<void>((resolve) => {
      arrive = resolve
    })
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetGraphSnapshot', async (route) => {
    arrive()
    await pending
    await route.fulfill({
      status: 403,
      json: { code: 'permission_denied', message: 'Graph read denied' },
    })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const queue = page.getByRole('region', { name: 'Activity queue', exact: true })
  const tableRow = queue.locator('[data-activity-id="table"]')
  const graphRow = queue.locator('[data-activity-id="graph"]')
  await tableRow.locator(':scope > summary .activity-row-icons').click()
  const tableTrigger = tableRow.locator(':scope > summary .activity-name')
  await tableTrigger.click()
  await expect(page.getByRole('dialog', { name: 'orders-snapshot', exact: true })).toBeVisible()
  await graphRow.locator(':scope > summary .activity-row-icons').click()
  const graphTrigger = graphRow.locator(':scope > summary .activity-name')
  await graphTrigger.click()
  await arrived
  const drawer = page.getByRole('dialog', { name: 'commerce-snapshot', exact: true })
  await expect(drawer).toHaveCount(1)
  await expect(page.getByRole('dialog', { name: 'orders-snapshot', exact: true })).toHaveCount(0)
  await expect(drawer.getByRole('status')).toHaveText('Loading resource…')
  await expect(drawer.getByRole('button', { name: 'Delete…', exact: true })).toHaveCount(0)
  finish()
  await expect(drawer.getByRole('alert')).toContainText('Graph read denied')
  await drawer.getByRole('button', { name: 'Close inspection', exact: true }).click()
  await expect(graphTrigger).toBeFocused()
})

test('inspecting a graph snapshot keeps table aliases in order through reordered live updates', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const aliases = ['orders', 'products', 'users']
  const snapshot = (order: string[], updatedAt?: string) => {
    const record = resource('commerce-snapshot', {
      data: {
        graphRef: { name: 'commerce' },
        tableSnapshots: Object.fromEntries(
          order.map((alias) => [alias, { name: `${alias}-snapshot`, uid: `${alias}-uid` }]),
        ),
      },
    })
    if (updatedAt) record.status.updatedAt = updatedAt
    return record
  }
  const initial = snapshot(aliases)
  mock.records.GraphSnapshot = [initial]
  const graph = {
    id: initial.uid,
    resourceRef: {
      namespace: initial.namespace,
      kind: 'GraphSnapshot',
      name: initial.name,
      uid: initial.uid,
    },
    displayState: 'Ready',
  }
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [graph] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({ json: { nodes: [graph] } }),
  )
  let beginUpdates!: () => void
  const waitForInitialOrder = new Promise<void>((resolve) => {
    beginUpdates = resolve
  })
  const updates = [
    snapshot(['users', 'orders', 'products'], '2026-10-29T00:00:01Z'),
    snapshot(['products', 'users', 'orders'], '2026-10-29T00:00:02Z'),
  ]
  let update = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/WatchGraphSnapshot', async (route) => {
    await waitForInitialOrder
    const record = updates[update++]
    return route.fulfill({
      contentType: 'application/connect+json',
      body: frames(record ? [{ type: 'WATCH_EVENT_TYPE_SNAPSHOT', resource: record }] : []),
    })
  })

  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  await page.locator(`[data-activity-id="${initial.uid}"] > summary .activity-name`).click()
  const inspector = page.getByRole('dialog', { name: initial.name, exact: true })
  const tables = inspector.getByRole('region', { name: 'Included table snapshots' })
  const links = tables.getByRole('link')
  const expectedLinks = aliases.map((alias) => `${alias}-snapshot`)
  await expect(links).toHaveText(expectedLinks)
  const products = tables.getByRole('link', { name: 'products-snapshot' })
  await products.focus()
  beginUpdates()

  for (const record of updates) {
    await expect(
      inspector.getByText(`Last relevant check: ${record.status.updatedAt}`),
    ).toBeVisible()
    await expect(links).toHaveText(expectedLinks, { timeout: 1000 })
    await expect(products).toBeFocused()
    await expect(products).toHaveAttribute(
      'href',
      /\/ui\/data\/table-snapshots\/products-snapshot\?uid=products-uid$/,
    )
  }
})
