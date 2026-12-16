import { expect, test } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

const endpoint = '**/prokrust.api.v1alpha1.CatalogService/SetResourceTitle'
test('rename a table, find it by either title or name, and clear the override', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const table = mock.records.Table![0]!
  const edits: string[] = []
  await page.route(endpoint, async (route) => {
    const body = route.request().postDataJSON()
    expect(body).toEqual({
      kind: 'Table',
      name: table.name,
      namespace: table.namespace,
      uid: table.uid,
      resourceVersion: table.resourceVersion,
      title: body.title,
    })
    edits.push(body.title)
    table.resourceVersion = String(Number(table.resourceVersion) + 1)
    await route.fulfill({
      json: { ...table, annotations: body.title ? { 'prokrust.ai/title': body.title } : {} },
    })
  })
  await signIn(page)
  const edit = page.getByRole('button', { name: 'Edit title for orders', exact: true })
  await edit.click()
  const title = page.getByRole('textbox', { name: 'Display title' })
  const save = page.getByRole('button', { name: 'Save title', exact: true })
  await title.fill('💡'.repeat(121))
  await expect(save).toBeDisabled()
  await title.fill('  Recent sales  ')
  await save.click()
  const named = page.getByRole('button', { name: 'Recent sales', exact: true })
  await expect(named).toBeVisible()
  const search = page.getByRole('textbox', { name: 'Search tables' })
  for (const value of ['sales', 'orders']) {
    await search.fill(value)
    await expect(named).toBeVisible()
  }
  await edit.click()
  await expect(title).toHaveValue('Recent sales')
  await page.getByRole('button', { name: 'Clear', exact: true }).click()
  await save.click()
  await expect(page.getByRole('button', { name: 'orders', exact: true })).toBeVisible()
  expect(edits).toEqual(['Recent sales', ''])
})

test('managed resources omit edit and denied edits keep the original title', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.Table!.push({
    ...mock.records.Table![0]!,
    name: 'managed',
    uid: 'managed-uid',
    ...{
      annotations: { 'argocd.argoproj.io/tracking-id': 'demo', 'prokrust.ai/title': 'Warehouse' },
    },
  })
  await page.route(endpoint, (route) =>
    route.fulfill({
      status: 403,
      json: { code: 'permission_denied', message: 'Title change denied' },
    }),
  )
  await signIn(page)
  await expect(page.getByRole('button', { name: 'Warehouse', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Edit title for managed' })).toHaveCount(0)
  await page.getByRole('button', { name: 'Edit title for orders', exact: true }).click()
  await page.getByLabel('Display title').fill('Attempt')
  await page.getByRole('button', { name: 'Save title' }).click()
  await expect(page.getByRole('dialog')).toContainText(/denied|permission/i)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await expect(page.getByRole('button', { name: 'orders', exact: true })).toBeVisible()
})

test('query title updates the current workspace and recent link while keeping the same deep link', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  await page.route(endpoint, async (route) => {
    const body = route.request().postDataJSON()
    expect(body.kind).toBe('PredictionQuery')
    expect(body.uid).toBe(query.uid)
    Object.assign(query, { resourceVersion: '2', annotations: { 'prokrust.ai/title': body.title } })
    await route.fulfill({ json: query })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'existing-query', exact: true }).click()
  await expect(page).toHaveURL(
    /existing-query\/runs\/run\/existing-run\?queryUid=existing-query-uid&uid=existing-run-uid/,
  )
  const url = page.url()
  await page.getByRole('button', { name: 'Edit title for existing-query', exact: true }).click()
  await page.getByLabel('Display title').fill('July spend')
  await page.getByRole('button', { name: 'Save title' }).click()
  await expect(page.getByRole('heading', { name: 'July spend', exact: true })).toBeVisible()
  await expect(page).toHaveURL(url)
  const toggle = page.getByRole('button', { name: 'Recent queries' })
  if ((await toggle.getAttribute('aria-expanded')) !== 'true') await toggle.click()
  await expect(page.getByRole('link', { name: 'July spend', exact: true })).toHaveAttribute(
    'href',
    /existing-query\?queryUid=existing-query-uid$/,
  )
})
