import { test, expect, type Locator, type Page } from '@playwright/test'
import { mockApi } from './mock-api'

type Theme = 'light' | 'dark' | 'system'

const appearance = (page: Page) => page.getByRole('combobox', { name: 'Appearance', exact: true })

async function expectTheme(page: Page, preference: Theme, dark: boolean) {
  expect(await page.evaluate(() => localStorage.getItem('prokrust.theme') || 'system')).toBe(
    preference,
  )
  const root = page.locator('html')
  if (dark) await expect(root).toHaveClass(/\bdark\b/)
  else await expect(root).not.toHaveClass(/\bdark\b/)
  await expect(root).toHaveCSS('color-scheme', dark ? 'dark' : 'light')
  if (dark) await expect(root).toHaveCSS('background-color', 'rgb(10, 10, 11)')
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute(
    'content',
    dark ? '#0a0a0b' : '#627e0d',
  )
}

async function expectReadableSurface(surface: Locator, dark: boolean) {
  await expect(surface).toBeVisible()
  const { background, opacity, contrast } = await surface.evaluate((node) => {
    const style = getComputedStyle(node)
    const canvas = document.createElement('canvas')
    canvas.width = 1
    canvas.height = 1
    const pixel = canvas.getContext('2d', { willReadFrequently: true })!
    function measure(color: string) {
      pixel.clearRect(0, 0, 1, 1)
      pixel.fillStyle = color
      pixel.fillRect(0, 0, 1, 1)
      const [red, green, blue, alpha] = pixel.getImageData(0, 0, 1, 1).data
      const [r, g, b] = [red!, green!, blue!].map((channel) => {
        const value = channel / 255
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
      })
      return { luminance: 0.2126 * r! + 0.7152 * g! + 0.0722 * b!, alpha }
    }
    const foreground = measure(style.color).luminance
    const background = measure(style.backgroundColor)
    return {
      background: background.luminance,
      opacity: background.alpha,
      contrast:
        (Math.max(foreground, background.luminance) + 0.05) /
        (Math.min(foreground, background.luminance) + 0.05),
    }
  })
  expect(opacity).toBe(255)
  if (dark) expect(background).toBeLessThan(0.16)
  else expect(background).toBeGreaterThan(0.72)
  expect(contrast).toBeGreaterThanOrEqual(4.5)
}

async function restoreWorkspace(page: Page) {
  const mock = await mockApi(page, (_headers, namespace) => namespace === 'team-a')
  await page.route('**/auth/providers', (route) => route.fulfill({ json: { providers: [] } }))
  await page.route('**/auth/session', (route) => route.fulfill({ json: { namespace: 'team-a' } }))
  return mock
}

test('appearance follows the system by default and persists explicit choices across reloads', async ({
  page,
}) => {
  await mockApi(page)
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.goto('/ui/')
  const signIn = page.locator('.connect-form')
  await expect(signIn.getByRole('heading', { name: 'Open your workspace' })).toBeVisible()
  await expectTheme(page, 'system', true)
  await expectReadableSurface(signIn, true)
  await signIn.getByRole('button', { name: 'Help: Namespace', exact: true }).hover()
  await expectReadableSurface(page.getByRole('tooltip'), true)

  await restoreWorkspace(page)
  await page.goto('/ui/settings/browser')
  await expect(appearance(page)).toHaveValue('system')
  await page.emulateMedia({ colorScheme: 'light' })
  await expectTheme(page, 'system', false)
  await page.emulateMedia({ colorScheme: 'dark' })
  await expectTheme(page, 'system', true)

  await appearance(page).selectOption('light')
  await expectTheme(page, 'light', false)
  await page.reload()
  await expectTheme(page, 'light', false)
  expect(await page.evaluate(() => localStorage.getItem('prokrust.theme'))).toBe('light')

  await page.emulateMedia({ colorScheme: 'light' })
  await appearance(page).selectOption('dark')
  await expectTheme(page, 'dark', true)
  await page.reload()
  await expectTheme(page, 'dark', true)
  expect(await page.evaluate(() => localStorage.getItem('prokrust.theme'))).toBe('dark')

  await appearance(page).selectOption('system')
  await expectTheme(page, 'system', false)
  await page.reload()
  await expectTheme(page, 'system', false)
  await page.emulateMedia({ colorScheme: 'dark' })
  await expectTheme(page, 'system', true)

  await page.getByRole('link', { name: 'Queries', exact: true }).click()
  await expectTheme(page, 'system', true)
})

