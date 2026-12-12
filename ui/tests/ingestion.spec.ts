import { test, expect } from '@playwright/test'
import {
  addTableKey,
  inspectSourceRpc,
  mockApi,
  openSourceTable,
  providerReply,
  signIn,
} from './mock-api'

test('inspected metadata leaves source identities and explicit conversion mappings under operator control', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await page.route(inspectSourceRpc, (route) => {
    const request = route.request().postDataJSON()
    expect(request.connection).toEqual({
      name: 'source',
      uid: 'source-uid',
      type: { apiVersion: 'aws.sources.prokrust.ai/v1beta1', kind: 'S3Connection' },
    })
    expect(JSON.parse(Buffer.from(request.selector.configJson, 'base64').toString())).toEqual({
      kind: 'object',
      path: 'exports/orders.csv',
    })
    return route.fulfill(
      providerReply({
        metadata: {
          estimatedObjects: '1',
          estimatedBytes: '100',
          observedAt: '2026-10-02T08:00:00Z',
        },
      }),
    )
  })
  const form = await openSourceTable(page)
  await form.getByLabel('Table name', { exact: true }).fill('raw-orders')
  await form.getByRole('combobox', { name: 'Kind', exact: true }).click()
  await page.getByRole('option', { name: 'object', exact: true }).click()
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toContainText(
    '100',
  )
  await expect(form.getByLabel('Column 1 name', { exact: true })).toHaveCount(0)
  await addTableKey(page, form, 'Order_ID')
  await form.getByText('Conversions and source mappings', { exact: true }).click()
  await form.getByRole('checkbox', { name: 'Set spec Conversions', exact: true }).check()
  await form.getByText('Edit Conversions', { exact: true }).click()
  await form
    .getByRole('checkbox', { name: 'Set spec Conversions Contract Version', exact: true })
    .check()
  await form.getByRole('checkbox', { name: 'Set spec Conversions Columns', exact: true }).check()
  await form.getByRole('button', { name: 'Add Columns entry', exact: true }).click()
  await form.getByText('Columns 1', { exact: true }).click()
  await form
    .getByRole('textbox', { name: 'spec Conversions Columns 1 Name', exact: true })
    .fill('Order_ID')
  const mapping = form.getByRole('region', {
    name: 'spec Conversions Columns 1 Source',
    exact: true,
  })
  await mapping.locator('summary').first().click()
  await mapping
    .getByRole('checkbox', { name: 'Set spec Conversions Columns 1 Source Name', exact: true })
    .check()
  await mapping
    .getByRole('textbox', { name: 'spec Conversions Columns 1 Source Name', exact: true })
    .fill('Order ID')
  await form
    .getByRole('checkbox', { name: 'Set spec Conversions Max Parallel Workers', exact: true })
    .check()
  const workers = form.getByRole('spinbutton', {
    name: 'spec Conversions Max Parallel Workers',
    exact: true,
  })
  await workers.fill('8')
  await workers.press('Tab')
  await form.getByRole('button', { name: 'Review Table', exact: true }).click()
  await form.getByRole('button', { name: 'Create Table', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'raw-orders', exact: true })).toBeVisible()
  const spec = mock.calls.find((call) => call.method === 'CreateTable')!.body.spec
  expect(spec.primaryKey).toBe('Order_ID')
  expect(spec.columns[0]).toMatchObject({
    name: 'Order_ID',
    physicalType: 'Utf8',
    semanticType: 'Id',
  })
  expect(spec.source.selector.config).toEqual({ kind: 'object', path: 'exports/orders.csv' })
  expect(spec.ingestion).toMatchObject({
    contractVersion: 'prokrust.ingestion/v1',
    columns: [{ name: 'Order_ID', source: { name: 'Order ID' } }],
    maxParallelWorkers: 8,
  })
})

test('incomplete table schemas stay unreviewable with or without provider metadata', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const form = await openSourceTable(page)
  await form.getByLabel('Table name', { exact: true }).fill('incomplete')
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  const review = form.getByRole('button', { name: 'Review Table', exact: true })
  await expect(review).toBeDisabled()
  await page.route(inspectSourceRpc, (route) =>
    route.fulfill(providerReply({ metadata: { estimatedObjects: '9' } })),
  )
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toContainText(
    '9',
  )
  await expect(review).toBeDisabled()
  await addTableKey(page, form, 'id')
  await expect(review).toBeEnabled()
  expect(mock.calls.some((call) => call.method === 'CreateTable')).toBe(false)
})

