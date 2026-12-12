import { expect, test } from '@playwright/test'
import { choose, mockApi, navigate, signIn } from './mock-api'

test('request and limit checkboxes align with their quantity fields in a narrow execution card', async ({
  page,
}) => {
  // A desktop viewport puts Execution in the narrow side column of the preparation dialog.
  await page.setViewportSize({ width: 1280, height: 900 })
  await mockApi(page)
  await signIn(page)
  await navigate(page, '/train?create=1')
  await choose(page, 'Query', 'existing-query')
  await page.getByRole('button', { name: 'Prepare training data', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Prepare training data' })
  await dialog.getByText('Execution defaults', { exact: true }).click()
  const budget = dialog.getByRole('region', { name: 'Default table build resources (optional)' })
  const budgetBox = await budget.boundingBox()
  expect(budgetBox!.width).toBeLessThan(440)
  const checkboxes = []
  for (const resource of ['CPU', 'Memory']) {
    for (const field of ['request', 'limit']) {
      const checkbox = budget.getByRole('checkbox', {
        name: new RegExp('Set ' + resource + ' ' + field + '$'),
      })
      await checkbox.check()
      const quantity = budget.getByRole('textbox', {
        name: new RegExp(resource + ' ' + field + '$'),
      })
      const box = (await checkbox.boundingBox())!
      const input = (await quantity.boundingBox())!
      const caption = (await checkbox.locator('+ span').boundingBox())!
      expect(box.width).toBeLessThanOrEqual(22)
      expect(Math.abs(box.x - input.x)).toBeLessThan(2)
      expect(caption.x - box.x - box.width).toBeGreaterThan(0)
      expect(caption.x - box.x - box.width).toBeLessThanOrEqual(12)
      expect(Math.abs(caption.y + caption.height / 2 - (box.y + box.height / 2))).toBeLessThan(2)
      expect(input.width).toBeGreaterThan(100)
      checkboxes.push(box)
    }
  }
  expect(
    Math.max(...checkboxes.map((box) => box.x)) - Math.min(...checkboxes.map((box) => box.x)),
  ).toBeLessThan(2)
})
