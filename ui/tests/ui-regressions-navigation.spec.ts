import { test, expect } from '@playwright/test'
import { mockApi, navigate, signIn, choose, fillS3Connection } from './mock-api'

const googleIdentity = {
  expectedServiceAccountEmail: 'reader@analytics-project.iam.gserviceaccount.com',
}
const gcs = {
  ...googleIdentity,
  bucket: 'warehouse',
  bucketProjectNumber: '123456789012',
  prefix: 'exports/',
}
const bigquery = {
  ...googleIdentity,
  project: 'analytics-project',
  billingProject: 'billing-project',
  location: 'us',
  datasets: ['sales'],
}
const credentialsSecretRef = { name: 'existing-secret' }
const connectionCases = [
  {
    title: 'S3 scoped reader',
    kind: 'S3Connection',
    apiVersion: 'aws.sources.prokrust.ai/v1beta1',
    spec: {
      bucket: 'warehouse',
      region: 'us-east-1',
      prefix: 'exports/',
      bucketOwner: '123456789012',
      expectedPrincipalArn: 'arn:aws:iam::123456789012:role/source-reader',
      credentialsSecretRef,
    },
  },
  {
    title: 'GCS service account key',
    kind: 'GCSConnection',
    apiVersion: 'google.sources.prokrust.ai/v1beta1',
    spec: { ...gcs, authMode: 'serviceAccountKey', credentialsSecretRef },
  },
  {
    title: 'GCS impersonation',
    kind: 'GCSConnection',
    apiVersion: 'google.sources.prokrust.ai/v1beta1',
    spec: { ...gcs, authMode: 'impersonation' },
  },
  {
    title: 'BigQuery service account key',
    kind: 'BigQueryConnection',
    apiVersion: 'google.sources.prokrust.ai/v1beta1',
    spec: { ...bigquery, authMode: 'serviceAccountKey', credentialsSecretRef },
  },
  {
    title: 'BigQuery federation',
    kind: 'BigQueryConnection',
    apiVersion: 'google.sources.prokrust.ai/v1beta1',
    spec: {
      ...bigquery,
      authMode: 'federation',
      federationAudience:
        '//iam.googleapis.com/projects/123456789012/locations/global/workloadIdentityPools/test-pool/providers/test-provider',
    },
  },
  {
    title: 'Iceberg REST catalog',
    kind: 'IcebergConnection',
    apiVersion: 'apache.sources.prokrust.ai/v1beta1',
    spec: {
      storage: {
        backend: 's3',
        bucket: 'warehouse',
        prefix: 'exports/',
        expectedPrincipal: 'arn:aws:iam::123456789012:role/source-reader',
        region: 'us-east-1',
      },
      credentialsSecretRef,
      catalog: {
        endpoint: 'https://catalog.example.test/warehouse',
        policyRef: 'production',
        allowedNamespaces: [['sales']],
        auth: 'bearer',
      },
    },
  },
] as const

for (const { title, kind, apiVersion, spec } of connectionCases) {
  test(`${title} creation uses its connector and excludes graph snapshot controls and requests`, async ({
    page,
  }) => {
    const mock = await mockApi(page)
    await signIn(page)
    const start = mock.calls.length
    await page.getByRole('button', { name: 'Connections', exact: true }).click()
    await page.getByRole('button', { name: 'Create connection', exact: true }).click()
    const form = page.getByRole('region', { name: 'Source connections' })
    await form.getByRole('combobox', { name: 'Connection type', exact: true }).click()
    await page.getByRole('option', { name: new RegExp('^' + kind + ' ·') }).click()
    await form.getByRole('textbox', { name: 'Connection name', exact: true }).fill('test-source')
    if (kind === 'S3Connection') {
      await fillS3Connection(form, spec)
    } else {
      await form
        .getByRole('textbox', { name: 'Connection configuration', exact: true })
        .fill(JSON.stringify(spec))
    }
    await expect(
      page.getByRole('combobox', { name: 'Graph to snapshot', exact: true }),
    ).toHaveCount(0)
    await expect(page.getByText('Each alias uses a ready, immutable table snapshot.')).toHaveCount(
      0,
    )
    await form.getByRole('button', { name: 'Save connection', exact: true }).click()
    await expect(form.getByRole('heading', { name: 'test-source', exact: true })).toBeVisible()
    const calls = mock.calls.slice(start)
    const created = calls.find((call) => call.method === 'CreateSourceConnection')
    expect(created?.body.type).toEqual({ apiVersion, kind })
    expect(JSON.parse(Buffer.from(created!.body.specJson, 'base64').toString('utf8'))).toEqual(spec)
    expect(
      calls.filter((call) => ['ListGraphs', 'ListTableSnapshots'].includes(call.method)),
    ).toHaveLength(0)
  })
}
test('GraphSnapshot deep link retains advanced graph and matching snapshot selection', async ({
  page,
}) => {
  const mock = await mockApi(page)
  await signIn(page)
  await navigate(page, '/data/graph-snapshots/commerce-snapshot')
  await expect(page.getByRole('heading', { name: 'commerce-snapshot', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Create GraphSnapshot', exact: true }).click()
  await choose(page, 'Graph to snapshot', 'commerce')
  await expect(page.getByRole('combobox', { name: 'orders snapshot', exact: true })).toBeVisible()
  expect(mock.calls.some((c) => c.method === 'ListGraphs')).toBe(true)
})
test('Add graph prefills selected table and protects draft on workspace exit', async ({ page }) => {
  const mock = await mockApi(page)
  await signIn(page)
  await page.getByRole('button', { name: 'Tables', exact: true }).click()
  await page.getByRole('button', { name: 'orders', exact: true }).click()
  await page.getByRole('button', { name: 'More table actions', exact: true }).click()
  await page.getByRole('button', { name: 'Add graph', exact: true }).click()
  const workspace = page.getByRole('region', { name: 'Graph relationship editor', exact: true })
  const picker = workspace.getByRole('combobox', { name: 'Tables in this graph', exact: true })
  await expect(picker).toBeEnabled()
  await picker.focus()
  await page.keyboard.press('Space')
  await expect(page.getByRole('option', { name: 'orders', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await picker.press('Escape')
  // MultiSelect restores focus asynchronously when it closes.
  await expect(picker).toHaveAttribute('aria-expanded', 'false')
  const graphName = page.getByLabel('Graph name', { exact: true })
  await graphName.fill('draft-graph')
  await expect(graphName).toHaveValue('draft-graph')
  const reject = (d: any) => d.dismiss()
  page.on('dialog', reject)
  await workspace.getByRole('button', { name: '← Back to graphs', exact: true }).click()
  await expect(workspace).toBeVisible()
  await expect(graphName).toHaveValue('draft-graph')
  page.off('dialog', reject)
  page.once('dialog', (d) => d.accept())
  await workspace.getByRole('button', { name: '← Back to graphs', exact: true }).click()
  await expect(workspace).toHaveCount(0)
  expect(mock.calls.some((c) => c.method === 'CreateGraph')).toBe(false)
})
