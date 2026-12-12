import { expect, test, type Page } from '@playwright/test'
import { resource } from './mock-api'
import { readFileSync } from 'node:fs'
import type { Schema } from '../src/config-schemas'

// Registry files from the released BigQuery 1.3.0-rc.1 and other connector 1.2.0-rc.1 charts.
function publishedSchema(provider: string): Schema {
  return JSON.parse(
    readFileSync(
      new URL(`./fixtures/connection-schemas/${provider}.json`, import.meta.url),
      'utf8',
    ),
  )
}
function fieldLabel(key: string) {
  return key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/^./, (c) => c.toUpperCase())
}
async function openForm(page: Page, provider: string, schema: Schema) {
  const type = { apiVersion: 'test.sources.prokrust.ai/v1', kind: provider + 'Connection' }
  const writes: unknown[] = []
  let saved: ReturnType<typeof resource> | undefined
  await page.route('**/auth/providers', (r) => r.fulfill({ json: { providers: [] } }))
  await page.route('**/auth/session', (r) => r.fulfill({ json: { namespace: 'tenant' } }))
  await page.route('**/prokrust.api.v1alpha1.ProviderCatalogService/*', (r) => {
    const cmd = r.request().url().split('/').pop()
    if (cmd === 'ListConnectorProviders')
      return r.fulfill({
        json: {
          providers: [
            {
              id: provider,
              enabled: true,
              connections: [
                { type, schemaJson: Buffer.from(JSON.stringify(schema)).toString('base64') },
              ],
            },
          ],
        },
      })
    if (cmd === 'ListSourceConnections')
      return r.fulfill({ json: { connections: saved ? [saved] : [] } })
    if (cmd === 'GetSourceConnection') return r.fulfill({ json: saved })
    const body = r.request().postDataJSON()
    expect(cmd).toBe('CreateSourceConnection')
    expect(body.type).toEqual(type)
    expect(body.namespace).toBe('tenant')
    expect(body.name).toBe('sample')
    const payload = JSON.parse(Buffer.from(body.specJson, 'base64').toString())
    writes.push(payload)
    saved = resource(body.name, payload)
    return r.fulfill({ json: saved })
  })
  await page.goto('/ui/data/connections?create=1')
  await page.getByLabel('Connection name', { exact: true }).fill('sample')
  return writes
}
async function choose(page: Page, label: string, value: string) {
  await page.getByRole('combobox', { name: label, exact: true }).click()
  await page.getByRole('option', { name: value, exact: true }).click()
}
async function fill(page: Page, path: string, label: string, value: unknown, schema: Schema) {
  const toggle = page.getByRole('checkbox', { name: 'Set ' + path, exact: true })
  if ((await toggle.count()) && !(await toggle.isChecked())) await toggle.check()
  if (Array.isArray(value)) {
    for (const [i, v] of value.entries()) {
      await page.getByRole('button', { name: 'Add ' + label + ' entry', exact: true }).click()
      await fill(page, path + ' ' + (i + 1), label + ' ' + (i + 1), v, schema.items!)
    }
  } else if (value && typeof value === 'object') {
    for (const [key, v] of Object.entries(value)) {
      const name = fieldLabel(key)
      await fill(page, path + ' ' + name, name, v, schema.properties![key]!)
    }
  } else if (schema.enum) await choose(page, path, String(value))
  else if (typeof value === 'number')
    await page.getByRole('spinbutton', { name: path, exact: true }).fill(String(value))
  else await page.getByRole('textbox', { name: path, exact: true }).fill(String(value))
}
const google = { expectedServiceAccountEmail: 'reader@analytics-project.iam.gserviceaccount.com' }
const bq = {
  ...google,
  project: 'analytics-project',
  billingProject: 'billing-project',
  location: 'us',
  datasets: ['sales', 'visits'],
}
const credentialsSecretRef = { name: 'existing-secret' }
const storage = {
  backend: 's3',
  bucket: 'warehouse',
  prefix: 'exports/',
  expectedPrincipal: 'arn:aws:iam::123456789012:role/source-reader',
  region: 'us-east-1',
}
const catalog = {
  endpoint: 'https://catalog.example.test/',
  policyRef: 'rest-policy',
  auth: 'bearer',
  allowedNamespaces: [['analytics', 'sales']],
}
const cases: { provider: string; mode?: string; spec: Record<string, unknown> }[] = [
  {
    provider: 'bigquery',
    mode: 'serviceAccountKey',
    spec: { ...bq, authMode: 'serviceAccountKey', credentialsSecretRef },
  },
  { provider: 'bigquery', mode: 'impersonation', spec: { ...bq, authMode: 'impersonation' } },
  {
    provider: 'bigquery',
    mode: 'federation',
    spec: {
      ...bq,
      authMode: 'federation',
      federationAudience:
        '//iam.googleapis.com/projects/123456789012/locations/global/workloadIdentityPools/test-pool/providers/test-provider',
    },
  },
  {
    provider: 'gcs',
    mode: 'impersonation',
    spec: {
      ...google,
      authMode: 'impersonation',
      bucket: 'warehouse',
      prefix: 'exports/',
      bucketProjectNumber: '123456789012',
    },
  },
  { provider: 'iceberg', mode: 'catalog', spec: { storage, credentialsSecretRef, catalog } },
  {
    provider: 'paimon',
    mode: 'warehousePath',
    spec: { storage, credentialsSecretRef, warehousePath: 'warehouse/' },
  },
  {
    provider: 's3',
    spec: {
      bucket: storage.bucket,
      prefix: storage.prefix,
      region: storage.region,
      expectedPrincipalArn: storage.expectedPrincipal,
      bucketOwner: '123456789012',
      credentialsSecretRef,
    },
  },
  { provider: 'synthetic', spec: { seed: 9, partitions: 2, rowsPerPartition: 13 } },
]
for (const { provider, mode, spec } of cases)
  test(`${provider} ${mode ?? ''} submits the typed descriptor payload`, async ({ page }) => {
    const schema = publishedSchema(provider)
    const writes = await openForm(page, provider, schema)
    await expect(page.locator('textarea')).toHaveCount(0)
    if (mode) {
      const label = Object.hasOwn(spec, 'authMode') ? 'Auth Mode' : 'Configuration choice'
      if (provider === 'bigquery' && mode !== 'serviceAccountKey') {
        await choose(page, label, 'Service Account Key')
        await page
          .getByRole('textbox', { name: 'Credentials Secret Ref Name', exact: true })
          .fill('stale-secret')
      }
      await choose(page, label, fieldLabel(mode))
      if (provider === 'bigquery') {
        await expect(
          page.getByRole('textbox', { name: 'Credentials Secret Ref Name', exact: true }),
        ).toHaveCount(mode === 'serviceAccountKey' ? 1 : 0)
        await expect(
          page.getByRole('textbox', { name: 'Federation Audience', exact: true }),
        ).toHaveCount(mode === 'federation' ? 1 : 0)
      }
    }
    for (const [key, value] of Object.entries(spec)) {
      if (key === 'authMode') continue
      await fill(page, fieldLabel(key), fieldLabel(key), value, schema.properties![key]!)
    }
    await page.getByRole('button', { name: 'Save connection' }).click()
    await expect.poll(() => writes).toEqual([spec])
  })

