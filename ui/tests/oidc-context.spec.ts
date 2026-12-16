import { test, expect, type Page } from '@playwright/test'
import { mockApi, resource } from './mock-api'

const reader = { id: 'a'.repeat(64), namespace: 'team-a', service_account: 'reader' }
const editor = {
  id: 'b'.repeat(64),
  namespace: 'team-a',
  service_account: 'editor',
  display_name: 'Research editor',
}
const other = { id: 'c'.repeat(64), namespace: 'team-b', service_account: 'analyst' }

function accessFixture() {
  const state = {
    authenticated: false,
    contexts: [reader, editor, other] as (typeof reader & {
      display_name?: string
      workspace_title?: string
    })[],
    identity: {
      provider: 'ory',
      issuer: 'https://auth.example.test/',
      subject: 'authenticated-test-user',
      email: 'test@example.test' as string | null,
      groups: Array.from({ length: 72 }, (_, i) => `team-${i}-${'long-group-name-'.repeat(8)}`),
    },
  }
  async function routes(page: Page) {
    await mockApi(
      page,
      (headers, namespace) =>
        state.authenticated &&
        !headers.authorization &&
        headers['x-prokrust-csrf'] === '1' &&
        state.contexts.some(
          (access) => access.id === headers['x-prokrust-context'] && access.namespace === namespace,
        ),
    )
    await page.route('**/auth/providers', (route) =>
      route.fulfill({ json: { providers: [{ id: 'ory', login_url: '/auth/login/ory' }] } }),
    )
    await page.route('**/auth/login/ory', (route) => {
      state.authenticated = true
      return route.fulfill({ status: 302, headers: { Location: '/ui/' } })
    })
    await page.route('**/auth/session', (route) => {
      if (route.request().method() === 'DELETE') {
        expect(route.request().headers()['x-prokrust-csrf']).toBe('1')
        state.authenticated = false
        return route.fulfill({ status: 204 })
      }
      return state.authenticated
        ? route.fulfill({
            json: { identity: state.identity, contexts: state.contexts, expires_in_seconds: 3600 },
          })
        : route.fulfill({ status: 401 })
    })
  }
  return { state, routes }
}
const chooser = (page: Page) => page.getByRole('combobox', { name: 'Namespace / ServiceAccount' })
const menuButton = (page: Page) => page.getByRole('button', { name: 'Menu', exact: true })
const workspaceMenu = (page: Page) => page.getByRole('dialog', { name: 'Workspace menu' })

const contextLabel = (entry: typeof reader & { display_name?: string }) =>
  `${entry.namespace} / ${entry.service_account}${entry.display_name ? ` · ${entry.display_name}` : ''}`
async function expectSelected(page: Page, entry: typeof reader & { display_name?: string }) {
  await expect(chooser(page).locator('.context-value-name')).toHaveText(
    entry.display_name || entry.service_account,
  )
  await expect(chooser(page).locator('.context-value-namespace')).toHaveText(entry.namespace)
  await expect(chooser(page)).toHaveAccessibleDescription(
    `${entry.namespace} / ${entry.service_account}`,
  )
}
async function choose(page: Page, entry: typeof reader) {
  await chooser(page).click()
  await page.getByRole('option', { name: contextLabel(entry), exact: true }).click()
}

for (const width of [320, 1440]) {
  test(`signed-in users can open a workspace directly at ${width}px`, async ({ page }) => {
    const { state, routes } = accessFixture()
    state.authenticated = true
    state.contexts = [
      { ...reader, workspace_title: 'Revenue' },
      { ...editor, workspace_title: 'Revenue' },
      { ...other, workspace_title: 'Revenue', display_name: 'a'.repeat(90) },
    ]
    await page.setViewportSize({ width, height: 800 })
    await routes(page)
    await page.goto('/ui/queries')
    const main = page.getByRole('main')
    const team = main.getByRole('region', { name: 'Revenue (team-a)' })
    await expect(team.getByRole('button')).toHaveCount(2)
    await expect(
      main.getByRole('region', { name: 'Revenue (team-b)' }).getByRole('button'),
    ).toBeVisible()
    await expect(main.getByRole('button', { name: 'Refresh access' })).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
      width,
    )
    await team.getByRole('button', { name: /Research editor/ }).press('Enter')
    await expect(page.getByRole('button', { name: 'New query', exact: true })).toBeVisible()
    await expect(page).toHaveURL(/\/ui\/queries$/)
    expect(await page.evaluate(() => sessionStorage.getItem('prokrust.accessContext.v1'))).toBe(
      editor.id,
    )
  })
}