test('Workspace controls follow each section accent', async ({ page }) => {
  await restoreWorkspace(page)
  await page.goto('/ui/data/tables')
  const menu = page.getByRole('navigation', { name: 'Workspace navigation' })
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme })
    for (const name of ['Create Table', 'Tables', 'Add graph']) {
      const action = page.getByRole('button', { name, exact: true })
      await expect(action).toHaveCSS('background-color', 'rgb(0, 125, 166)')
      await expect(action).toHaveCSS('color', 'rgb(255, 255, 255)')
    }
    const activity = menu.getByRole('link', { name: 'Activity', exact: true })
    await activity.click()
    const selected = page
      .getByRole('group', { name: 'Activity state' })
      .locator('[aria-pressed="true"]')
    await expect(selected).toHaveCSS('background-color', 'rgb(211, 69, 22)')
    await expect(selected).toHaveCSS('color', 'rgb(255, 255, 255)')
    await expect(activity).toHaveCSS(
      'color',
      colorScheme === 'dark' ? 'rgb(255, 171, 136)' : 'rgb(165, 53, 16)',
    )
    const settings = menu.getByRole('link', { name: 'Settings', exact: true })
    await settings.click()
    const dark = colorScheme === 'dark'
    const graphite = dark ? 'rgb(161, 161, 170)' : 'rgb(82, 82, 91)'
    const scope = page.locator('.settings-scopes a[aria-current]')
    for (const selection of [settings, scope]) {
      await expect(selection).toHaveCSS(
        'background-color',
        dark ? 'rgb(63, 63, 70)' : 'rgb(228, 228, 231)',
      )
      await expect(selection).toHaveCSS('color', dark ? 'rgb(255, 255, 255)' : graphite)
    }
    await expect(settings.locator('svg')).toHaveCSS('color', graphite)
    await expect(page.locator('.settings-shell')).toHaveCSS('accent-color', graphite)
    await expect(page.locator('.settings-tabs [aria-selected="true"]')).toHaveCSS(
      'border-bottom-color',
      graphite,
    )
    await menu.getByRole('link', { name: 'Queries', exact: true }).click()
    await expect(page.getByRole('button', { name: 'New query' })).toHaveCSS(
      'background-color',
      'rgb(98, 126, 13)',
    )
    await menu.getByRole('link', { name: 'Data', exact: true }).click()
  }
})

const workspaceSurfaces = [
  {
    title: 'Connection inventory',
    path: '/data/connections',
    locate: (page: Page) => [page.locator('.connection-inventory')],
  },
  {
    title: 'Query inventory',
    path: '/queries',
    locate: (page: Page) => [page.locator('.resource-list')],
  },
  {
    title: 'Artifact storage settings',
    path: '/settings/workspace/storage',
    locate: (page: Page) => [page.getByRole('tabpanel', { name: 'Artifact storage', exact: true })],
  },
  {
    title: 'Installed connectors',
    path: '/settings/installation/connectors',
    locate: (page: Page) => [
      page.getByRole('region', { name: 'Installed connector providers', exact: true }),
    ],
  },
  {
    title: 'Table explorer',
    path: '/data/tables/orders?uid=orders-uid',
    locate: (page: Page) => [page.getByRole('region', { name: /^Columns\b/ })],
  },
  {
    title: 'Graph canvas',
    path: '/data/graphs/commerce?uid=commerce-uid',
    async locate(page: Page) {
      const steps = page.getByRole('navigation', { name: 'Graph editing steps' })
      await steps.getByRole('button', { name: 'Relationships', exact: true }).click()
      const canvas = page.getByRole('region', { name: 'Relationship diagram' })
      return [canvas, canvas.getByRole('region', { name: 'Table orders', exact: true })]
    },
  },
  {
    title: 'Training diagnostics',
    path: '/queries/existing-query/runs/run/existing-run?queryUid=existing-query-uid&uid=existing-run-uid',
    locate: (page: Page) => [page.locator('.training-diagnostics-page .summary')],
  },
  {
    title: 'Activity queue',
    path: '/activity',
    locate: (page: Page) => [
      page.getByRole('region', { name: 'Activity queue' }).locator('.activity-table'),
    ],
  },
]

