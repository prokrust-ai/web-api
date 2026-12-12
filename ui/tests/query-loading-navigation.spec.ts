import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'

test('cached prediction remains clickable while query resources refresh', async ({ page }) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const run = resource('race-run', { queryRef: { name: query.name } })
  run.creationTimestamp = '2026-10-03T08:00:00Z'
  const model = resource('race-model', { trainingRunRef: { name: run.name, uid: run.uid } })
  model.creationTimestamp = '2026-10-04T08:00:00Z'
  const prediction = resource('race-prediction', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  mock.records.TrainingRun = [run]
  mock.records.Model = [model]
  mock.records.PredictionRun = [prediction]
  let holdEnabled = false,
    release!: () => void,
    arrival!: () => void
  const held = new Promise<void>((resolve) => (release = resolve))
  const arrived = new Promise<void>((resolve) => (arrival = resolve))
  await page.route(
    '**/prokrust.api.v1alpha1.TrainingService/ListTrainingStudies',
    async (route) => {
      if (holdEnabled) {
        arrival()
        await held
      }
      await route.fallback()
    },
  )
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: query.name, exact: true }).click()
  const nav = page.getByRole('navigation', { name: 'Query navigation' })
  await nav.getByRole('link', { name: 'Models', exact: true }).click()
  await page.getByRole('button', { name: model.name, exact: true }).click()
  await expect(page.getByRole('heading', { name: model.name, exact: true })).toBeVisible()
  holdEnabled = true
  await nav.getByRole('link', { name: 'Predictions', exact: true }).click()
  await arrived
  const row = page.getByRole('button', { name: prediction.name, exact: true })
  await expect(row).toBeVisible()
  await row.click()
  await expect(page).toHaveURL(/\/predictions\/run\/race-prediction\?/)
  release()
  await expect(page.getByRole('heading', { name: prediction.name, exact: true })).toBeVisible()
})