test('provider login keeps identity, tab-specific selection and unsaved edits across context choices', async ({
  page,
  context,
}) => {
  const { routes } = accessFixture()
  await routes(page)
  await page.goto('/ui/')
  await expect(page.getByRole('button', { name: 'Sign in with SSO' })).toHaveAttribute(
    'type',
    'button',
  )
  await expect(page.getByLabel('Kubernetes bearer token')).toHaveCount(0)
  const loginRequest = page.waitForRequest(
    (request) =>
      request.isNavigationRequest() && new URL(request.url()).pathname === '/auth/login/ory',
  )
  await page.getByRole('button', { name: 'Sign in with SSO' }).press('Enter')
  await loginRequest
  await expect(page.getByRole('heading', { name: 'Choose a workspace' })).toBeVisible()
  await chooser(page).focus()
  await page.keyboard.press('ArrowDown')
  await expect(page.getByRole('listbox')).toBeVisible()
  await expect(page.getByRole('option', { name: / \/ / })).toHaveCount(3)
  await expect(page.getByRole('option', { name: 'team-a / editor · Research editor' })).toHaveCount(
    1,
  )
  await page.keyboard.press('Escape')
  await expect(chooser(page)).toBeFocused()
  await page.getByText('test@example.test', { exact: true }).click()
  const groups = page.getByRole('list', { name: 'Groups' })
  await expect(groups.getByRole('listitem')).toHaveCount(72)
  expect(await groups.evaluate((node) => node.scrollHeight > node.clientHeight)).toBe(true)
  await page.getByText('test@example.test', { exact: true }).click()
  await choose(page, reader)
  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await page.getByRole('button', { name: 'New query', exact: true }).click()
  const draft = page.getByRole('textbox', { name: 'Prediction Query Language' })
  await draft.fill('PREDICT an.unsaved.query')
  page.once('dialog', (dialog) => dialog.dismiss())
  await choose(page, editor)
  await expectSelected(page, reader)
  await expect(draft).toHaveValue('PREDICT an.unsaved.query')
  page.once('dialog', (dialog) => dialog.accept())
  await choose(page, editor)
  await expect(page).toHaveURL(/\/ui\/queries$/)
  await page.getByRole('button', { name: 'New query', exact: true }).click()
  await expect(draft).toBeEmpty()

  const secondTab = await context.newPage()
  await routes(secondTab)
  await secondTab.goto('/ui/')
  await choose(secondTab, other)
  await page.reload()
  await expectSelected(page, editor)
  await secondTab.reload()
  await expectSelected(secondTab, other)
  expect(
    await page.evaluate(() => ({ local: { ...localStorage }, tab: { ...sessionStorage } })),
  ).toEqual({
    local: {},
    tab: { 'prokrust.accessContext.v1': editor.id },
  })
  await secondTab.getByRole('button', { name: 'Sign out', exact: true }).click()
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(page.getByRole('button', { name: 'Sign in with SSO' })).toBeVisible()
  await expect(chooser(page)).toHaveCount(0)
})