test('published snapshot conversion reports retain counts and page verified unit evidence', async ({
  page,
}) => {
  await mockApi(page)
  await page.route(
    '**/prokrust.api.v1alpha1.CatalogService/GetTableSnapshotConversionReport',
    async (route) => {
      const body = route.request().postDataJSON()
      expect(body.uid).toBe('orders-snapshot-uid')
      expect(body.manifestDigest).toMatch(/^sha256:/)
      const selected = body.reportIndex || 0
      await route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({
          manifestDigest: body.manifestDigest,
          reportDigest: 'sha256:' + 'b'.repeat(64),
          totalReports: 2,
          truncated: selected === 0,
          reportJson: JSON.stringify(
            selected === 0
              ? {
                  contractVersion: 'prokrust.normalization-report/v1',
                  rowCount: 'EXACT_U64_COUNT',
                  workUnits: 1,
                  completedWorkUnits: 1,
                  nullCounts: { note: 3 },
                  approximatedValues: 0,
                  omittedColumnCount: 1,
                  omittedColumns: [{ objectKey: 'source/orders.csv', columns: ['unused'] }],
                }
              : {
                  contractVersion: 'prokrust.conversion-report/v1',
                  rowCount: 96,
                  nullCounts: { note: 3 },
                },
          ).replace('"EXACT_U64_COUNT"', '9007199254740993'),
        }),
      })
    },
  )
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page
    .getByRole('row')
    .filter({ has: page.getByRole('button', { name: 'orders', exact: true }) })
    .locator('button[aria-expanded="false"]')
    .click()
  await page.getByRole('button', { name: 'orders-snapshot', exact: true }).click()
  await page.getByRole('button', { name: 'Load conversion report', exact: true }).click()
  await expect(page.getByText('Report 1 of 2')).toBeVisible()
  const normalizedRows = page
    .getByRole('region', { name: 'Conversion report', exact: true })
    .getByText('Normalized rows', { exact: true })
    .locator('..')
    .getByRole('definition')
  await expect(normalizedRows).toBeVisible()
  await expect(normalizedRows).toHaveText('9007199254740993')
  await expect(
    page.getByText('Large reference or omission lists are shortened for display.', {
      exact: false,
    }),
  ).toBeVisible()
  await expect(page.getByRole('cell', { name: 'note', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Next report', exact: true }).click()
  await expect(page.getByText('Report 2 of 2')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Next report', exact: true })).toBeDisabled()
})

test('failed conversion loads owner-bound diagnostics without a published manifest', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const snapshot = mock.records.TableSnapshot![0]!
  snapshot.status.phase = 'Failed'
  snapshot.status.conditions[0].status = 'False'
  snapshot.status.failure = {
    code: 'ConversionFailed',
    message: 'Invalid source value',
    details: {
      mediaType: 'application/vnd.prokrust.conversion-failure-index.v1+json',
    },
  }
  await page.route(
    '**/prokrust.api.v1alpha1.CatalogService/GetTableSnapshotConversionReport',
    async (route) => {
      const body = route.request().postDataJSON()
      expect(body.manifestDigest || '').toBe('')
      expect(body.uid).toBe(snapshot.uid)
      await route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({
          totalReports: 1,
          reportDigest: 'sha256:' + 'c'.repeat(64),
          reportJson: JSON.stringify({
            contractVersion: 'prokrust.conversion-report/v1',
            rowCount: 3,
            diagnostics: [
              {
                objectKey: 'source/orders.csv',
                logicalRecord: 4,
                column: 'amount',
                code: 'InvalidInteger',
                message: 'Expected a checked integer value',
              },
            ],
          }),
        }),
      })
    },
  )
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page
    .getByRole('row')
    .filter({ has: page.getByRole('button', { name: 'orders', exact: true }) })
    .locator('button[aria-expanded="false"]')
    .click()
  await page.getByRole('button', { name: 'orders-snapshot', exact: true }).click()
  await page.getByRole('button', { name: 'Load conversion report', exact: true }).click()
  await expect(
    page.getByText('source/orders.csv · record 4 · amount', { exact: true }),
  ).toBeVisible()
  expect(mock.calls.some((call) => call.method === 'ListTableSnapshotFiles')).toBe(false)
})
