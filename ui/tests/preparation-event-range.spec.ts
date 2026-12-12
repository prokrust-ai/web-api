import { expect, test, type Page } from '@playwright/test'
import { mockApi, choose, navigate, resource, signIn } from './mock-api'

async function select(page: Page, label: string, name: string) {
  await page.getByRole('combobox', { name: label, exact: true }).click()
  await page.getByRole('option', { name, exact: true }).click()
}
test('scan one graph table explicitly and keep its observed range separate from declared coverage', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const table = mock.records.Table![0]!
  table.spec.eventTime = 'created_at'
  table.spec.featureTimePolicy = 'RowEventTime'
  table.spec.columns.push({
    name: 'created_at',
    semanticType: 'Timestamp',
    physicalType: 'TimestampNanosecondUtc',
  })
  mock.records.Table!.push(resource('products', { featureTimePolicy: 'Static' }))
  mock.records.Graph![0]!.spec.tables.catalog = { tableRef: { name: 'products' } }
  const calls: string[] = []
  await page.route('**/prokrust.profile.v1.TableProfileService/StartTableProfile', (route) => {
    const body = route.request().postDataJSON()
    calls.push(body.mode)
    expect(body.definition.savedTable.uid).toBe(table.uid)
    expect(body.metrics).toContainEqual({ kind: 'METRIC_KIND_MIN_MAX', column: 'created_at' })
    expect(body.mode).toBe('PROFILE_MODE_SAMPLE')
    return route.fulfill({ json: { profileUid: 'scan-uid' } })
  })
  await page.route('**/prokrust.profile.v1.TableProfileService/GetTableProfile', (route) =>
    route.fulfill({
      json: {
        state: 'PROFILE_STATE_SUCCEEDED',
        profile: {
          mode: 'PROFILE_MODE_SAMPLE',
          definitionDigest: table.status.semanticDigest,
          metrics: [
            {
              kind: 'METRIC_KIND_MIN_MAX',
              column: 'created_at',
              basis: 'METRIC_BASIS_EXACT_SCANNED',
              minimum: { value: '2024-01-02T00:00:00Z' },
              maximum: { value: '2026-03-04T00:00:00Z' },
            },
          ],
        },
      },
    }),
  )
  await page.route(
    '**/prokrust.profile.v1.TableProfileService/GetTableProfile',
    (route) => route.fulfill({ json: { state: 'PROFILE_STATE_READING' } }),
    { times: 1 },
  )
  await signIn(page)
  await navigate(page, '/train?create=1')
  await choose(page, 'Query', 'existing-query')
  await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Prepare training data' })
  await dialog.getByLabel('Preparation name', { exact: true }).fill('keep-my-draft')
  const through = dialog.getByLabel('Preparation complete through', { exact: true })
  await through.fill('2026-11-08T00:00')
  const declared = await through.inputValue()
  await dialog.getByRole('button', { name: 'Scan event range' }).click()
  const panel = dialog.getByRole('region', { name: 'Scan graph table event range' })
  await expect(panel.getByRole('button', { name: 'Start scan' })).toHaveCount(0)
  await select(page, 'Graph table to scan', 'catalog · products')
  await expect(panel.getByRole('status')).toContainText('no event-time column')
  await select(page, 'Graph table to scan', 'orders')
  const mode = panel.getByRole('combobox', { name: 'Profile mode' })
  await expect(mode).toHaveText('Sample')
  await mode.click()
  await expect(page.getByRole('option', { name: 'Metadata' })).toHaveCount(0)
  await page.getByRole('option', { name: 'Full scan' }).click()
  await expect(panel.getByLabel('Source byte limit')).toBeVisible()
  await panel.getByRole('button', { name: 'Help: Source data read' }).hover()
  await expect(
    page.getByRole('tooltip', { name: /BigQuery tracks billable bytes separately/ }),
  ).toBeVisible()
  await panel.getByRole('button', { name: 'Help: Intermediate data written' }).focus()
  await expect(page.getByRole('tooltip', { name: /Maximum intermediate data/ })).toBeVisible()
  await expect(panel.getByRole('button', { name: 'Start scan' })).toBeDisabled()
  await select(page, 'Profile mode', 'Sample')
  expect(calls).toEqual([])
  await panel.getByRole('button', { name: 'Start scan' }).click()
  const progress = panel.getByRole('progressbar', { name: 'Scan stage' })
  await expect(progress).toHaveAttribute('aria-valuetext', 'Reading')
  await expect(progress).toHaveAttribute('aria-valuenow', '3')
  const evidence = panel.getByRole('region', { name: 'Observed event-time range' })
  await expect(evidence).toContainText('Inspected sample rows')
  await expect(progress).toHaveCount(0)
  await expect(evidence.locator('time strong')).toHaveText(['Jan 2, 2024', 'Mar 4, 2026'])
  await expect(panel.getByText('Request key valid until', { exact: false })).toHaveCount(0)
  expect(calls).toEqual(['PROFILE_MODE_SAMPLE'])
  await select(page, 'Graph table to scan', 'catalog · products')
  await expect(evidence).toHaveCount(0)
  await expect(through).toHaveValue(declared)
  await expect(dialog.getByLabel('Preparation name', { exact: true })).toHaveValue('keep-my-draft')
  await dialog.getByLabel('Graph reference name', { exact: true }).fill('another-graph')
  await expect(panel).toHaveCount(0)
  await expect(dialog.getByRole('button', { name: 'Scan event range' })).toBeDisabled()
  await expect(through).toHaveValue(declared)
  expect(mock.calls.some((call) => call.method === 'CreateSnapshotPreparation')).toBe(false)
})
