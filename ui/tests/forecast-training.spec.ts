import { expect, test } from '@playwright/test'
import { choose, mockApi, navigate, resource, signIn } from './mock-api'

for (const mode of ['TrainingStudy', 'TrainingRun'] as const) {
  test(`forecast settings are submitted for ${mode}`, async ({ page }) => {
    const mock = await mockApi(page)
    const policy = resource('default')
    policy.status.placement = {
      defaults: { trainer: { name: 'cpu-training' } },
      templates: { 'cpu-training': { allowedRoles: ['trainer'] } },
      cudaTrainer: { templates: { 'gpu-training': { allowedRoles: ['trainer'] } } },
    }
    mock.records.ProkrustPolicy = [policy]
    mock.records.PredictionQuery![0]!.status.task = 'Forecast'
    mock.records.PredictionQuery![0]!.status.mode = 'Temporal'
    await signIn(page)
    await navigate(page, '/train?create=1')
    if (mode === 'TrainingRun') await page.getByRole('button', { name: 'Single run' }).click()
    await page
      .getByLabel(mode === 'TrainingStudy' ? 'Study name' : 'Run name', { exact: true })
      .fill('forecast-test')
    await choose(page, 'Query', 'existing-query')
    await choose(page, 'Training graph input resource', 'commerce-snapshot')
    await page.getByLabel('Forecast length (optional)').fill('3')
    await page.getByLabel('Lag timesteps (optional)').fill('2')
    await page.getByRole('combobox', { name: 'Year-over-year inputs' }).click()
    await page.getByRole('option', { name: 'Disabled', exact: true }).click()
    await page.getByRole('combobox', { name: 'Selection objective' }).click()
    await page
      .getByRole('option', {
        name: mode === 'TrainingStudy' ? 'ValidationMae' : 'ValidationLoss',
        exact: true,
      })
      .click()
    await page.getByLabel('Anchor start (UTC)', { exact: true }).fill('2026-01-01T00:00')
    await page.getByLabel('Anchor end (UTC)', { exact: true }).fill('2026-02-01T00:00')
    await page.getByText('Model settings and compute budget', { exact: true }).click()
    const addGpu = page.getByRole('button', { name: 'Add NVIDIA GPU', exact: true })
    const gpuCount = page.getByRole('spinbutton', { name: 'NVIDIA GPUs', exact: true })
    const placement = page.getByRole('combobox', { name: 'Pod placement · Trainer', exact: true })
    await expect(placement).toContainText('Use workspace default · cpu-training')
    await addGpu.click()
    await expect(gpuCount).toHaveValue('1')
    await expect(addGpu).toHaveCount(0)
    if (mode === 'TrainingRun') {
      await page.getByRole('button', { name: 'Remove NVIDIA GPU', exact: true }).click()
      await expect(gpuCount).toHaveCount(0)
      await addGpu.click()
      await expect(gpuCount).toHaveValue('1')
    } else {
      await gpuCount.fill('2')
      await gpuCount.press('Tab')
    }
    await placement.click()
    await page.getByRole('option', { name: 'gpu-training', exact: true }).click()
    await page.getByRole('button', { name: 'Review training' }).click()
    await page.getByRole('button', { name: `Create ${mode}`, exact: true }).click()
    const method = `Create${mode}`
    await expect.poll(() => mock.calls.some((call) => call.method === method)).toBe(true)
    const spec = mock.calls.find((call) => call.method === method)!.body.spec
    const template = mode === 'TrainingStudy' ? spec.template : spec
    const expectedGpus = mode === 'TrainingStudy' ? '2' : '1'
    expect(template.placementTemplateRef).toEqual({ name: 'gpu-training' })
    expect(template.resources.requests['nvidia.com/gpu']).toBe(expectedGpus)
    expect(template.resources.limits['nvidia.com/gpu']).toBe(expectedGpus)
    expect(template.forecast).toEqual({ forecastLength: 3, lagTimesteps: 2, yearOverYear: false })
    expect(template.model.validationMetric).toBe('TaskLoss')
    if (mode === 'TrainingStudy') expect(spec.objective).toBe('ValidationMae')
  })
}