test('future provider keeps unsupported JSON local and blocks invalid drafts', async ({ page }) => {
  const schema: Schema = {
    type: 'object',
    additionalProperties: false,
    required: ['endpoint', 'plugin'],
    properties: {
      endpoint: { type: 'string' },
      plugin: {
        type: 'object',
        additionalProperties: false,
        required: ['expression'],
        properties: { expression: { anyOf: [{ type: 'integer' }, { type: 'string' }] } },
      },
    },
  }
  const writes = await openForm(page, 'future', schema)
  await page.getByRole('textbox', { name: 'Endpoint', exact: true }).fill('west')
  const raw = page.getByRole('textbox', { name: 'Plugin Expression', exact: true })
  await expect(page.locator('textarea')).toHaveCount(1)
  await raw.fill('{"')
  await expect(page.getByRole('button', { name: 'Save connection' })).toBeDisabled()
  await expect(raw).toHaveAttribute('aria-invalid', 'true')
  expect(writes).toEqual([])
  await raw.fill('7')
  await page.getByRole('button', { name: 'Save connection' }).click()
  await expect.poll(() => writes).toEqual([{ endpoint: 'west', plugin: { expression: 7 } }])
})

test('removing an invalid array entry clears only that entry and preserves the remaining draft', async ({
  page,
}) => {
  const writes = await openForm(page, 'future', {
    type: 'object',
    properties: {
      rules: { type: 'array', items: { anyOf: [{ type: 'string' }, { type: 'boolean' }] } },
    },
    required: ['rules'],
    additionalProperties: false,
  })
  const add = page.getByRole('button', { name: 'Add Rules entry' })
  await add.click()
  await add.click()
  await page.getByRole('textbox', { name: 'Rules 1', exact: true }).fill('invalid draft')
  await page.getByRole('textbox', { name: 'Rules 2', exact: true }).fill('"saved"')
  const save = page.getByRole('button', { name: 'Save connection' })
  await expect(save).toBeDisabled()
  await page.getByRole('button', { name: 'Remove Rules 1' }).click()
  await expect(page.getByRole('textbox', { name: 'Rules 1', exact: true })).toHaveValue('"saved"')
  await save.click()
  await expect.poll(() => writes).toEqual([{ rules: ['saved'] }])
})

test('datasets have one visible label and deleting a middle row preserves the later editor', async ({
  page,
}) => {
  const writes = await openForm(page, 'bigquery', publishedSchema('bigquery'))
  const schema = publishedSchema('bigquery')
  await choose(page, 'Auth Mode', 'Impersonation')
  for (const [key, value] of Object.entries(bq)) {
    const label = fieldLabel(key)
    await fill(
      page,
      label,
      label,
      key === 'datasets' ? ['sales', 'visits', 'retention'] : value,
      schema.properties![key]!,
    )
  }
  const datasets = page.getByRole('region', { name: 'Datasets', exact: true })
  await expect(datasets.getByText('Datasets', { exact: true })).toHaveCount(1)
  await expect(datasets.getByText(/^Datasets [0-9]+$/)).toHaveCount(0)
  const add = datasets.getByRole('button', { name: 'Add Datasets entry' })
  const remove = datasets.getByRole('button', { name: 'Remove Datasets 2' })
  await expect(add).toHaveText('')
  await expect(remove).toHaveText('')
  await expect(add.locator('svg')).toBeVisible()
  await expect(remove.locator('svg')).toBeVisible()
  const later = await datasets.getByRole('textbox', { name: 'Datasets 3' }).elementHandle()
  await remove.click()
  const second = datasets.getByRole('textbox', { name: 'Datasets 2' })
  await expect(second).toHaveValue('retention')
  expect(await second.evaluate((el, prior) => el === prior, later)).toBe(true)
  await page.getByRole('button', { name: 'Save connection' }).click()
  await expect
    .poll(() => writes)
    .toEqual([{ ...bq, authMode: 'impersonation', datasets: ['sales', 'retention'] }])
})
