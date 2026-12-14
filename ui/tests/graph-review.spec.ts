import { test, expect } from '@playwright/test'
import { mockApi, resource, signIn } from './mock-api'

for (const width of [1440, 390]) {
  test(`Graph review keeps seven long Table names and nine individual relationships readable at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 900 })
    const api = await mockApi(page)
    const names = [
      'distribution_centers',
      'events',
      'inventory_items',
      'order_items',
      'orders',
      'products',
      'users',
    ]
    api.records.Table = names.map((name) =>
      resource(`thelook-ecommerce-${name.replaceAll('_', '-')}-long-resource-name`, {
        source: {
          connectionRef: {
            apiVersion: 'google.sources.prokrust.ai/v1beta1',
            kind: 'BigQueryConnection',
            name: 'thelook',
          },
          selector: {
            schemaVersion: 'v1',
            config: { kind: 'table', dataset: 'thelook_ecommerce', table: name },
          },
        },
        primaryKey: 'id',
        columns: ['id', 'product_id', 'user_id'].map((name) => ({
          name,
          semanticType: 'Id',
          physicalType: 'Int64',
          feature: false,
        })),
        featureTimePolicy: 'Static',
      }),
    )
    const tables = Object.fromEntries(
      names.map((name, i) => [name, { tableRef: { name: api.records.Table[i]!.name } }]),
    )
    const relations = Array.from({ length: 9 }, (_, i) => ({
      name: `relationship-${i + 1}-long-descriptive-name`,
      source: { table: names[i % 7], column: i < 7 ? 'product_id' : 'user_id' },
      destination: { table: 'products', column: 'id' },
      missingDestination: i === 8 ? 'Warning' : 'Error',
    }))
    api.records.Graph = [resource('thelook-ecommerce', { tables, relations })]
    await signIn(page)
    if (width === 1440) {
      await page.getByRole('button', { name: 'Graphs', exact: true }).click()
      await page.getByRole('button', { name: 'Create Graph', exact: true }).click()
      await page.getByLabel('Graph name', { exact: true }).fill('thelook-review-draft')
      const picker = page.getByRole('combobox', { name: 'Tables in this graph', exact: true })
      await expect(picker).toBeEnabled()
      await picker.focus()
      await page.keyboard.press('Space')
      for (const name of names) await page.getByRole('option', { name, exact: true }).click()
      await picker.press('Escape')
      await page.getByLabel('Graph name', { exact: true }).click()
      await page.getByRole('button', { name: 'Continue to relationships', exact: true }).click()
      for (const relation of relations) {
        await page.getByRole('button', { name: 'Add relationship', exact: true }).last().click()
        for (const [label, value] of [
          ['Source table', relation.source.table!],
          ['Source column', relation.source.column + ' · Int64 · Id'],
          ['Destination table', relation.destination.table],
        ] as const) {
          const combo = page.getByRole('combobox', { name: label, exact: true })
          await combo.click()
          const list = page.locator('[id="' + (await combo.getAttribute('aria-controls')) + '"]')
          await list.getByRole('option', { name: value, exact: true }).click()
        }
        await page.getByRole('button', { name: 'Add link', exact: true }).click()
      }
    } else {
      await page.getByRole('button', { name: 'Menu', exact: true }).click()
      await page.getByRole('link', { name: 'Graphs', exact: true }).click()
      await page.getByRole('button', { name: 'thelook-ecommerce', exact: true }).click()
    }
    await page.getByRole('button', { name: 'Review graph', exact: true }).click()
    const review = page.getByRole('region', { name: 'Graph definition review', exact: true })
    await expect(
      review.getByRole('heading', { name: 'Selected tables (7)', exact: true }),
    ).toBeVisible()
    await expect(
      review.getByRole('heading', { name: 'Relationships (9)', exact: true }),
    ).toBeVisible()
    const cards = review
      .getByRole('region', { name: 'Relationships review', exact: true })
      .getByRole('listitem')
    await expect(cards).toHaveCount(9)
    await expect(cards.first()).toContainText('distribution_centers.product_id')
    if (width === 390)
      await expect(cards.last()).toContainText('Unmatched-key policy: Continue with warning')
    else await expect(review.getByText('Unchanged', { exact: true })).toHaveCount(0)
    await expect(cards.first()).toContainText('Unmatched-key policy: Fail snapshot')
    await expect(review.getByRole('columnheader')).toHaveCount(0)
    await expect(review.locator('textarea')).toHaveCount(0)
    for (const record of api.records.Table)
      await expect(review.getByText(record.name, { exact: true })).toBeVisible()
    const bounds = await review.evaluate((el) => {
      const nodes = [el, ...el.querySelectorAll('li, .endpoints, .row-heading')]
      return nodes.map((e) => {
        const b = e.getBoundingClientRect()
        return {
          left: b.left,
          right: b.right,
          width: b.width,
          scroll: e.scrollWidth,
          client: e.clientWidth,
        }
      })
    })
    for (const b of bounds) {
      expect(b.left).toBeGreaterThanOrEqual(0)
      expect(b.right).toBeLessThanOrEqual(width + 1)
      expect(b.scroll).toBeLessThanOrEqual(b.client + 1)
    }
    await page.screenshot({
      path: `test-results/review-${width}.png`,
      fullPage: true,
    })
    if (width === 390) {
      await page.getByRole('button', { name: 'Back to relationships', exact: true }).click()
      await page
        .getByRole('listitem', {
          name: 'distribution_centers.product_id → products.id',
          exact: true,
        })
        .click()
      const policy = page.getByRole('combobox', { name: 'Unmatched keys', exact: true })
      await policy.click()
      await page.getByRole('option', { name: 'Continue with warning', exact: true }).click()
      await page.getByRole('button', { name: 'Review graph', exact: true }).click()
      await expect(cards.first()).toContainText('Changed')
      await expect(cards.first()).toContainText(
        'Previously: distribution_centers.product_id → products.id',
      )
      await expect(cards.first()).toContainText('Unmatched-key policy: Continue with warning')
      await expect(cards.first()).toContainText('Unmatched-key policy: Fail snapshot')
    }
    expect(api.calls.filter((c) => /^(Create|Update)/.test(c.method))).toHaveLength(0)
  })
}
