import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, resource } from './mock-api'
test('snapshot navigation is nested, count-only until expanded, and direct links remain usable', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.TableSnapshot!.push(
    resource(
      'failed-orders',
      { tableRef: { name: 'orders' }, coverage: { completeThrough: '2026-10-21T00:00:00Z' } },
      'Failed',
    ),
  )
  await signIn(page)
  const navigation = page.getByRole('group', { name: 'Data resources' })
  await expect(
    navigation.getByRole('button', { name: 'Table snapshots', exact: true }),
  ).toHaveCount(0)
  await expect(
    navigation.getByRole('button', { name: 'Graph snapshots', exact: true }),
  ).toHaveCount(0)
  await navigation.getByRole('button', { name: 'Tables', exact: true }).click()
  const row = page
    .getByRole('row')
    .filter({ has: page.getByRole('button', { name: 'orders', exact: true }) })
  const counts = row.getByRole('cell').filter({
    has: page.getByText('0 running · 1 failed', { exact: true }),
  })
  await expect(counts.getByText('2 total', { exact: true })).toBeVisible()
  await expect(counts.getByText('0 running · 1 failed', { exact: true })).toBeVisible()
  const historyCalls = () => mock.calls.filter((call) => call.method === 'ListSnapshotHistory')
  expect(historyCalls()).toContainEqual(
    expect.objectContaining({
      body: expect.objectContaining({ snapshotKind: 'TableSnapshot', parentName: 'orders' }),
    }),
  )
  expect(historyCalls().every((call) => !call.body.pageSize)).toBe(true)
  await row.locator('button[aria-expanded="false"]').click()
  const history = page.getByRole('region', { name: 'orders snapshots' })
  await expect(history.getByRole('button', { name: 'failed-orders', exact: true })).toBeVisible()
  expect(historyCalls()).toContainEqual(
    expect.objectContaining({
      body: expect.objectContaining({
        snapshotKind: 'TableSnapshot',
        parentName: 'orders',
        pageSize: 20,
      }),
    }),
  )
  await history.getByRole('button', { name: 'orders-snapshot', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'orders-snapshot', exact: true })).toBeVisible()
  await page.goto('/ui/data/table-snapshots/orders-snapshot?uid=orders-snapshot-uid')
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace →' }).click()
  await expect(page.getByRole('heading', { name: 'orders-snapshot', exact: true })).toBeVisible()
})
test('orphan snapshot history is discoverable and loaded only on explicit expansion', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.GraphSnapshot!.push(
    resource('orphan-graph', { graphRef: { name: 'deleted-graph' } }),
  )
  await signIn(page)
  expect(mock.calls.some((c) => c.method === 'ListSnapshotHistory' && c.body.orphanedOnly)).toBe(
    false,
  )
  await page
    .getByRole('button', { name: 'Snapshots with missing definitions', exact: true })
    .click()
  await expect(page.getByRole('button', { name: 'orphan-graph', exact: true })).toBeVisible()
  expect(
    mock.calls.filter((c) => c.method === 'ListSnapshotHistory' && c.body.orphanedOnly),
  ).toHaveLength(2)
})
test('deletion review names exact resource and keeps denied deletion disabled', async ({
  page,
}) => {
  await mockApi(page)
  let deletes = 0
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ReviewDeletion', (route) =>
    route.fulfill({
      json: {
        resource: resource('orders'),
        allowed: false,
        permissionsKnown: true,
        reason: 'Referenced by Table/orders',
        dependants: [{ kind: 'Table', name: 'orders', uid: 'orders-uid' }],
        finalizers: ['storage-retention'],
        retentionNotice: 'Artifacts retained.',
      },
    }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/DeleteS3Connection', (route) => {
    deletes++
    return route.fulfill({ json: { deletionRequested: true } })
  })
  await signIn(page)
  await page.getByRole('button', { name: 'Delete…', exact: true }).first().click()
  const dialog = page.getByRole('dialog', { name: 'Delete Table', exact: true })
  await expect(dialog.getByText('Referenced by Table/orders')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Confirm deletion', exact: true })).toBeDisabled()
  expect(deletes).toBe(0)
})
test('training references an accepted preparation immediately without preview or waiting', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.GraphSnapshot = []
  await page.route('**/prokrust.api.v1alpha1.CatalogService/CreateSnapshotPreparation', (route) => {
    const body = route.request().postDataJSON()
    expect(body.spec).toMatchObject({
      graphRef: { name: 'commerce' },
      tables: { orders: { snapshotTemplate: {} } },
    })
    expect(body.spec.plan).toBeUndefined()
    return route.fulfill({ json: resource(body.name, body.spec, 'WaitingForDependencies') })
  })
  await signIn(page)
  await navigate(page, '/train?create=1')
  await page.getByLabel('Study name', { exact: true }).fill('pending-study')
  const { choose } = await import('./mock-api')
  await choose(page, 'Query', 'existing-query')
  await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Prepare training data', exact: true })
  await dialog.getByLabel('Preparation name', { exact: true }).fill('pending-preparation')
  await dialog.getByLabel('Preparation complete through', { exact: true }).fill('2026-11-08T00:00')
  await dialog.getByRole('button', { name: 'Create preparation', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.getByLabel('Study name', { exact: true })).toHaveValue('pending-study')
  await expect(
    page.getByRole('textbox', { name: 'Reference name (may be created later)', exact: true }),
  ).toHaveValue('pending-preparation')
  expect(mock.calls.some((call) => call.method === 'PreviewSnapshotPreparation')).toBe(false)
  await page.getByRole('button', { name: 'Review training' }).click()
  await expect(
    page.getByRole('button', { name: 'Create TrainingStudy', exact: true }),
  ).toBeVisible()
})
