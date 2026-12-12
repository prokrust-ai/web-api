import { test, expect } from '@playwright/test'
import { mockApi, signIn, resource } from './mock-api'
async function open(page: Parameters<typeof mockApi>[0]) {
  const mock = await mockApi(page)
  Object.assign(mock.records.Table![0]!.spec, {
    ingestion: {
      contractVersion: 'prokrust.ingestion/v1',
      readOptions: { compression: 'Auto' },
      columns: [{ name: 'order_id', source: { name: 'order_id' } }],
    },
    futureSetting: { keep: ['exact', 1] },
  })
  mock.records.Table![0]!.spec.columns.push({
    name: 'at',
    physicalType: 'TimestampNanosecondUtc',
    semanticType: 'Timestamp',
    feature: false,
  })
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Definition', exact: true }).click()
  return mock
}
test('correct time policy with complete spec preservation and original UID/version', async ({
  page,
}) => {
  const mock = await open(page)
  await page.getByRole('combobox', { name: 'Definition feature time policy', exact: true }).click()
  await page.getByRole('option', { name: 'RowEventTime', exact: true }).click()
  await expect(
    page.getByRole('button', { name: 'Review Table changes', exact: true }),
  ).toBeDisabled()
  await page.getByRole('combobox', { name: 'Definition event-time column', exact: true }).click()
  await page.getByRole('option', { name: 'at', exact: true }).click()
  await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
  const review = page.getByRole('dialog', { name: 'Review changes', exact: true })
  await expect(review).toContainText(/Feature time policy|featureTimePolicy/)
  await review.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'UpdateTable').length).toBe(1)
  const saved = mock.calls.find((c) => c.method === 'UpdateTable')!.body
  expect(saved.uid).toBe('orders-uid')
  expect(saved.resourceVersion).toBe('1')
  expect(saved.spec.futureSetting).toEqual({ keep: ['exact', 1] })
  expect(saved.spec.ingestion).toEqual(mock.records.Table![0]!.spec.ingestion)
  expect(saved.spec.featureTimePolicy).toBe('RowEventTime')
  expect(saved.spec.eventTime).toBe('at')
  expect(mock.calls.some((c) => /CreateTableSnapshot|CreateTrainingRun/.test(c.method))).toBe(false)
})
test('configure multicategorical source and candidate availability without losing existing fields', async ({
  page,
}) => {
  const mock = await open(page)
  await page.getByRole('button', { name: 'Add column', exact: true }).click()
  await page.getByRole('textbox', { name: 'Column 4 name', exact: true }).fill('tags')
  await page.getByRole('combobox', { name: 'Column 4 physical type', exact: true }).click()
  await page.getByRole('option', { name: 'ListUtf8', exact: true }).click()
  await page.getByRole('combobox', { name: 'Column 4 semantic role', exact: true }).click()
  await page.getByRole('option', { name: 'Multicategorical', exact: true }).click()
  await page.getByRole('textbox', { name: 'Column 4 source delimiter', exact: true }).fill(',')
  await page
    .getByRole('combobox', { name: 'Definition candidate end-time column', exact: true })
    .click()
  await page.getByRole('option', { name: 'at', exact: true }).click()
  await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
  await page
    .getByRole('dialog', { name: 'Review changes', exact: true })
    .getByRole('button', { name: 'Save changes', exact: true })
    .click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'UpdateTable').length).toBe(1)
  const saved = mock.calls.find((c) => c.method === 'UpdateTable')!.body.spec
  expect(saved.candidateEndTime).toBe('at')
  expect(saved.columns[3]).toEqual({
    name: 'tags',
    physicalType: 'ListUtf8',
    semanticType: 'Multicategorical',
    feature: false,
    multicategoricalDelimiter: ',',
  })
  expect(saved.futureSetting).toEqual({ keep: ['exact', 1] })
  expect(saved.ingestion).toEqual(mock.records.Table![0]!.spec.ingestion)
})
test('conflict and replacement preserve draft and frozen identity, cancel sends no update', async ({
  page,
}) => {
  const mock = await open(page)
  const editor = page.getByRole('textbox', { name: 'Column 2 name', exact: true })
  await editor.fill('draft_amount')
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateTable', (route) =>
    route.fulfill({
      status: 409,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'aborted', message: 'Resource version conflict' }),
    }),
  )
  await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
  const review = page.getByRole('dialog', { name: 'Review changes', exact: true })
  await review.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect(review.getByRole('alert')).toContainText(
    /updating too quickly|Resource version conflict/,
  )
  await review.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(editor).toHaveValue('draft_amount')
  mock.records.Table![0]!.uid = 'replacement'
  mock.records.Table![0]!.resourceVersion = '99'
  await page.getByRole('button', { name: 'Compare latest Table', exact: true }).click()
  await expect(page.getByRole('alert').filter({ hasText: 'Table was replaced' })).toBeVisible()
  await expect(editor).toHaveValue('draft_amount')
  await page.getByRole('button', { name: 'Discard Table draft', exact: true }).click()
  expect(mock.calls.some((c) => c.method === 'CreateTable')).toBe(false)
})
test('shared health suppresses stale conditions and shows fresh diagnostic path', async ({
  page,
}) => {
  const mock = await mockApi(page)
  mock.records.Table![0]!.status = {
    observedGeneration: 0,
    conditions: [
      {
        type: 'DependenciesReady',
        status: 'False',
        observedGeneration: 0,
        reason: 'DependencyUnavailable',
        message: 'Old missing store failure',
      },
    ],
    diagnostics: [{ severity: 'Error', code: 'Old', message: 'Old diagnostic' }],
  }
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  const health = page.getByRole('region', { name: 'Resource health', exact: true }).first()
  await expect(health).toContainText('Generation 1 is reconciling')
  await expect(health).not.toContainText('Old missing')
  mock.records.Table![0]!.status = {
    observedGeneration: 1,
    conditions: [
      {
        type: 'DependenciesReady',
        status: 'False',
        observedGeneration: 1,
        reason: 'DependencyUnavailable',
        message: 'ArtifactStore/default is absent',
      },
    ],
    diagnostics: [
      {
        severity: 'Error',
        code: 'DependencyUnavailable',
        path: 'artifactStoreRef',
        message: 'Review dependency configuration',
      },
    ],
  }
  await page.getByRole('button', { name: 'More table actions', exact: true }).click()
  await page.getByRole('button', { name: 'Refresh Table', exact: true }).click()
  await expect(health).toContainText('ArtifactStore/default is absent')
  await expect(health).toContainText('artifactStoreRef')
  await expect(health.getByRole('link', { name: /Review namespace setup/ })).toBeVisible()
})

