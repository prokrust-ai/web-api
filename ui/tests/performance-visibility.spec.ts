import { expect, test } from '@playwright/test'
import { mockApi, navigate, resource, signIn } from './mock-api'

const historyUrl = '**/prokrust.performance.v1.PerformanceService/List'
const panel = 'section.performance-capture'

test('Activity hides CPU profiling controls for a completed snapshot when profiling is off', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const name = 'build-orders'
  const build = { ...resource(name, { request: {} }, 'Ready'), uid: 'build-uid' }
  mock.records.SnapshotBuild = [build]
  const node = {
    id: build.uid,
    resourceRef: { namespace: 'team-a', kind: 'SnapshotBuild', name, uid: build.uid },
    displayName: name,
    phase: 'Ready',
    displayState: 'Ready',
  }
  await page.route('**/ui/config/performance.json', (route) =>
    route.fulfill({ json: { cpu: false, cuda: false } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: [node] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({ json: { nodes: [node] } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivityExecution', (route) =>
    route.fulfill({ json: { unavailableReason: 'WorkflowUnavailable' } }),
  )
  const operations: string[] = []
  page.on('request', (request) => {
    if (request.url().includes('/prokrust.performance.v1.'))
      operations.push(request.url().split('/').at(-1)!)
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Activity', exact: true }).click()
  const history = page.waitForResponse(historyUrl)
  await page.locator('[data-activity-id="build-uid"] .activity-name').click()
  const drawer = page.getByRole('dialog', { name, exact: true })
  await drawer.getByText('Full resource details', { exact: true }).click()
  expect((await history).ok()).toBe(true)
  await expect(page.locator(panel)).toHaveCount(0)
  expect(operations).toEqual(['List'])
})

for (const [name, cpu, cuda] of [
  ['CPU only', true, false],
  ['CUDA only', false, true],
  ['CPU and CUDA', true, true],
] as const) {
  test(`training capture controls follow ${name} capabilities`, async ({ page }) => {
    await mockApi(page)
    await page.route('**/ui/config/performance.json', (route) =>
      route.fulfill({ json: { cpu, cuda } }),
    )
    await signIn(page)
    await navigate(page, '/train/run/existing-run?uid=existing-run-uid')
    await page.getByRole('link', { name: 'Details', exact: true }).click()
    const capturePanel = page.locator(panel)
    await expect(capturePanel).toBeVisible()
    if (cpu) {
      await expect(capturePanel.getByRole('button', { name: 'Capture CPU' })).toBeVisible()
    } else {
      await expect(capturePanel.getByRole('button', { name: 'Capture CPU' })).toHaveCount(0)
      await expect(capturePanel.getByRole('combobox', { name: 'Process to capture' })).toHaveCount(
        0,
      )
    }
    const modes = capturePanel.getByRole('combobox', { name: 'Capture mode' })
    if (cpu && cuda) {
      await modes.click()
      await page.getByRole('option', { name: 'Cuda', exact: true }).click()
    } else {
      await expect(modes).toHaveCount(0)
    }
    if (cuda) {
      await expect(capturePanel.getByRole('button', { name: 'Arm CUDA trace' })).toBeVisible()
    } else {
      await expect(capturePanel.getByRole('button', { name: 'Arm CUDA trace' })).toHaveCount(0)
    }
  })
}

test('existing captures remain readable when the capability file is missing', async ({ page }) => {
  await mockApi(page)
  await page.route('**/ui/config/performance.json', (route) => route.fulfill({ status: 404 }))
  await page.route(historyUrl, (route) =>
    route.fulfill({
      json: {
        items: [
          {
            metadata: { name: 'capture', uid: 'capture-uid' },
            spec: { mode: 'Cpu', durationSeconds: 15 },
            status: {
              phase: 'Ready',
              artifact: { mediaType: 'application/octet-stream' },
              flamegraph: {},
            },
          },
        ],
      },
    }),
  )
  await signIn(page)
  await navigate(page, '/train/run/existing-run?uid=existing-run-uid')
  await page.getByRole('link', { name: 'Details', exact: true }).click()
  const capturePanel = page.locator(panel)
  await expect(capturePanel.getByRole('button', { name: 'View flamegraph' })).toBeVisible()
  const refresh = capturePanel.getByRole('button', { name: 'Refresh performance', exact: true })
  await expect(refresh).toHaveText('Refresh performance')
  await expect(refresh.locator('svg')).toHaveCount(0)
  await Promise.all([page.waitForResponse(historyUrl), refresh.click()])
  await expect(capturePanel.getByRole('button', { name: 'Download capture' })).toBeVisible()
  await expect(capturePanel.getByRole('button', { name: 'Capture CPU' })).toHaveCount(0)
  await expect(capturePanel.getByRole('button', { name: 'Arm CUDA trace' })).toHaveCount(0)
})