test('same-namespace switches reject delayed reads and revoked context requires a new choice', async ({
  page,
}) => {
  const { routes, state } = accessFixture()
  state.authenticated = true
  state.identity.email = null
  state.identity.groups = []
  state.contexts = [reader, editor]
  await routes(page)
  let finish!: () => void
  let arrive!: () => void
  const blocked = new Promise<void>((resolve) => (finish = resolve))
  const arrived = new Promise<void>((resolve) => (arrive = resolve))
  let denyEditor = false
  const requested: string[] = []
  await page.route('**/prokrust.api.v1alpha1.CatalogService/ListTables', async (route) => {
    const headers = route.request().headers()
    const access = headers['x-prokrust-context']!
    requested.push(access)
    expect(headers.authorization).toBeUndefined()
    expect(headers['x-prokrust-csrf']).toBe('1')
    expect(route.request().postDataJSON().namespace).toBe('team-a')
    if (access === reader.id) {
      arrive()
      await blocked
      await route
        .fulfill({ json: { resources: [resource('old-context-table', {})] } })
        .catch(() => {})
    } else if (denyEditor) {
      state.contexts = [reader]
      await route.fulfill({
        status: 403,
        json: { error: 'context_revoked', code: 'permission_denied', message: 'context_revoked' },
      })
    } else {
      await route.fulfill({ json: { resources: [resource('new-context-table', {})] } })
    }
  })
  await page.goto('/ui/')
  await expect(page.getByRole('heading', { name: 'Choose a workspace' })).toBeVisible()
  await page.getByText('Email unavailable', { exact: true }).click()
  await expect(page.getByText('No groups supplied by the sign-in provider.')).toBeVisible()
  await page.getByText('Email unavailable', { exact: true }).click()
  await choose(page, reader)
  await page.getByRole('link', { name: 'Tables', exact: true }).click()
  await arrived
  await choose(page, editor)
  await page.getByRole('link', { name: 'Tables', exact: true }).click()
  await expect(page.getByRole('button', { name: 'new-context-table', exact: true })).toBeVisible()
  finish()
  await expect(page.getByRole('button', { name: 'old-context-table', exact: true })).toHaveCount(0)
  expect(requested).toEqual(expect.arrayContaining([reader.id, editor.id]))

  denyEditor = true
  await page.getByRole('link', { name: 'Connections', exact: true }).click()
  await page.getByRole('link', { name: 'Tables', exact: true }).click()
  await expect(
    page.getByRole('status').filter({ hasText: 'Workspace access changed' }),
  ).toBeVisible()
  await expect(chooser(page)).toHaveText('Select…')
  await chooser(page).click()
  await expect(page.getByRole('option', { name: 'team-a / reader' })).toBeVisible()
  await page.reload()
  await expect(chooser(page)).toHaveText('Select…')
  await expect(page.getByText(/previous workspace access is no longer available/)).toBeVisible()
})

test('sidebar workspace picker fits the viewport and accepts a keyboard selection', async ({
  page,
}) => {
  const { state, routes } = accessFixture()
  state.authenticated = true
  state.contexts = [
    reader,
    { ...editor, namespace: 'a'.repeat(63), display_name: 'Long workspace name '.repeat(8) },
  ]
  await routes(page)
  await page.setViewportSize({ width: 320, height: 700 })
  await page.goto('/ui/')
  const brand = page.getByRole('link', { name: 'Prokrust home' })
  await expect(brand.locator('img')).toBeVisible()
  await expect(brand).toHaveText('')
  await menuButton(page).click()
  await expect(workspaceMenu(page).getByRole('combobox')).toBeVisible()
  await expect(page.getByRole('link', { name: 'Documentation' })).toHaveAttribute(
    'href',
    'https://docs.prokrust.ai',
  )
  for (const width of [320, 768, 1280]) {
    await page.setViewportSize({ width, height: 800 })
    await chooser(page).focus()
    await page.keyboard.press('ArrowDown')
    await expect(page.getByRole('listbox')).toBeVisible()
    const bounds = (await page.getByRole('listbox').boundingBox())!
    expect(bounds.x).toBeGreaterThanOrEqual(0)
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(width + 1)
    await page.keyboard.press('Escape')
    await expect(page.getByRole('listbox')).toBeHidden()
    if (width === 320) {
      await expect(workspaceMenu(page)).toBeVisible()
      await page.keyboard.press('Escape')
      await expect(workspaceMenu(page)).toBeHidden()
      await expect(menuButton(page)).toBeFocused()
    }
  }
  await chooser(page).press('ArrowDown')
  await page.keyboard.press('Home')
  await page.keyboard.press('Enter')
  await expectSelected(page, state.contexts[1]!)
  await expect(page.locator('header .workspace-title')).toHaveText(state.contexts[1]!.namespace)
  await expect(page).toHaveTitle(`${state.contexts[1]!.namespace} · Prokrust`)
})

