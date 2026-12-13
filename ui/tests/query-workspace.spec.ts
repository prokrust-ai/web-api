import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn, navigate } from './mock-api'

async function fixture(page: Parameters<typeof mockApi>[0]) {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const run = resource('this-query-run', { queryRef: { name: query.name } })
  run.creationTimestamp = '2026-10-03T08:00:00Z'
  const other = resource('unrelated-run', { queryRef: { name: 'other-query' } })
  other.creationTimestamp = run.creationTimestamp
  const model = resource('this-query-model', { trainingRunRef: { name: run.name, uid: run.uid } })
  model.creationTimestamp = '2026-10-04T08:00:00Z'
  const prediction = resource('this-query-prediction', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  mock.records.TrainingRun = [run, other]
  mock.records.Model = [model, resource('unrelated-model')]
  mock.records.PredictionRun = [prediction, resource('unrelated-prediction')]
  return { ...mock, query, run, model }
}

test('query navigation keeps associated runs, models and predictions together', async ({
  page,
}) => {
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(e.message))
  const mock = await fixture(page)
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: mock.query.name, exact: true }).click()
  await expect(
    page
      .getByRole('navigation', { name: 'Workspace navigation' })
      .getByRole('link', { name: 'Queries', exact: true }),
  ).toHaveClass(/router-link-active/)
  const nav = page.getByRole('navigation', { name: 'Query navigation' })
  await expect(
    page.getByRole('heading', { name: mock.query.name, exact: true }).first(),
  ).toBeVisible()
  const graphContext = page.getByRole('region', { name: 'Graph context' })
  await expect(graphContext.getByRole('link', { name: 'commerce' })).toHaveAttribute(
    'href',
    '/ui/data/graphs/commerce?uid=commerce-uid',
  )
  await expect(graphContext.getByText('1 table · 0 relationships')).toBeVisible()
  await nav.getByRole('link', { name: 'Runs', exact: true }).click()
  await expect(page.getByRole('button', { name: mock.run.name, exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-run', exact: true })).toHaveCount(0)
  await expect(page.getByRole('heading', { name: 'Studies', exact: true })).toBeVisible()
  await nav.getByRole('link', { name: 'Models', exact: true }).click()
  await expect(page.getByRole('button', { name: mock.model.name, exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-model', exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: mock.model.name, exact: true }).click()
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  await expect(provenance.getByRole('link', { name: mock.run.name })).toHaveAttribute(
    'href',
    /\/runs\/run\/this-query-run\?queryUid=existing-query-uid&uid=this-query-run-uid$/,
  )
  const evaluation = page.getByRole('region', { name: 'Evaluation results', exact: true })
  await expect(evaluation.getByRole('row', { name: /Validation/ })).toContainText('0.25')
  await expect(evaluation.getByRole('row', { name: /^Test/ })).toHaveCount(0)
  await nav.getByRole('link', { name: 'Predictions', exact: true }).click()
  await expect(
    page.getByRole('button', { name: 'this-query-prediction', exact: true }),
  ).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-prediction', exact: true })).toHaveCount(
    0,
  )
  expect(errors).toEqual([])
})

test('reloading published files clears the previous preview and pagination', async ({ page }) => {
  await fixture(page)
  await signIn(page)
  await navigate(
    page,
    '/queries/existing-query/predictions/run/this-query-prediction?queryUid=existing-query-uid&uid=this-query-prediction-uid',
  )
  const files = page.getByRole('region', { name: 'Published files' })
  await files.getByRole('button', { name: 'Preview rows' }).click()
  await expect(files.getByRole('region', { name: 'Sample rows' })).toBeVisible()
  await files.getByRole('button', { name: 'Next rows' }).click()
  await expect(files.getByRole('button', { name: 'Previous rows' })).toBeEnabled()
  await files.getByRole('button', { name: 'Reload files' }).click()
  await expect(files.getByRole('region', { name: 'Sample rows' })).toHaveCount(0)
  await files.getByRole('button', { name: 'Preview rows' }).click()
  await expect(files.getByRole('button', { name: 'Previous rows' })).toBeDisabled()
})

test('query lists traverse pagination and reject a replaced query deep link', async ({ page }) => {
  const mock = await fixture(page)
  const tokens: string[] = []
  await page.route('**/prokrust.api.v1alpha1.TrainingService/ListTrainingRuns', (route) => {
    const token = route.request().postDataJSON().pageToken || ''
    tokens.push(token)
    return route.fulfill({
      json: token ? { resources: [mock.run] } : { resources: [], nextPageToken: 'next' },
    })
  })
  await signIn(page)
  await navigate(page, '/queries/existing-query/runs?queryUid=existing-query-uid')
  await expect(page.getByRole('button', { name: mock.run.name, exact: true })).toBeVisible()
  expect(tokens).toEqual(['', 'next'])
  mock.query.uid = 'replacement'
  await navigate(page, '/data')
  await navigate(page, '/queries/existing-query/runs?queryUid=existing-query-uid')
  await expect(page.getByRole('alert')).toContainText('This query was replaced')
  await expect(page.getByRole('button', { name: mock.run.name, exact: true })).toHaveCount(0)
})

test('query definition navigation protects unsaved edits', async ({ page }) => {
  await fixture(page)
  await signIn(page)
  await navigate(page, '/queries/existing-query/definition?queryUid=existing-query-uid')
  const pql = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await pql.fill('PREDICT changed.amount FOR EACH orders.order_id')
  page.once('dialog', (dialog) => dialog.dismiss())
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Runs' })
    .click()
  await expect(pql).toHaveValue('PREDICT changed.amount FOR EACH orders.order_id')
  page.once('dialog', (dialog) => dialog.accept())
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Runs' })
    .click()
  await expect(page).toHaveURL(/\/runs\?queryUid=/)
})

test('a retained model links to its training query while an explicit scoring query owns the batch', async ({
  page,
}) => {
  const mock = await fixture(page)
  const scoring = resource('scoring-query', mock.query.spec)
  mock.records.PredictionQuery!.push(scoring)
  mock.records.TrainingRun = []
  mock.model.status.trainingQueryRef = { name: mock.query.name, uid: mock.query.uid }
  const batch = mock.records.PredictionRun![0]!
  batch.spec.queryRef = { name: scoring.name }
  Object.assign(batch, {
    labels: { 'ml.prokrust.ai/query-uid': scoring.uid },
    annotations: {
      'ml.prokrust.ai/query-ref': JSON.stringify({
        name: scoring.name,
        uid: scoring.uid,
        generation: 1,
        semanticDigest: scoring.status.semanticDigest,
      }),
    },
  })

  await signIn(page)
  await navigate(page, '/queries/existing-query/models?queryUid=existing-query-uid')
  await page.getByRole('button', { name: mock.model.name, exact: true }).click()
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  await expect(provenance.getByRole('link', { name: mock.query.name })).toHaveAttribute(
    'href',
    /\/queries\/existing-query\/definition\?queryUid=existing-query-uid$/,
  )
  await navigate(page, '/queries/existing-query/predictions?queryUid=existing-query-uid')
  await expect(page.getByRole('heading', { name: 'Predictions', exact: true })).toBeVisible()
  const entry = page.getByRole('button', { name: batch.name, exact: true })
  await expect(entry).toHaveCount(0)
  await navigate(page, '/queries/scoring-query/predictions?queryUid=scoring-query-uid')
  await expect(entry).toBeVisible()
})
