import { test, expect, type Page } from '@playwright/test'
import { mockApi, resource } from './mock-api'

async function restoreSession(page: Page) {
  const mock = await mockApi(page, (_headers, namespace) => namespace === 'team-a')
  await page.route('**/auth/providers', (route) => route.fulfill({ json: { providers: [] } }))
  await page.route('**/auth/session', (route) => route.fulfill({ json: { namespace: 'team-a' } }))
  return mock
}

test('Activity inspection preserves exact identity through Back, Forward, and reload', async ({
  page,
}) => {
  await restoreSession(page)
  const snapshot = resource('graph-ready', {}, 'Ready')
  const other = resource('graph-secondary', {}, 'Ready')
  const nodes = [snapshot, other].map((r) => ({
    id: r.uid,
    displayName: r.name,
    phase: 'Ready',
    resourceRef: {
      namespace: r.namespace,
      kind: 'GraphSnapshot',
      name: r.name,
      uid: r.uid,
    },
  }))
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListActivities', (route) =>
    route.fulfill({ json: { roots: nodes } }),
  )
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetActivity', (route) =>
    route.fulfill({
      json: {
        nodes: nodes.filter((node) => node.id === route.request().postDataJSON().rootRef.uid),
      },
    }),
  )
  let current = snapshot
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetGraphSnapshot', (route) =>
    route.fulfill({ json: route.request().postDataJSON().name === other.name ? other : current }),
  )
  await page.goto('/ui/activity?from=graphs')
  const row = page.locator(`[data-activity-id="${snapshot.uid}"]`)
  await row.locator(':scope > summary .activity-row-icons').click()
  const trigger = row.locator(':scope > summary .activity-name')
  const drawer = page.getByRole('dialog', { name: snapshot.name, exact: true })
  await trigger.click()
  await expect(drawer).toBeVisible()
  const splitter = page.getByRole('separator', { name: 'Activity detail width' })
  const width = async () => (await drawer.boundingBox())!.width
  const initialWidth = await width()
  await splitter.focus()
  await splitter.press('ArrowLeft')
  expect(await width()).toBeGreaterThan(initialWidth)
  await splitter.press('Home')
  await expect(splitter).toHaveAttribute('aria-valuenow', '25')
  const box = (await splitter.boundingBox())!
  await page.mouse.move(box.x + box.width / 2, box.y + 10)
  await page.mouse.down()
  await page.mouse.move(box.x - 130, box.y + 10)
  await page.mouse.up()
  expect(Number(await splitter.getAttribute('aria-valuenow'))).toBeGreaterThan(25)
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(splitter).toBeHidden()
  await expect(drawer).toHaveAttribute('aria-modal', 'true')
  await page.setViewportSize({ width: 1280, height: 720 })
  const inspectionUrl = new URL(page.url())
  expect(Object.fromEntries(inspectionUrl.searchParams)).toEqual({
    from: 'graphs',
    inspectKind: 'GraphSnapshot',
    inspectName: snapshot.name,
    inspectUid: snapshot.uid,
    inspectNamespace: snapshot.namespace,
  })
  const otherRow = page.locator(`[data-activity-id="${other.uid}"]`)
  await otherRow.locator(':scope > summary').click({ position: { x: 12, y: 14 } })
  await otherRow.locator(':scope > summary .activity-name').click()
  const otherDrawer = page.getByRole('dialog', { name: other.name, exact: true })
  await expect(otherDrawer).toBeVisible()
  const otherUrl = page.url()
  await page.goBack()
  await expect(page).toHaveURL(inspectionUrl.href)
  await expect(drawer).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(/\/ui\/activity\?from=graphs$/)
  await expect(drawer).toHaveCount(0)
  await expect(trigger).toBeFocused()
  await page.goForward()
  await expect(page).toHaveURL(inspectionUrl.href)
  await expect(drawer).toBeVisible()
  await page.goForward()
  await expect(page).toHaveURL(otherUrl)
  await expect(otherDrawer).toBeVisible()
  await page.goBack()
  await expect(drawer).toBeVisible()
  current = { ...snapshot, uid: 'replacement-uid' }
  await page.reload()
  await expect(drawer.getByRole('alert')).toContainText('Selected resource was replaced')
  await drawer.getByRole('button', { name: 'Close inspection', exact: true }).click()
  await expect(page).toHaveURL(/\/ui\/activity\?from=graphs$/)
  await expect(drawer).toHaveCount(0)
  await page.goForward()
  await expect(drawer.getByRole('alert')).toContainText('Selected resource was replaced')
})

test('a legacy preparation link opens recovery and closes without leaving Activity', async ({
  page,
}) => {
  const mock = await restoreSession(page)
  const preparation = resource('from-graph', {}, 'Running')
  mock.records.SnapshotPreparation = [preparation]
  await page.goto(
    `/ui/#/activity?preparation=${preparation.name}&uid=${preparation.uid}&from=graph`,
  )
  const review = page.getByRole('dialog', { name: 'Review or recover preparation' })
  await expect(review.getByRole('heading', { name: /from-graph/ })).toBeVisible()
  await review.getByRole('button', { name: 'Close', exact: true }).click()
  await expect(page).toHaveURL(/\/ui\/activity\?from=graph$/)
  await expect(review).toBeHidden()
})