test('closed mobile picker identifies both the role and workspace', async ({ page }) => {
  const { state, routes } = accessFixture()
  state.authenticated = true
  const guest = {
    ...reader,
    namespace: 'storefront-sample',
    service_account: 'example-store-reviewer',
    display_name: 'Demo guest',
  }
  const admin = {
    ...editor,
    namespace: guest.namespace,
    service_account: 'example-app-admin',
    display_name: 'Demo admin',
  }
  const another = { ...admin, id: other.id, namespace: 'another-workspace' }
  state.contexts = [guest, admin, another]
  await routes(page)
  await page.setViewportSize({ width: 320, height: 700 })
  await page.goto('/ui/')
  await menuButton(page).click()
  for (const entry of state.contexts) {
    await choose(page, entry)
    await expect(workspaceMenu(page)).toBeHidden()
    await menuButton(page).click()
    await expectSelected(page, entry)
    expect(await chooser(page).evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
  }
})

test('mobile menu returns focus and closes only after successful navigation or a workspace change', async ({
  page,
}) => {
  const { state, routes } = accessFixture()
  state.authenticated = true
  await routes(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/ui/')
  const trigger = menuButton(page)
  const menu = workspaceMenu(page)
  const navigation = page.getByRole('navigation', { name: 'Workspace navigation' })
  const logout = page.getByRole('button', { name: 'Sign out', exact: true })
  await trigger.click()
  await choose(page, reader)
  await expect(menu).toBeHidden()
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()

  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 800 })
    await expect(trigger).toBeInViewport()
    await expect(navigation).toBeHidden()
    await expect(chooser(page)).toBeHidden()
    await expect(logout).toBeHidden()
    const banner = page.getByRole('banner')
    await expect(banner).toContainText(reader.namespace)
    expect((await banner.boundingBox())!.height).toBeLessThanOrEqual(60)
    const home = (await banner.getByRole('link', { name: 'Prokrust home' }).boundingBox())!
    const button = (await trigger.boundingBox())!
    expect(button.y).toBeLessThan(home.y + home.height)
    expect(home.y).toBeLessThan(button.y + button.height)
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await trigger.press('Enter')
    await expect(menu.getByText('test@example.test', { exact: true })).toBeVisible()
    await expect(menu.getByRole('link', { name: 'Documentation' })).toBeVisible()
    await expect(logout).toBeVisible()
    await expectSelected(page, reader)
    await expect(navigation).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(menu).toBeHidden()
    await expect(trigger).toBeFocused()
  }

  await trigger.click()
  await navigation.getByRole('link', { name: 'Queries', exact: true }).click()
  await expect(menu).toBeHidden()
  await page.getByRole('button', { name: 'New query', exact: true }).click()
  const draft = page.getByRole('textbox', { name: 'Prediction Query Language' })
  await draft.fill('PREDICT unsaved')
  await trigger.click()
  page.once('dialog', (dialog) => dialog.dismiss())
  await choose(page, editor)
  await expect(menu).toBeVisible()
  await expectSelected(page, reader)
  await page.keyboard.press('Escape')
  await expect(menu).toBeHidden()
  await expect(draft).toHaveValue('PREDICT unsaved')
  await trigger.click()
  page.once('dialog', (dialog) => dialog.accept())
  await choose(page, editor)
  await expect(menu).toBeHidden()
  await expect(page).toHaveURL(/\/ui\/queries$/)

  await trigger.click()
  await expectSelected(page, editor)
  await page.setViewportSize({ width: 1280, height: 800 })
  await expect(menu).toBeHidden()
  await expect(trigger).toBeHidden()
  await expect(navigation).toHaveCount(1)
  await expect(logout).toHaveCount(1)
  await expectSelected(page, editor)
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(trigger).toBeVisible()
  await expect(menu).toBeHidden()
  await trigger.click()
  await expect(navigation).toHaveCount(1)
  await expect(logout).toHaveCount(1)
  await expectSelected(page, editor)
})

test('mobile menu keeps a failed sign-out visible and allows retry', async ({ page }) => {
  const { state, routes } = accessFixture()
  state.authenticated = true
  await routes(page)
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/ui/')
  const menu = workspaceMenu(page)
  await menuButton(page).click()
  await page.route(
    '**/auth/session',
    (route) =>
      route.request().method() === 'DELETE' ? route.fulfill({ status: 503 }) : route.fallback(),
    { times: 1 },
  )
  const logout = menu.getByRole('button', { name: 'Sign out' })
  await logout.click()
  await expect(menu.getByRole('alert')).toContainText('Server logout failed')
  await logout.click()
  await expect(menu).toBeHidden()
  await expect(menuButton(page)).toBeHidden()
  expect(state.authenticated).toBe(false)
})