for (const { title, path, locate } of workspaceSurfaces) {
  test(`${title} keeps readable surfaces in light and dark mode`, async ({ page }) => {
    await restoreWorkspace(page)
    await page.emulateMedia({ colorScheme: 'light' })
    await page.goto('/ui' + path)
    const surfaces = await locate(page)
    await expectTheme(page, 'system', false)
    for (const surface of surfaces) await expectReadableSurface(surface, false)
    await page.emulateMedia({ colorScheme: 'dark' })
    await expectTheme(page, 'system', true)
    for (const surface of surfaces) await expectReadableSurface(surface, true)
  })
}

test('resource inventory loads an empty continuation page and combines name and phase filters', async ({
  page,
}) => {
  const mock = await restoreWorkspace(page)
  await page.route('**/ListPredictionQueries', (route) =>
    route.fulfill({
      json: route.request().postDataJSON().pageToken
        ? { resources: mock.records.PredictionQuery }
        : { resources: [], nextPageToken: 'next' },
    }),
  )
  await page.goto('/ui/queries')
  const inventory = page.locator('.resource-list')
  await inventory.getByRole('button', { name: 'Load more', exact: true }).click()
  const query = inventory.getByRole('button', { name: 'existing-query', exact: true })
  await expect(query).toBeVisible()
  await inventory.getByRole('textbox', { name: 'Search saved queries' }).fill('missing-query')
  await expect(query).toHaveCount(0)
  await expect(inventory.getByText('No matching saved queries')).toBeVisible()
  await inventory.getByRole('button', { name: 'Clear filters' }).click()
  await expect(query).toBeVisible()
  await inventory.getByRole('combobox', { name: 'Saved queries status' }).click()
  await page.getByRole('listbox').getByRole('option', { name: 'Ready', exact: true }).click()
  await inventory.getByRole('textbox', { name: 'Search saved queries' }).fill('existing')
  await expect(query).toBeVisible()
  await expect(inventory.locator('.list-footer')).toContainText('1 of 1 loaded')
})

test('signed-out SSO and token forms use mossy green in both themes', async ({ page }) => {
  await mockApi(page)
  await page.route('**/auth/providers', (route) =>
    route.fulfill({ json: { providers: [{ id: 'sso', login_url: '/auth/login/sso' }] } }),
  )
  await page.route('**/auth/session', (route) => route.fulfill({ status: 401 }))
  await page.goto('/ui/')
  await page.getByRole('button', { name: 'Use a service account token' }).click()
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme })
    for (const name of ['Sign in with SSO', 'Open workspace →']) {
      const button = page.getByRole('button', { name })
      await expect(button).toHaveCSS('background-color', 'rgb(98, 126, 13)')
      await expect(button).toHaveCSS('color', 'rgb(255, 255, 255)')
      await button.hover()
      await expect(button).toHaveCSS('background-color', 'rgb(83, 107, 11)')
      await page.mouse.move(0, 0)
    }
    const namespace = page.getByLabel('Namespace', { exact: true })
    await namespace.focus()
    await expect(namespace).toHaveCSS(
      'border-top-color',
      colorScheme === 'dark' ? 'rgb(191, 216, 122)' : 'rgb(98, 126, 13)',
    )
  }
})