test('forbidden Table update preserves complete local draft', async ({ page }) => {
  await open(page)
  const editor = page.getByRole('textbox', { name: 'Column 2 name', exact: true })
  await editor.fill('read_only_draft_amount')
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateTable', (route) =>
    route.fulfill({
      status: 403,
      contentType: 'application/json',
      body: JSON.stringify({
        code: 'permission_denied',
        message: 'Table update is forbidden for this identity',
      }),
    }),
  )
  await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
  const review = page.getByRole('dialog', { name: 'Review changes', exact: true })
  await review.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect(review.getByRole('alert')).toContainText('forbidden')
  await review.getByRole('button', { name: 'Keep editing', exact: true }).click()
  await expect(editor).toHaveValue('read_only_draft_amount')
})

test('same-RV key-order polls keep structured input caret and dirty drafts stable', async ({
  page,
}) => {
  await page.clock.install()
  const mock = await open(page)
  const editor = page.getByRole('textbox', { name: 'Column 2 name', exact: true })
  await expect(
    page.getByRole('region', { name: 'Table definition editor' }).locator('textarea'),
  ).toHaveCount(0)
  await editor.focus()
  await editor.evaluate((el: HTMLInputElement) => {
    el.setSelectionRange(1, 3)
    el.dataset.originalInput = 'kept'
  })
  const before = await editor.evaluate((el: HTMLInputElement) => ({
    start: el.selectionStart,
    end: el.selectionEnd,
    top: el.getBoundingClientRect().top,
  }))
  const reverse = (value: any): any =>
    Array.isArray(value)
      ? value.map(reverse)
      : value && typeof value === 'object'
        ? Object.fromEntries(
            Object.entries(value)
              .reverse()
              .map(([k, v]) => [k, reverse(v)]),
          )
        : value
  mock.records.Table![0]!.spec = reverse(mock.records.Table![0]!.spec)
  const initial = mock.calls.filter((c) => c.method === 'GetTable').length
  await page.clock.fastForward(10000)
  await expect
    .poll(() => mock.calls.filter((c) => c.method === 'GetTable').length)
    .toBe(initial + 1)
  await expect(editor).toHaveValue('amount')
  expect(
    await editor.evaluate((el: HTMLInputElement) => ({
      start: el.selectionStart,
      end: el.selectionEnd,
      top: el.getBoundingClientRect().top,
    })),
  ).toEqual(before)
  await expect(editor).toHaveAttribute('data-original-input', 'kept')
  await editor.fill('stable_dirty_amount')
  const count = mock.calls.filter((c) => c.method === 'GetTable').length
  await page.clock.fastForward(10000)
  expect(mock.calls.filter((c) => c.method === 'GetTable')).toHaveLength(count)
  await expect(editor).toHaveValue('stable_dirty_amount')
})

