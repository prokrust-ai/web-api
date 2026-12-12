import { test, expect } from '@playwright/test'
import { mockApi, signIn, choose, navigate, resource } from './mock-api'

for (const [backend, explicitStaging] of [
  ['S3', false],
  ['GCS', false],
  ['BigQuery', false],
  ['BigQuery', true],
] as const) {
  test(`${backend} prediction export uses a registered provider identity${explicitStaging ? ' and explicit staging' : ''}`, async ({
    page,
  }) => {
    const mock = await mockApi(page)
    const type = {
      apiVersion:
        backend === 'S3' ? 'aws.sources.prokrust.ai/v1beta1' : 'google.sources.prokrust.ai/v1beta1',
      kind:
        backend === 'S3'
          ? 'S3Connection'
          : backend === 'GCS'
            ? 'GCSConnection'
            : 'BigQueryConnection',
    }
    const stagingType = { apiVersion: 'google.sources.prokrust.ai/v1beta1', kind: 'GCSConnection' }
    const connection = resource('results')
    connection.status = {
      observedGeneration: 1,
      configDigest: 'sha256:' + 'a'.repeat(64),
      conditions: ['RuntimeReady', 'AcceptingNewScans'].map((type) => ({
        type,
        status: 'True',
        observedGeneration: 1,
      })),
    }
    const reads: unknown[] = []
    await page.route('**/prokrust.api.v1alpha1.ProviderCatalogService/*', (route) => {
      const method = route.request().url().split('/').at(-1)
      const body = route.request().postDataJSON()
      if (method === 'ListConnectorProviders')
        return route.fulfill({
          json: {
            providers: [
              {
                id: backend,
                enabled: true,
                connections: [{ type }, ...(explicitStaging ? [{ type: stagingType }] : [])],
              },
            ],
          },
        })
      if (method === 'ListSourceConnections') {
        expect([type, ...(explicitStaging ? [stagingType] : [])]).toContainEqual(body.type)
        return route.fulfill({ json: { connections: [connection] } })
      }
      if (method === 'GetSourceConnection') {
        reads.push(body)
        return route.fulfill({ json: connection })
      }
      return route.fulfill({ status: 501, json: { code: 'unimplemented' } })
    })
    await signIn(page)
    await navigate(page, '/predict?create=1')
    await page.getByLabel('Name', { exact: true }).fill('exported-predictions')
    await choose(page, 'Model input resource', 'revenue-model')
    await choose(page, 'Scoring graph input resource', 'commerce-snapshot')
    await page.getByRole('combobox', { name: 'Save results to', exact: true }).click()
    await page.getByRole('option', { name: backend, exact: true }).click()
    await choose(page, 'Destination connection', 'results')
    if (explicitStaging) {
      await page
        .getByRole('combobox', { name: 'GCS staging connection (optional)', exact: true })
        .click()
      await page.getByRole('option', { name: /^results · Ready · GCSConnection/ }).click()
    }
    if (backend !== 'BigQuery')
      await page.getByLabel('Destination prefix', { exact: true }).fill('predictions/')
    else {
      await page.getByLabel('Dataset', { exact: true }).fill('exports')
      await page.getByLabel('Table', { exact: true }).fill('predictions')
    }
    await page.getByRole('button', { name: 'Review batch prediction' }).click()
    await page.getByRole('button', { name: 'Create PredictionRun', exact: true }).click()
    await expect
      .poll(() => mock.calls.some((call) => call.method === 'CreatePredictionRun'))
      .toBe(true)
    const destination = mock.calls.find((call) => call.method === 'CreatePredictionRun')!.body.spec
      .output.destination
    expect(destination.connectionRef).toEqual({ ...type, name: 'results' })
    expect(destination.type).toBe(backend)
    expect(destination.stagingConnectionRef).toEqual(
      explicitStaging ? { ...stagingType, name: 'results' } : undefined,
    )
    expect(reads).toEqual([
      { namespace: 'team-a', type, name: 'results' },
      ...(explicitStaging ? [{ namespace: 'team-a', type: stagingType, name: 'results' }] : []),
    ])
    expect(mock.calls.some((call) => /(?:S3|Gcs|BigQuery)Connection/.test(call.method))).toBe(false)
  })
}
