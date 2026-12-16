import { expect, test } from '@playwright/test'
import { mockApi, navigate, resource, signIn } from './mock-api'

test('recent queries show the first five API results before any visits and keep their order', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const longName = 'weekly-demand-by-product-and-region-for-every-customer'
  const names = [longName, 'second', 'third', 'fourth', 'fifth', 'sixth']
  mock.records.PredictionQuery = names.map((name) =>
    resource(name, mock.records.PredictionQuery![0]!.spec),
  )
  await signIn(page)
  const sidebar = page.getByRole('navigation', { name: 'Workspace navigation' })
  const toggle = sidebar.getByRole('button', { name: 'Recent queries' })
  const recent = sidebar.getByRole('navigation', { name: 'Recent queries' })
  const links = recent.getByRole('link')
  await expect(toggle).toBeVisible()
  expect(
    mock.calls.filter((c) => c.method === 'ListPredictionQueries').map((c) => c.body.pageSize),
  ).toEqual([5])
  await toggle.click()
  await expect(links).toHaveText(names.slice(0, 5))
  await sidebar.getByRole('link', { name: 'Queries' }).click()
  await expect(links).toHaveText(names.slice(0, 5))
  await navigate(page, '/queries/fourth/runs?queryUid=fourth-uid')
  await expect(recent.getByRole('link', { name: 'fourth' })).toHaveAttribute('aria-current', 'page')
  await expect(links.first()).toHaveAttribute('title', longName)
  expect(await links.first().evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true)
  expect(await sidebar.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  await toggle.click()
  await expect(toggle).toHaveAttribute('aria-expanded', 'false')
  await expect(recent).toBeHidden()
  await expect(page).toHaveURL(/\/runs\?queryUid=/)
  await sidebar.getByRole('link', { name: 'Data', exact: true }).click()
  await toggle.press('Enter')
  await expect(sidebar.getByRole('link', { name: 'Tables' })).toBeVisible()
  await recent.getByRole('link', { name: 'third' }).click()
  await expect(page).toHaveURL(/\/queries\/third\/definition\?queryUid=third-uid$/)
  await expect(links).toHaveText(names.slice(0, 5))
  await sidebar.getByRole('link', { name: 'Queries', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Queries', exact: true })).toBeVisible()
  await expect(recent).toBeVisible()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(toggle).toBeHidden()
  await expect(recent).toBeHidden()
  await expect(sidebar).toBeHidden()
  await page.getByRole('button', { name: 'Menu', exact: true }).click()
  await expect(toggle).toHaveAttribute('aria-expanded', 'false')
  await toggle.click()
  await expect(recent).toBeVisible()
  await sidebar.getByRole('link', { name: 'Queries', exact: true }).click()
  await expect(page.getByRole('dialog', { name: 'Workspace menu' })).toBeHidden()
  await expect(page).toHaveURL(/\/ui\/queries$/)
})

test('replaced links are dropped and each login gets the current workspace list', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  const toggle = page.getByRole('button', { name: 'Recent queries' })
  const recent = page.getByRole('navigation', { name: 'Recent queries' })
  await navigate(page, '/queries/existing-query/runs')
  await expect(recent.getByRole('link')).toHaveAttribute(
    'href',
    /existing-query\?queryUid=existing-query-uid$/,
  )
  await navigate(page, '/queries')
  mock.records.PredictionQuery![0]!.uid = 'replacement'
  await recent.getByRole('link').click()
  await expect(page.getByRole('alert')).toContainText('This query was replaced')
  await expect(toggle).toHaveCount(0)
  await navigate(page, '/queries')
  await expect(recent.getByRole('link')).toHaveAttribute(
    'href',
    /existing-query\?queryUid=replacement$/,
  )
  await page.getByRole('button', { name: 'Disconnect' }).click()
  mock.records.PredictionQuery = [resource('another-query')]
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('navigation', { name: 'Workspace navigation' })).toBeVisible()
  await expect(toggle).toBeVisible()
  await expect(recent.getByRole('link')).toHaveText(['another-query'])
})

test('successful deletion removes a recent query', async ({ page }) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ReviewDeletion', (route) =>
    route.fulfill({ json: { resource: query, allowed: true } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/DeletePredictionQuery', (route) => {
    mock.records.PredictionQuery = []
    return route.fulfill({ json: { deletionRequested: true } })
  })
  await signIn(page)
  await navigate(page, '/queries/existing-query/definition')
  const toggle = page.getByRole('button', { name: 'Recent queries' })
  await expect(toggle).toBeVisible()
  await navigate(page, '/queries')
  await page.getByRole('button', { name: 'Delete…', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Delete PredictionQuery' })
  await dialog.getByRole('textbox').fill(query.name)
  await dialog.getByRole('button', { name: 'Confirm deletion' }).click()
  await expect(toggle).toHaveCount(0)
})

test('saving a query reloads server order without following continuation tokens', async ({
  page,
}) => {
  const mock = await mockApi(page)
  const query = mock.records.PredictionQuery![0]!
  const other = resource('newer-query')
  const requests: number[] = []
  await page.route('**/ListPredictionQueries', (route) => {
    const body = route.request().postDataJSON()
    requests.push(body.pageSize)
    const updated = mock.calls.some((call) => call.method === 'UpdatePredictionQuery')
    return route.fulfill({
      json: { resources: updated ? [query, other] : [other, query], nextPageToken: 'more' },
    })
  })
  await signIn(page)
  await navigate(page, '/queries/existing-query/definition?queryUid=existing-query-uid')
  const links = page.getByRole('navigation', { name: 'Recent queries' }).getByRole('link')
  await expect(links).toHaveText([other.name, query.name])
  await page
    .getByLabel('Prediction Query Language', { exact: true })
    .fill('PREDICT orders.total FOR EACH orders.order_id')
  await page.getByRole('button', { name: 'Review query' }).click()
  await page.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect(links).toHaveText([query.name, other.name])
  expect(requests).toEqual([5, 5])
})

test('an empty workspace keeps the Queries link without a disclosure', async ({ page }) => {
  const mock = await mockApi(page)
  mock.records.PredictionQuery = []
  await signIn(page)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await expect(page.getByRole('button', { name: 'New query' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Recent queries' })).toHaveCount(0)
})
