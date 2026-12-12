import { test, expect } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

for (const viewport of [
  { width: 1440, height: 1000, name: 'desktop' },
  { width: 1024, height: 800, name: 'laptop' },
  { width: 390, height: 844, name: 'mobile' },
  { width: 720, height: 500, name: 'desktop-200-percent-effective-viewport' },
]) {
  test(`wide schema, scoped editing and reviewed changes remain usable: ${viewport.name}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport)
    const mock = await mockApi(page)
    const table = mock.records.Table![0]!
    const names = [
      'order_id',
      ...Array.from(
        { length: 23 },
        (_, i) => 'customer_measure_' + (i + 2) + '_' + 'source_mapping_'.repeat(7),
      ),
    ]
    table.spec.columns = names.map((name, i) => ({
      name,
      physicalType: i ? 'Utf8' : 'Int64',
      semanticType: i ? 'Categorical' : 'Id',
      feature: i > 0,
    }))
    table.spec.ingestion = {
      contractVersion: 'prokrust.ingestion/v1',
      columns: names.map((name) => ({ name, source: { name } })),
      maxParallelWorkers: 4,
    }
    await signIn(page)
    await page.getByRole('button', { name: 'orders', exact: true }).click()
    await page.getByRole('button', { name: 'Definition', exact: true }).click()
    const editor = page.getByRole('region', { name: 'Table columns editor' })
    const search = editor.getByLabel('Find definition column', { exact: true })
    await expect(editor.getByLabel('Column 24 name', { exact: true })).toHaveValue(names[23]!)
    await search.fill('customer_measure_24_')
    await expect(editor.getByRole('textbox', { name: /^Column \d+ name$/ })).toHaveCount(1)
    await editor.getByRole('checkbox', { name: 'Column 24 feature', exact: true }).uncheck()
    await search.fill('')
    await expect(editor.getByRole('textbox', { name: /^Column \d+ name$/ })).toHaveCount(24)
    await editor.getByRole('button', { name: 'Add column', exact: true }).click()
    await expect(editor.getByLabel('Column 25 name', { exact: true })).toBeVisible()
    await editor.getByRole('button', { name: 'Remove column 25', exact: true }).click()
    await expect(editor.getByLabel('Column 25 name', { exact: true })).toHaveCount(0)
    const boxes = await editor.locator('[data-column-index="0"] > .field').evaluateAll((fields) =>
      fields.map((el) => {
        const r = el.getBoundingClientRect()
        return { x: r.x, y: r.y, right: r.right, width: r.width }
      }),
    )
    expect(boxes.length).toBeGreaterThan(2)
    expect(boxes.every((box) => box.width >= 35)).toBe(true)
    for (let i = 0; i < boxes.length; i++)
      for (const other of boxes.slice(i + 1)) {
        const box = boxes[i]!
        if (Math.abs(box.y - other.y) < 3)
          expect(box.right <= other.x + 1 || other.right <= box.x + 1).toBe(true)
      }
    await page.getByText('Conversions and source mappings', { exact: true }).click()
    await expect(page.getByText('Edit Conversions', { exact: true })).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(
      true,
    )
    await page.screenshot({
      path: test.info().outputPath('table-workspace-' + viewport.name + '.png'),
      animations: 'disabled',
    })
    await page.getByRole('button', { name: 'Review Table changes', exact: true }).click()
    const review = page.getByRole('dialog', { name: 'Review changes', exact: true })
    await expect(review.getByRole('button', { name: 'Save changes', exact: true })).toBeVisible()
    await review.getByRole('button', { name: 'Save changes', exact: true }).click()
    await expect
      .poll(() => mock.calls.filter((call) => call.method === 'UpdateTable').length)
      .toBe(1)
    const saved = mock.calls.find((call) => call.method === 'UpdateTable')!.body.spec
    expect(saved.columns.map((col: { name: string }) => col.name)).toEqual(names)
    expect(saved.columns[23].feature).toBe(false)
    expect(saved.primaryKey).toBe('order_id')
    expect(saved.ingestion).toEqual(table.spec.ingestion)
  })
}
