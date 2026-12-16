import { expect, test, type Page } from '@playwright/test'
import { mockApi, navigate, signIn } from './mock-api'

const children = [
  { kind: 'Model', name: 'weekly-model', uid: 'model-uid' },
  { kind: 'PredictionRun', name: 'batch', uid: 'batch-uid' },
  { kind: 'TrainingRun', name: 'single', uid: 'single-uid' },
  { kind: 'TrainingRun', name: 'trial', uid: 'trial-uid' },
  { kind: 'TrainingStudy', name: 'study', uid: 'study-uid' },
]
const review = { children, activeCount: 2, allowed: true, permissionsKnown: true }

async function fixture(page: Page) {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const submitted: Record<string, unknown>[] = []
  await page.route('**/prokrust.api.v1alpha1.CatalogService/DeletePredictionQuery', (route) => {
    submitted.push(route.request().postDataJSON())
    return route.fulfill({ json: { deletionRequested: true } })
  })
  const dialog = page.getByRole('dialog', { name: 'Delete PredictionQuery' })
  const select = dialog.getByRole('checkbox', { name: 'Also delete all dependent resources (5)' })
  const confirm = dialog.getByRole('button', { name: 'Delete query and 5 dependents' })
  async function open(options: object, annotations: Record<string, string> = {}) {
    await page.route('**/prokrust.api.v1alpha1.CatalogService/ReviewDeletion', (route) =>
      route.fulfill({
        json: {
          resource: { ...query, annotations },
          allowed: false,
          reason: 'The query is still referenced.',
          permissionsKnown: true,
          dependants: children,
          queryCascade: options,
        },
      }),
    )
    await signIn(page)
    await navigate(page, '/queries')
    await page.getByRole('button', { name: 'Delete…', exact: true }).click()
  }
  return { query, submitted, dialog, select, confirm, open }
}

test('query deletion requires explicit selection and submits exactly the reviewed resources', async ({
  page,
}) => {
  const { query, submitted, dialog, select, confirm, open } = await fixture(page)
  await open(review)
  await expect(select).not.toBeChecked()
  await expect(confirm).toBeDisabled()
  await expect(dialog.getByRole('textbox')).toHaveCount(0)
  await expect(dialog.locator('summary')).toHaveText([
    '1 model',
    '1 prediction run',
    '2 training runs',
    '1 training study',
  ])
  await dialog.getByText('2 training runs', { exact: true }).click()
  await expect(dialog.getByText('trial-uid', { exact: true })).toBeVisible()
  await expect(dialog).toContainText('2 runs are active')
  await expect(dialog).toContainText('Shared snapshots, source data and stored artifacts are kept')
  await select.check()
  await dialog.getByRole('textbox').fill('wrong-query')
  await expect(confirm).toBeDisabled()
  await dialog.getByRole('textbox').fill(query.name)
  await select.uncheck()
  await expect(confirm).toBeDisabled()
  await select.check()
  await expect(dialog.getByRole('textbox')).toHaveValue('')
  await dialog.getByRole('textbox').fill(query.name)
  await confirm.click()
  await expect.poll(() => submitted.length).toBe(1)
  expect(submitted[0]).toEqual({
    namespace: query.namespace,
    name: query.name,
    uid: query.uid,
    resourceVersion: query.resourceVersion,
    queryCascade: { requestId: expect.any(String), children },
  })
})

test('endpoint and cross-query prediction blockers link to their exact identities', async ({
  page,
}) => {
  const { submitted, dialog, select, confirm, open } = await fixture(page)
  await open({
    ...review,
    allowed: false,
    reason: 'Consumers outside this query still use the selected model.',
    blockers: [
      { kind: 'InferenceEndpoint', name: 'serving', uid: 'endpoint-uid' },
      { kind: 'PredictionRun', name: 'external', uid: 'external-uid' },
    ],
  })
  await expect(select).toBeDisabled()
  await expect(confirm).toBeDisabled()
  await expect(dialog).toContainText('Consumers outside this query')
  await expect(dialog.getByRole('link', { name: 'InferenceEndpoint/serving' })).toHaveAttribute(
    'href',
    /\/predict\/endpoint\/serving\?uid=endpoint-uid$/,
  )
  await expect(dialog.getByRole('link', { name: 'PredictionRun/external' })).toHaveAttribute(
    'href',
    /\/predict\/run\/external\?uid=external-uid$/,
  )
  expect(submitted).toEqual([])
})

test('a retry uses the saved request ID and cannot switch to ordinary deletion', async ({
  page,
}) => {
  const { query, submitted, dialog, select, confirm, open } = await fixture(page)
  await open(review, {
    'ml.prokrust.ai/query-cascade': JSON.stringify({
      requestId: 'reviewed-request',
      queryUid: query.uid,
      reviewedResourceVersion: 'original',
      children,
    }),
  })
  await expect(select).toBeChecked()
  await expect(select).toBeDisabled()
  await expect(confirm).toBeDisabled()
  await dialog.getByRole('textbox').fill(query.name)
  await confirm.click()
  await expect.poll(() => submitted.length).toBe(1)
  expect(submitted[0]?.queryCascade).toEqual({ requestId: 'reviewed-request', children })
})

test('a retry never substitutes a replacement for a reviewed child', async ({ page }) => {
  const { query, submitted, dialog, open } = await fixture(page)
  await open(review, {
    'ml.prokrust.ai/query-cascade': JSON.stringify({
      requestId: 'reviewed-request',
      queryUid: query.uid,
      reviewedResourceVersion: 'original',
      children: children.map((entry) => ({ ...entry, uid: entry.uid + '-old' })),
    }),
  })
  await expect(dialog).toContainText('saved deletion request differs')
  await expect(dialog.getByRole('button', { name: 'Review again' })).toBeVisible()
  await expect(dialog.getByRole('textbox')).toHaveCount(0)
  expect(submitted).toEqual([])
})

test('query details report pending cleanup from the controller', async ({ page }) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  mock.records.PredictionQuery = [
    Object.assign(query, {
      deletionTimestamp: '2026-12-01T12:00:00Z',
      annotations: {
        'ml.prokrust.ai/query-cascade-progress': 'Waiting for TrainingRun/trial cleanup',
      },
    }),
  ]
  await signIn(page)
  await navigate(page, '/queries/existing-query/definition')
  await expect(
    page.getByText('Waiting for TrainingRun/trial cleanup', { exact: true }),
  ).toBeVisible()
  await expect(page.getByRole('button', { name: 'Deletion pending' })).toBeDisabled()
})

test('incomplete permissions block a query cascade on mobile', async ({ page }) => {
  const { dialog, select, confirm, open } = await fixture(page)
  await open({ ...review, allowed: false, permissionsKnown: false })
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(select).toBeDisabled()
  await expect(confirm).toBeDisabled()
  await expect(dialog).toContainText('Delete permissions could not be verified')
  expect(await dialog.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true)
})
