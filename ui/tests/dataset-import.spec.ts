import { test, expect, type Page } from '@playwright/test'
import {
  mockApi,
  openSourceTable,
  browseSourceRpc,
  inspectSourceRpc,
  providerReply,
  sourceCandidate,
} from './mock-api'

async function openImport(page: Page) {
  await mockApi(page)
  const names: string[] = []
  const parent = { kind: 'dataset', dataset: 'sales' }
  const table = (name: string) =>
    sourceCandidate(name, { kind: 'table', dataset: 'sales', table: name })
  const token = Buffer.from('next').toString('base64')
  await page.route(browseSourceRpc, (r) => {
    const q = r.request().postDataJSON()
    return r.fulfill(
      providerReply(
        !q.parent
          ? { entries: [sourceCandidate('sales', parent, false)] }
          : q.pageToken
            ? { entries: [table('users'), table('orders')] }
            : {
                entries: [
                  table('orders'),
                  sourceCandidate(
                    'ignored view',
                    { ...parent, kind: 'table', table: 'ignored' },
                    false,
                  ),
                ],
                nextPageToken: token,
              },
      ),
    )
  })
  await page.route(inspectSourceRpc, (r) =>
    r.fulfill(
      providerReply({
        schema: {
          fields: [
            { name: 'id', type: { kind: 'TYPE_KIND_INT64' } },
            { name: 'created_at', type: { kind: 'TYPE_KIND_TIMESTAMP_MICROS_UTC' } },
          ],
        },
      }),
    ),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/CreateTable', (r) => {
    const q = r.request().postDataJSON()
    names.push(q.name)
    expect(q.spec.primaryKey).toBe('id')
    expect(q.spec.columns.find((c: { name: string }) => c.name === 'id').semanticType).toBe('Id')
    if (q.name === 'users')
      return r.fulfill({
        status: 409,
        contentType: 'application/json',
        body: JSON.stringify({ code: 'already_exists', message: 'Name in use' }),
      })
    return r.fulfill({
      contentType: 'application/json',
      body: JSON.stringify({
        name: q.name,
        uid: 'uid-' + q.name,
        namespace: q.namespace,
        spec: q.spec,
      }),
    })
  })
  const form = await openSourceTable(page, 'BigQueryConnection')
  await form.getByRole('combobox', { name: 'Dataset', exact: true }).click()
  await page.getByRole('option', { name: 'sales', exact: true }).click()
  await form.getByRole('button', { name: 'Import tables from this dataset' }).click()
  return { form, names }
}
test('creates only selected definitions and leaves other dataset tables untouched', async ({
  page,
}) => {
  const { form, names } = await openImport(page)
  await form.getByRole('button', { name: 'Load tables' }).click()
  await form.getByRole('checkbox', { name: 'orders', exact: true }).check()
  await form.getByRole('button', { name: 'Configure selected tables' }).click()
  await expect(
    form.getByRole('combobox', { name: 'Column 1 semantic role', exact: true }),
  ).toBeVisible()
  await form.getByRole('combobox', { name: 'Primary key', exact: true }).click()
  await page.getByRole('option', { name: 'id', exact: true }).click()
  await form.getByRole('combobox', { name: 'Feature time', exact: true }).click()
  await page.getByRole('option', { name: 'Static', exact: true }).click()
  await form.getByRole('button', { name: 'Review definitions' }).click()
  await expect(form.getByRole('heading', { name: 'Review 1 table definition' })).toBeVisible()
  await form.getByRole('button', { name: 'Create reviewed definitions' }).click()
  await expect(form.getByRole('status')).toContainText('Created 1 of 1')
  expect(names).toEqual(['orders'])
})
test('review all pages, choose keys and times explicitly, and retry only conflicting names', async ({
  page,
}) => {
  const { form, names } = await openImport(page)
  await form.getByRole('checkbox', { name: 'orders', exact: true }).check()
  await expect(form.getByText('1 selected · 1 eligible tables loaded')).toBeVisible()
  await form.getByRole('button', { name: 'Select all tables in dataset' }).click()
  await expect(form.getByText('2 selected · 2 eligible tables loaded')).toBeVisible()
  await form.getByRole('button', { name: 'Configure selected tables' }).click()
  await expect(form.getByRole('button', { name: 'Review definitions' })).toBeDisabled()
  await form.getByRole('combobox', { name: 'Primary key', exact: true }).click()
  await page.getByRole('option', { name: 'id', exact: true }).click()
  await form.getByRole('combobox', { name: 'Feature time', exact: true }).click()
  await page.getByRole('option', { name: 'Row event time · created_at', exact: true }).click()
  await form.getByRole('combobox', { name: 'Source table to configure' }).click()
  await page.getByRole('option', { name: 'users', exact: true }).click()
  await form.getByRole('button', { name: 'Previous table' }).click()
  await expect(form.getByRole('combobox', { name: 'Feature time', exact: true })).toContainText(
    'Row event time · created_at',
  )
  await expect(form.getByRole('button', { name: 'Previous table' })).toHaveCount(0)
  await form.getByRole('button', { name: 'Next table' }).click()
  await form.getByRole('combobox', { name: 'Primary key', exact: true }).click()
  await page.getByRole('option', { name: 'id', exact: true }).click()
  await form.getByRole('combobox', { name: 'Feature time', exact: true }).click()
  await page.getByRole('option', { name: 'Static', exact: true }).click()
  await form.getByRole('button', { name: 'Review definitions' }).click()
  expect(names).toEqual([])
  await form.getByRole('button', { name: 'Create reviewed definitions' }).click()
  await expect(form.getByRole('status')).toContainText('Created 1 of 2')
  await form.getByRole('button', { name: 'Edit remaining definitions' }).click()
  await form.getByLabel('Table definition name').fill('users-two')
  await form.getByRole('button', { name: 'Review definitions' }).click()
  await form.getByRole('button', { name: 'Create reviewed definitions' }).click()
  await expect(form.getByRole('status')).toContainText('Created 2 of 2')
  expect(names).toEqual(['orders', 'users', 'users-two'])
  await form.getByRole('button', { name: 'Return to tables' }).click()
  await expect(page.getByRole('heading', { name: 'Tables', level: 1, exact: true })).toBeVisible()
})
