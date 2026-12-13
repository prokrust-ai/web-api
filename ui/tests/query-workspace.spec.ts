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
  await expect(page).toHaveURL(
    /models\/this-query-model\?queryUid=existing-query-uid&uid=this-query-model-uid$/,
  )
  await expect(page.getByRole('link', { name: 'Evaluation', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await page.getByRole('link', { name: 'Definition', exact: true }).click()
  const graphContext = page.getByRole('region', { name: 'Graph context' })
  await expect(graphContext.getByRole('link', { name: 'commerce' })).toHaveAttribute(
    'href',
    '/ui/data/graphs/commerce?uid=commerce-uid',
  )
  await expect(graphContext.getByText('1 table · 0 relationships')).toBeVisible()
  await nav.getByRole('link', { name: 'Training', exact: true }).click()
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toBeVisible()
  await expect(page.getByRole('link', { name: 'unrelated-run' })).toHaveCount(0)
  await expect(nav.getByRole('link', { name: /unrelated-/ })).toHaveCount(0)
  await nav.getByRole('link', { name: 'Models', exact: true }).click()
  await expect(page.getByRole('button', { name: mock.run.name, exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'unrelated-model', exact: true })).toHaveCount(0)
  await page.getByRole('button', { name: mock.run.name, exact: true }).click()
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
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toBeVisible()
  expect(tokens).toEqual(['', 'next'])
  mock.query.uid = 'replacement'
  await navigate(page, '/data')
  await navigate(page, '/queries/existing-query/runs?queryUid=existing-query-uid')
  await expect(page.getByRole('alert')).toContainText('This query was replaced')
  await expect(
    page
      .getByRole('region', { name: 'Training history' })
      .getByRole('link', { name: mock.run.name }),
  ).toHaveCount(0)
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
    .getByRole('link', { name: 'Training' })
    .click()
  await expect(pql).toHaveValue('PREDICT changed.amount FOR EACH orders.order_id')
  page.once('dialog', (dialog) => dialog.accept())
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Training' })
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
  await page.getByRole('button', { name: mock.run.name, exact: true }).click()
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  await expect(provenance.getByRole('link', { name: mock.run.name })).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Training history', exact: true })).toBeVisible()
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

test('active training opens first and narrow history supports keyboard navigation', async ({
  page,
}) => {
  const { query, run, model } = await fixture(page)
  run.status.phase = 'Running'
  run.status.conditions[0].status = 'False'
  Object.assign(run, { annotations: { 'prokrust.ai/title': 'Active forecast' } })
  Object.assign(model, { annotations: { 'prokrust.ai/title': 'Saved forecast' } })
  await signIn(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await navigate(page, '/queries/' + query.name + '?queryUid=' + query.uid)
  await expect(page.getByRole('heading', { name: 'Active forecast', exact: true })).toBeVisible()
  await expect(page.getByRole('link', { name: 'Charts', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  const toggle = page.getByRole('button', { name: 'History', exact: true })
  const history = page.getByRole('navigation', { name: 'Query navigation' })
  await expect(toggle).toHaveAttribute('aria-expanded', 'false')
  await toggle.press('Enter')
  await expect(history).toBeVisible()
  await history.getByRole('link', { name: /^Saved forecast Model/ }).press('Enter')
  await expect(page.getByRole('heading', { name: 'Saved forecast', exact: true })).toBeVisible()
  await expect(history).toBeHidden()
  await page.getByRole('link', { name: 'Details', exact: true }).click()
  await expect(page.getByText(model.name, { exact: true })).toBeVisible()
  await page.goBack()
  await expect(page.getByRole('link', { name: 'Evaluation', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  await page.goBack()
  await expect(page.getByRole('heading', { name: 'Active forecast', exact: true })).toBeVisible()
})

test('an older model diagnostics link continues to its exact run, preserving attempt and view', async ({
  page,
}) => {
  const { query, model, run } = await fixture(page)
  await signIn(page)
  await navigate(
    page,
    '/queries/' +
      query.name +
      '/models/' +
      model.name +
      '?queryUid=' +
      query.uid +
      '&uid=' +
      model.uid +
      '&view=diagnostics&attempt=recorded',
  )
  await expect(page.getByRole('link', { name: 'Charts', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  )
  const url = new URL(page.url())
  expect(url.pathname).toEqual('/ui/queries/' + query.name + '/runs/run/' + run.name)
  expect(url.searchParams.get('uid')).toBe(run.uid)
  expect(url.searchParams.get('attempt')).toBe('recorded')
  expect(url.searchParams.get('view')).toBe('diagnostics')
})

test('history distinguishes repeated titles and labels the prediction with its pinned model', async ({
  page,
}) => {
  const { records, query, run, model } = await fixture(page)
  const second = resource('another-query-run', { queryRef: { name: query.name } })
  second.creationTimestamp = run.creationTimestamp
  records.TrainingRun!.push(second)
  for (const item of [run, second])
    Object.assign(item, { annotations: { 'prokrust.ai/title': 'Forecast' } })
  Object.assign(model, { annotations: { 'prokrust.ai/title': 'Published forecast' } })
  await signIn(page)
  await navigate(page, '/queries/' + query.name + '/definition?queryUid=' + query.uid)
  const history = page.getByRole('navigation', { name: 'Query navigation' })
  const first = history.locator('a[href*="/runs/run/' + run.name + '"]')
  const next = history.locator('a[href*="/runs/run/' + second.name + '"]')
  await expect(first).toContainText('Forecast')
  await expect(next).toContainText('Forecast')
  expect(await first.innerText()).not.toEqual(await next.innerText())
  await expect(history.locator('a[href*="/predictions/run/"]')).toContainText(
    'Model · Published forecast',
  )
})

test('refreshing model history removes its source link when the run was replaced', async ({
  page,
}) => {
  const { query, run, model } = await fixture(page)
  model.status.trainingQueryRef = { name: query.name, uid: query.uid }
  await signIn(page)
  await navigate(
    page,
    '/queries/' +
      query.name +
      '/models/' +
      model.name +
      '?queryUid=' +
      query.uid +
      '&uid=' +
      model.uid,
  )
  const provenance = page.getByRole('complementary', { name: 'Provenance' })
  const source = provenance.getByRole('link', { name: run.name })
  const saved = page.getByRole('link', { name: 'Training history', exact: true })
  await expect(source).toBeVisible()
  await expect(saved).toHaveCount(0)
  run.uid = 'replacement-uid'
  await page.getByRole('button', { name: 'Refresh history' }).click()
  await expect(source).toHaveCount(0)
  await expect(saved).toBeVisible()
})
