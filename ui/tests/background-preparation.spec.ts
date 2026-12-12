import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, choose, resource } from './mock-api'
test('optional preview never starts work and explicit alias choices reach create unchanged', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Graph![0]!.spec.tables.reference = { tableRef: { name: 'reference' } }
  let created: any,
    previews = 0
  await page.route(
    '**/prokrust.api.v1alpha1.CatalogService/PreviewSnapshotPreparation',
    (route) => {
      expect(route.request().postDataJSON().spec.coverage).toEqual({
        completeThrough: '2026-11-01T00:00:00Z',
      })
      previews++
      return route.fulfill({
        json: resource(
          'intent-data',
          route.request().postDataJSON().spec,
          'WaitingForDependencies',
        ),
      })
    },
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/CreateSnapshotPreparation', (route) => {
    created = route.request().postDataJSON()
    return route.fulfill({ json: resource(created.name, created.spec, 'WaitingForDependencies') })
  })
  await signIn(page)
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
  await navigate(page, '/train?create=1')
  await choose(page, 'Query', 'existing-query')
  await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Prepare training data', exact: true })
  await dialog.getByLabel('Preparation name', { exact: true }).fill('intent-data')
  await dialog.getByLabel('Preparation complete through', { exact: true }).fill('2026-11-01T00:00')
  await dialog.getByRole('combobox', { name: 'reference snapshot action' }).click()
  await page.getByRole('option', { name: 'Use snapshot', exact: true }).click()
  await dialog
    .getByLabel('reference snapshot reference name', { exact: true })
    .fill('future-reference')
  await dialog.getByRole('button', { name: 'Preview (optional)', exact: true }).click()
  await expect.poll(() => previews).toBe(1)
  expect(created).toBeUndefined()
  await dialog.getByRole('button', { name: 'Create preparation', exact: true }).click()
  await expect.poll(() => created).toBeTruthy()
  expect(created.spec.coverage).toEqual({ completeThrough: '2026-11-01T00:00:00Z' })
  expect(created.spec.tables).toEqual({
    orders: { snapshotTemplate: {} },
    reference: { snapshotRef: { name: 'future-reference' } },
  })
  expect(created.spec.plan).toBeUndefined()
  expect(created.spec.control).toBeUndefined()
})
test('prediction and endpoint can reference pending study and preparation names', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.TrainingStudy = [resource('pending-study', {}, 'Running')]
  mock.records.SnapshotPreparation = [resource('pending-data', {}, 'WaitingForDependencies')]
  await signIn(page)
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
  await navigate(page, '/predict?create=1')
  await page.getByLabel('Name', { exact: true }).fill('future-prediction')
  const model = page.getByRole('group', { name: 'Model input', exact: true })
  await model.getByRole('combobox', { name: 'Source kind' }).click()
  await page.getByRole('option', { name: 'TrainingStudy', exact: true }).click()
  await choose(page, 'Model input resource', 'pending-study')
  const graph = page.getByRole('group', { name: 'Scoring graph input', exact: true })
  await graph.getByRole('combobox', { name: 'Source kind' }).click()
  await page.getByRole('option', { name: 'SnapshotPreparation', exact: true }).click()
  await choose(page, 'Scoring graph input resource', 'pending-data')
  await page.getByRole('button', { name: 'Review batch prediction' }).click()
  await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
  await expect.poll(() => mock.calls.find((c) => c.method === 'CreatePredictionRun')).toBeTruthy()
  const spec = mock.calls.find((c) => c.method === 'CreatePredictionRun')!.body.spec
  expect(spec.modelSource).toEqual({
    kind: 'TrainingStudy',
    name: 'pending-study',
    expected: { producerUid: 'pending-study-uid' },
  })
  expect(spec.graphSnapshotSource).toEqual({
    kind: 'SnapshotPreparation',
    name: 'pending-data',
    expected: { producerUid: 'pending-data-uid' },
  })
  expect(spec.modelRef).toBeUndefined()
  expect(spec.graphSnapshotRef).toBeUndefined()
})
