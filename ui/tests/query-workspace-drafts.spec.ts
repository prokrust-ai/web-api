import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn, navigate } from './mock-api'

test('returning to Predictions guards the open draft before hiding it', async ({ page }) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const run = resource('query-run', { queryRef: { name: query.name } })
  run.creationTimestamp = '2026-10-03T08:00:00Z'
  const model = resource('query-model', { trainingRunRef: { name: run.name, uid: run.uid } })
  const prediction = resource('query-prediction', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  mock.records.TrainingRun = [run]
  mock.records.Model = [model]
  mock.records.PredictionRun = [prediction]
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: query.name, exact: true }).click()
  const predictions = page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Predictions', exact: true })
  await predictions.click()
  await page.getByRole('button', { name: 'New prediction', exact: true }).click()
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('unsaved-prediction')
  await expect(predictions).toHaveAttribute('aria-current', 'page')
  await expect(page.getByRole('button', { name: /^New (training|prediction)$/ })).toHaveCount(0)
  await expect(page.getByRole('link', { name: 'Back to predictions' })).toHaveCount(0)
  let prompted = 0
  page.once('dialog', async (dialog) => {
    prompted++
    await dialog.dismiss()
  })
  await predictions.click()
  expect(prompted).toBe(1)
  await expect(page).toHaveURL(/create=1/)
  await expect(page.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue(
    'unsaved-prediction',
  )
  page.once('dialog', async (dialog) => {
    prompted++
    await dialog.accept()
  })
  await predictions.click()
  expect(prompted).toBe(2)
  await page.getByRole('button', { name: prediction.name, exact: true }).click()
  await expect(page.getByRole('heading', { name: prediction.name, exact: true })).toBeVisible()
  await predictions.click()
  await page.getByRole('button', { name: 'New prediction', exact: true }).click()
  await expect(page.getByRole('textbox', { name: 'Name', exact: true })).toBeEmpty()
})

test('scoped training draft retains its chosen objective on reopening', async ({ page }) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  query.status.task = 'Regression'
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: query.name, exact: true }).click()
  const nav = page.getByRole('navigation', { name: 'Query navigation' })
  await nav.getByRole('link', { name: 'Training' }).click()
  await page.getByRole('button', { name: 'New training', exact: true }).click()
  await expect(page.getByRole('combobox', { name: 'Selection objective' })).toBeVisible()
  await expect(page.getByRole('button', { name: /^New (training|prediction)$/ })).toHaveCount(0)
  await page.getByRole('combobox', { name: 'Selection objective' }).click()
  await page.getByRole('option', { name: 'ValidationMse' }).click()
  await nav.getByRole('link', { name: 'Models' }).click()
  await nav.getByRole('link', { name: 'Training' }).click()
  await page.getByRole('button', { name: 'New training', exact: true }).click()
  await expect(page.getByRole('combobox', { name: 'Selection objective' })).toContainText(
    'ValidationMse',
  )
})

test('changing query identity on the same route protects an unsaved definition', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const first = mock.records.PredictionQuery![0]!
  const second = resource('another-query', { graphRef: { name: 'commerce' }, pql: 'PREDICT other' })
  mock.records.PredictionQuery!.push(second)
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: first.name, exact: true }).click()
  await page.getByRole('link', { name: 'Definition', exact: true }).click()
  const editor = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await editor.fill('PREDICT unsaved')
  let prompts = 0
  page.once('dialog', async (dialog) => {
    prompts++
    await dialog.dismiss()
  })
  await navigate(page, `/queries/${second.name}/definition?queryUid=${second.uid}`)
  await expect.poll(() => prompts).toBe(1)
  await expect(editor).toHaveValue('PREDICT unsaved')
  await expect(page.getByRole('heading', { name: first.name, exact: true }).first()).toBeVisible()
  page.once('dialog', async (dialog) => {
    prompts++
    await dialog.accept()
  })
  await navigate(page, `/queries/${second.name}/definition?queryUid=${second.uid}`)
  await expect.poll(() => prompts).toBe(2)
  await expect(page.getByRole('heading', { name: second.name, exact: true }).first()).toBeVisible()
  await expect(editor).toHaveValue('PREDICT other')
})

test('query predictions accept future model intent and reject existing unrelated producers', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const unrelated = resource('unrelated-run', { queryRef: { name: 'other-query' } })
  unrelated.creationTimestamp = '2026-10-03T08:00:00Z'
  mock.records.TrainingRun = [unrelated]
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: query.name, exact: true }).click()
  await page
    .getByRole('navigation', { name: 'Query navigation' })
    .getByRole('link', { name: 'Predictions' })
    .click()
  await page.getByRole('button', { name: 'New prediction', exact: true }).click()
  await page.getByRole('textbox', { name: 'Name', exact: true }).fill('pending-prediction')
  const model = page.getByRole('group', { name: 'Model input', exact: true })
  await model.getByRole('combobox', { name: 'Source kind' }).click()
  await page.getByRole('option', { name: 'TrainingRun', exact: true }).click()
  const modelName = model.getByLabel('Reference name (may be created later)')
  await modelName.fill(unrelated.name)
  const graph = page.getByRole('group', { name: 'Scoring graph input', exact: true })
  await graph.getByLabel('Reference name (may be created later)').fill('future-snapshot')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  const review = page.getByRole('dialog', { name: 'Review creation' })
  await review.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect(review.getByRole('alert')).toContainText('associated with this query')
  expect(mock.calls.some((call) => call.method === 'CreatePredictionRun')).toBe(false)
  await review.getByRole('button', { name: 'Keep editing' }).click()
  await modelName.fill('future-run')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect
    .poll(() => mock.calls.some((call) => call.method === 'CreatePredictionRun'))
    .toBe(true)
  const spec = mock.calls.find((call) => call.method === 'CreatePredictionRun')!.body.spec
  expect(spec.modelSource).toEqual({ kind: 'TrainingRun', name: 'future-run' })
  expect(spec.graphSnapshotSource).toEqual({ kind: 'GraphSnapshot', name: 'future-snapshot' })
})

test('query title updates and detail refresh preserve the PQL draft and technical identity', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  await page.route('**/prokrust.api.v1alpha1.CatalogService/SetResourceTitle', (route) => {
    const body = route.request().postDataJSON()
    expect(body).toMatchObject({
      kind: 'PredictionQuery',
      name: query.name,
      uid: query.uid,
      resourceVersion: '1',
    })
    Object.assign(query, { resourceVersion: '2', annotations: { 'prokrust.ai/title': body.title } })
    return route.fulfill({ json: query })
  })
  await signIn(page)
  await navigate(page, '/queries/' + query.name + '/definition?queryUid=' + query.uid)
  const editor = page.getByRole('textbox', { name: 'Prediction Query Language', exact: true })
  await editor.fill('PREDICT unsaved.amount')
  await page.getByRole('button', { name: 'Edit title for ' + query.name }).click()
  await page.getByLabel('Display title').fill('Forecast revenue')
  await page.getByRole('button', { name: 'Save title', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Forecast revenue', level: 1 })).toBeVisible()
  await page.getByRole('button', { name: 'Refresh details' }).click()
  await expect(page.getByRole('textbox', { name: 'Query name', exact: true })).toHaveValue(
    query.name,
  )
  await expect(editor).toHaveValue('PREDICT unsaved.amount')
  await expect(page.getByRole('button', { name: 'Review query' })).toBeEnabled()
})
