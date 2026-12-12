import { expect, test } from '@playwright/test'
import { mockApi, signIn } from './mock-api'

const eventTime = 'created_at'
const profileService = '**/prokrust.profile.v1.TableProfileService/'
const minimum = '2019-01-01T00:00:00.000000001Z'
const maximum = '2026-11-22T20:11:00.999999999Z'
const scalar = (value: string) => ({ type: { kind: 'TYPE_KIND_TIMESTAMP_NANOS_UTC' }, value })
const timeMetric = { kind: 'METRIC_KIND_MIN_MAX', column: eventTime }
const futureMetric = { kind: 'METRIC_KIND_FUTURE_COUNT', column: eventTime }

for (const [mode, code] of [
  ['Metadata', 'METADATA'],
  ['Sample', 'SAMPLE'],
  ['Full scan', 'FULL_SCAN'],
] as const) {
  test(`${mode} requests appropriate event-time metrics and displays the retained evidence`, async ({
    page,
  }) => {
    const mock = await mockApi(page)
    const table = mock.records.Table![0]!
    table.spec.eventTime = eventTime
    table.spec.featureTimePolicy = 'RowEventTime'
    table.spec.columns.push({
      name: eventTime,
      semanticType: 'Timestamp',
      physicalType: 'TimestampNanosecondUtc',
    })
    const requests: unknown[][] = []
    await page.route(profileService + 'StartTableProfile', (route) => {
      const body = route.request().postDataJSON()
      expect(body.mode).toBe('PROFILE_MODE_' + code)
      expect(body.definition.eventTimeColumn).toBe(eventTime)
      if (code === 'FULL_SCAN')
        expect(body.budget).toMatchObject({
          maxSourceBytes: '1000000000',
          maxStagedBytes: '300000000',
        })
      requests.push(body.metrics)
      return route.fulfill({
        json: { profileUid: 'profile-uid', idempotencyExpiresAt: '2026-12-01T00:00:00Z' },
      })
    })
    await page.route(profileService + 'GetTableProfile', (route) =>
      route.fulfill({
        json: {
          state: 'PROFILE_STATE_SUCCEEDED',
          profile: {
            definitionDigest: table.status.semanticDigest,
            mode: 'PROFILE_MODE_' + code,
            completeSourceCoverage: mode === 'Full scan',
            metrics:
              mode === 'Metadata'
                ? []
                : [
                    futureMetric,
                    {
                      ...timeMetric,
                      basis: 'METRIC_BASIS_EXACT_SCANNED',
                      minimum: scalar(minimum),
                      maximum: scalar(maximum),
                    },
                  ],
          },
        },
      }),
    )
    await signIn(page)
    await page.getByRole('button', { name: 'Tables', exact: true }).click()
    await page.getByRole('button', { name: 'orders', exact: true }).click()
    await page.getByRole('button', { name: 'Source profile', exact: true }).click()
    const form = page.getByRole('region', { name: 'Source profile', exact: true })
    await expect(form.getByText(/Choose Sample or Full scan/)).toBeVisible()
    if (mode !== 'Metadata') {
      await form.getByRole('combobox', { name: 'Profile mode' }).click()
      await page.getByRole('option', { name: mode, exact: true }).click()
    }
    if (mode === 'Full scan') {
      await form.getByLabel('Source byte limit').fill('1 gigabyte')
      await form.getByLabel('Staged byte limit').fill('300 megabytes')
      await form.getByRole('checkbox').check()
    }
    await form.getByRole('button', { name: 'Start profile' }).click()
    const range = form.getByRole('region', { name: 'Observed event-time range' })
    if (mode === 'Metadata') {
      await expect(range).toContainText('did not measure')
      expect(requests).toEqual([[]])
    } else {
      await expect(range.locator('time').first()).toHaveAttribute('datetime', minimum)
      await expect(range.locator('time').last()).toHaveAttribute('datetime', maximum)
      await expect(range.locator('time strong')).toHaveText(['Jan 1, 2019', 'Nov 22, 2026'])
      await expect(range.locator('time span')).toHaveText([
        '00:00:00.000000001',
        '20:11:00.999999999',
      ])
      await expect(range).toContainText(
        mode === 'Sample' ? 'Inspected sample rows' : 'All rows in the pinned source view',
      )
      expect(requests).toEqual([[{ kind: 'METRIC_KIND_ROW_COUNT' }, timeMetric, futureMetric]])
    }
  })
}

test('a retained range without usable event times has no date endpoints', async ({ page }) => {
  await mockApi(page)
  await page.route(profileService + 'GetTableProfile', (route) =>
    route.fulfill({
      json: {
        state: 'PROFILE_STATE_SUCCEEDED',
        profile: {
          metrics: [{ ...timeMetric, basis: 'METRIC_BASIS_EXACT_SCANNED' }, futureMetric],
        },
      },
    }),
  )
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'Source profile', exact: true }).click()
  const form = page.getByRole('region', { name: 'Source profile', exact: true })
  await form.getByRole('textbox', { name: 'Profile UID' }).fill('profile-uid')
  await form.getByRole('button', { name: 'Open profile' }).click()
  const range = form.getByRole('region', { name: 'Observed event-time range' })
  await expect(range).toContainText('No event-time values were measured')
  await expect(range.locator('time')).toHaveCount(0)
})