test('a clean poll completing after typing cannot move or hydrate the active editor', async ({
  page,
}) => {
  await page.clock.install()
  const mock = await open(page)
  let release!: () => void,
    pending = false
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetTable', async (route) => {
    const current = structuredClone(mock.records.Table![0]!)
    current.resourceVersion = '2'
    pending = true
    await new Promise<void>((resolve) => {
      release = resolve
    })
    await route.fulfill({ contentType: 'application/json', body: JSON.stringify(current) })
  })
  await page.clock.fastForward(10000)
  await expect.poll(() => pending).toBe(true)
  const editor = page.getByRole('textbox', { name: 'Column 2 name', exact: true })
  await editor.fill('typed_during_poll')
  await editor.evaluate((el: HTMLInputElement) => el.setSelectionRange(2, 5))
  const before = await editor.evaluate((el: HTMLInputElement) => ({
    start: el.selectionStart,
    end: el.selectionEnd,
    top: el.getBoundingClientRect().top,
  }))
  release()
  await page.waitForTimeout(100)
  await expect(editor).toHaveValue('typed_during_poll')
  expect(
    await editor.evaluate((el: HTMLInputElement) => ({
      start: el.selectionStart,
      end: el.selectionEnd,
      top: el.getBoundingClientRect().top,
    })),
  ).toEqual(before)
  await expect(
    page.getByText('A newer resource version is available.', { exact: false }),
  ).toHaveCount(0)
})

test('structured source and conversion edits preserve every untouched setting', async ({
  page,
}) => {
  const mock = await open(page)
  const original = structuredClone(mock.records.Table![0]!.spec)
  const source = page.getByRole('region', { name: 'Table source', exact: true })
  await source.getByText('Enter source manually', { exact: true }).click()
  const sourceTable = source.getByRole('textbox', { name: 'Table', exact: true })
  await expect(sourceTable).toHaveValue(original.source.selector.config.table)
  await sourceTable.fill('changed_orders')
  await page.getByText('Conversions and source mappings', { exact: true }).click()
  await page.getByText('Edit Conversions', { exact: true }).click()
  await page.getByRole('checkbox', { name: /^Set spec Conversions Max Parallel Workers$/i }).check()
  const workers = page.getByRole('spinbutton', {
    name: /^spec Conversions Max Parallel Workers$/i,
    exact: true,
  })
  await workers.fill('3')
  await workers.press('Tab')
  await page.getByRole('checkbox', { name: 'Column 2 feature', exact: true }).uncheck()
  await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
  const review = page.getByRole('dialog', { name: 'Review changes', exact: true })
  await review.getByRole('button', { name: 'Save changes', exact: true }).click()
  await expect.poll(() => mock.calls.filter((c) => c.method === 'UpdateTable').length).toBe(1)
  const saved = mock.calls.find((c) => c.method === 'UpdateTable')!.body
  expect(saved).toMatchObject({ uid: 'orders-uid', resourceVersion: '1' })
  expect(saved.spec).toEqual({
    ...original,
    source: {
      ...original.source,
      selector: {
        ...original.source.selector,
        config: { ...original.source.selector.config, table: 'changed_orders' },
      },
    },
    ingestion: { ...original.ingestion, maxParallelWorkers: 3 },
    columns: original.columns.map((column: Record<string, unknown>) =>
      column.name === 'amount' ? { ...column, feature: false } : column,
    ),
  })
})