test('signed-out SSO users can open the token form, retry invalid credentials and connect for this tab only', async ({
  page,
}) => {
  await mockApi(
    page,
    (headers, namespace) => namespace === 'team-a' && headers.authorization === 'Bearer test-token',
  )
  await page.route('**/auth/providers', (r) =>
    r.fulfill({ json: { providers: [{ id: 'sso', login_url: '/auth/login/sso' }] } }),
  )
  await page.route('**/auth/session', (r) => r.fulfill({ status: 401 }))
  await page.route('**/auth/service-account/verify', (r) => {
    expect(r.request().method()).toBe('POST')
    expect(r.request().headers()['x-prokrust-csrf']).toBe('1')
    expect(r.request().postDataJSON()).toEqual({ namespace: 'team-a' })
    return r.request().headers().authorization === 'Bearer test-token'
      ? r.fulfill({ json: { namespace: 'team-a', workspace_title: 'Sales analytics' } })
      : r.fulfill({ status: 401 })
  })
  await page.goto('/ui/')
  await expect(page.getByRole('button', { name: 'Sign in with SSO' })).toHaveAttribute(
    'type',
    'button',
  )
  const toggle = page.getByRole('button', { name: 'Use a service account token' })
  await toggle.focus()
  await page.keyboard.press('Enter')
  await expect(toggle).toHaveAttribute('aria-expanded', 'true')
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  const token = page.getByLabel('Kubernetes bearer token', { exact: true })
  await token.fill('expired-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('alert')).toContainText('invalid or expired')
  await token.fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('heading', { name: 'Tables', level: 1 })).toBeVisible()
  await expect(page.locator('.workspace-title')).toHaveText('Sales analytics')
  await expect(page).toHaveTitle('Sales analytics · Prokrust')
  await expect(page.getByText('Sign-in resets on reload')).toBeVisible()
  await page.reload()
  await expect(toggle).toBeVisible()
  expect(
    await page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage })),
  ).not.toContain('test-token')
})

test('workspace titles update without changing context IDs or Kubernetes request namespaces', async ({
  page,
}) => {
  const { state, routes } = accessFixture()
  state.authenticated = true
  state.contexts = [
    { ...reader, workspace_title: 'Revenue' },
    { ...editor, workspace_title: 'Revenue' },
    { ...other, workspace_title: 'Revenue' },
  ]
  await routes(page)
  await page.goto('/ui/data/tables')
  await expect(page).toHaveTitle('Prokrust')
  await chooser(page).click()
  const menu = page.getByRole('listbox')
  await expect(menu.getByRole('option', { name: 'Revenue (team-a)', exact: true })).toBeVisible()
  await expect(menu.getByRole('option', { name: 'Revenue (team-b)', exact: true })).toBeVisible()
  const rpc = page.waitForRequest((r) => r.url().endsWith('/ListTables'))
  await menu
    .getByRole('option', { name: 'Revenue (team-a) / editor · Research editor', exact: true })
    .click()
  const request = await rpc
  expect(request.headers()['x-prokrust-context']).toBe(editor.id)
  expect(request.postDataJSON().namespace).toBe(editor.namespace)
  await expect(page.locator('.workspace-title')).toHaveText('Revenue (team-a)')
  await expect(page).toHaveTitle('Revenue (team-a) · Prokrust')
  await expect(chooser(page).locator('.context-value-name')).toHaveText('Research editor')
  await expect(chooser(page).locator('.context-value-namespace')).toHaveText('Revenue (team-a)')
  for (const entry of state.contexts)
    if (entry.namespace === editor.namespace) entry.workspace_title = 'TheLook Ecommerce'
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(page.locator('.workspace-title')).toHaveText('TheLook Ecommerce')
  await expect(page).toHaveTitle('TheLook Ecommerce · Prokrust')
  expect(await page.evaluate(() => sessionStorage.getItem('prokrust.accessContext.v1'))).toBe(
    editor.id,
  )
  for (const entry of state.contexts) delete entry.workspace_title
  await page.reload()
  await expect(page.locator('.workspace-title')).toHaveText('team-a')
  await expect(page).toHaveTitle('team-a · Prokrust')
})
