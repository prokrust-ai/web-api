import { test, expect } from '@playwright/test'
import { addTableKey, inspectSourceRpc, mockApi, openSourceTable, providerReply } from './mock-api'

test('a deadline response allows retry on the same source even after a status-only update', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const form = await openSourceTable(page)
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  mock.records.S3Connection![0]!.resourceVersion = '2'
  await form.getByRole('button', { name: 'Refresh source connection' }).click()
  let attempts = 0
  await page.route(inspectSourceRpc, (route) => {
    const request = route.request().postDataJSON()
    expect(request.connection.uid).toBe('source-uid')
    expect(JSON.parse(Buffer.from(request.selector.configJson, 'base64').toString()).path).toBe(
      'exports/orders.csv',
    )
    attempts++
    return attempts === 1
      ? route.fulfill({
          status: 504,
          json: {
            code: 'deadline_exceeded',
            message: 'Source inspection worker deadline exceeded',
          },
        })
      : route.fulfill(providerReply({ metadata: { estimatedObjects: '17' } }))
  })
  const inspect = form.getByRole('button', { name: 'Inspect source metadata' })
  await inspect.click()
  await expect(form.getByRole('alert')).toContainText('Source inspection worker deadline exceeded')
  await expect(inspect).toBeEnabled()
  await inspect.click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toContainText(
    '17',
  )
  expect(attempts).toBe(2)
})

test('refresh detects a replaced connection and cannot inspect the new identity implicitly', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const form = await openSourceTable(page)
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  mock.records.S3Connection![0]!.uid = 'replacement-source-uid'
  await form.getByRole('button', { name: 'Refresh source connection' }).click()
  await expect(form.getByRole('alert')).toContainText('Connection identity changed')
  await page.route(inspectSourceRpc, (route) => {
    expect(route.request().postDataJSON().connection.uid).toBe('source-uid')
    return route.fulfill({
      status: 409,
      json: { code: 'failed_precondition', message: 'Connection UID changed' },
    })
  })
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('alert')).toContainText('Connection UID changed')
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(
    'exports/orders.csv',
  )
})

for (const change of ['selector', 'connector'] as const) {
  test(`changing the ${change} during inspection ignores the original late result`, async ({
    page,
  }) => {
    await mockApi(page)
    const form = await openSourceTable(page)
    const path = form.getByRole('textbox', { name: 'Path', exact: true })
    await path.fill('exports/old.csv')
    let finish!: () => void
    const pending = new Promise<void>((resolve) => {
      finish = resolve
    })
    let done!: () => void
    const delivered = new Promise<void>((resolve) => {
      done = resolve
    })
    await page.route(inspectSourceRpc, async (route) => {
      await pending
      try {
        await route.fulfill(providerReply({ metadata: { basis: 'stale observation' } }))
      } catch {
      } finally {
        done()
      }
    })
    const started = page.waitForRequest(inspectSourceRpc)
    await form.getByRole('button', { name: 'Inspect source metadata' }).click()
    await started
    if (change === 'selector') {
      await path.fill('exports/new.csv')
      await expect(form.getByRole('button', { name: 'Inspect source metadata' })).toBeEnabled()
    } else {
      await form.getByRole('combobox', { name: 'Table connection type', exact: true }).click()
      await page.getByRole('option', { name: /^BigQueryConnection ·/ }).click()
      await expect(form.getByRole('button', { name: 'Inspect source metadata' })).toBeDisabled()
    }
    finish()
    await delivered
    await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toHaveCount(0)
    await expect(form.getByRole('textbox', { name: 'Column 1 name', exact: true })).toHaveCount(0)
    if (change === 'selector') await expect(path).toHaveValue('exports/new.csv')
  })
}

test('a connection and selector alone cannot create a Table without a valid named key', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const form = await openSourceTable(page)
  await form.getByLabel('Table name', { exact: true }).fill('new-table')
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  await form.getByRole('button', { name: 'Add column', exact: true }).click()
  await expect(form.getByText('Each column needs a valid name.')).toBeVisible()
  await expect(form.getByRole('button', { name: 'Review Table', exact: true })).toBeDisabled()
  expect(mock.calls.some((call) => call.method === 'CreateTable')).toBe(false)
})

test('provider field help is keyboard accessible and rejected inspection leaves the selector editable', async ({
  page,
}) => {
  await mockApi(page)
  const form = await openSourceTable(page)
  const help = form.getByRole('button', { name: 'Help: Path', exact: true })
  const tooltip = page.getByRole('tooltip').filter({ hasText: 'Path.' })
  await expect(form.getByRole('combobox', { name: 'Kind', exact: true })).toBeFocused()
  await help.focus()
  await expect(tooltip).toBeVisible()
  await help.press('Escape')
  await expect(tooltip).toBeHidden()
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/forbidden.csv')
  await page.route(inspectSourceRpc, (route) =>
    route.fulfill({
      status: 403,
      json: { code: 'permission_denied', message: 'Inspection denied' },
    }),
  )
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('alert')).toContainText('Inspection denied')
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/allowed.csv')
  await expect(form.getByRole('textbox', { name: 'Path', exact: true })).toHaveValue(
    'exports/allowed.csv',
  )
})

test('metadata inspection and retry preserve a manually accepted schema and primary key', async ({
  page,
}) => {
  await mockApi(page)
  const form = await openSourceTable(page)
  await form.getByLabel('Table name', { exact: true }).fill('new-table')
  await addTableKey(page, form, 'edited_id')
  await form.getByRole('textbox', { name: 'Path', exact: true }).fill('exports/orders.csv')
  let calls = 0
  await page.route(inspectSourceRpc, (route) =>
    ++calls === 1
      ? route.fulfill({
          status: 504,
          json: { code: 'deadline_exceeded', message: 'Temporary inspection timeout' },
        })
      : route.fulfill(
          providerReply({
            schema: { fields: [{ name: 'different_id', type: { kind: 'TYPE_KIND_UTF8' } }] },
          }),
        ),
  )
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('alert')).toContainText('Temporary inspection timeout')
  await form.getByRole('button', { name: 'Inspect source metadata' }).click()
  await expect(form.getByRole('region', { name: 'Source metadata', exact: true })).toBeVisible()
  await expect(form.getByLabel('Column 1 name', { exact: true })).toHaveValue('edited_id')
  await expect(form.getByRole('combobox', { name: 'Definition primary key' })).toContainText(
    'edited_id',
  )
  await form.getByRole('button', { name: 'Review Table', exact: true }).click()
  await expect(form.getByRole('button', { name: 'Create Table', exact: true })).toBeEnabled()
  expect(calls).toBe(2)
})
