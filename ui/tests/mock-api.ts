import { expect, type Locator, type Page } from '@playwright/test'
import { createHash } from 'node:crypto'
import type { App } from 'vue'
import type { Router } from 'vue-router'
export type RecordData = {
  namespace: string
  name: string
  uid: string
  resourceVersion: string
  generation: string
  spec: Record<string, any>
  status: Record<string, any>
  creationTimestamp: string
}
const digest = 'sha256:' + 'a'.repeat(64)
export function resource(
  name: string,
  spec: Record<string, any> = {},
  phase = 'Ready',
): RecordData {
  if (
    !spec.data &&
    (spec.tableRef || (spec.graphRef && (name.includes('snapshot') || spec.expectedGraphDigest)))
  ) {
    spec = { data: spec }
  }
  return {
    namespace: 'team-a',
    name,
    uid: name + '-uid',
    resourceVersion: '1',
    generation: '1',
    spec,
    status: {
      phase,
      observedGeneration: 1,
      semanticDigest: digest,
      ...(spec.data ? { dataIdentity: digest, publication: { artifactDigest: digest } } : {}),
      conditions: [
        { type: 'Ready', status: phase === 'Ready' ? 'True' : 'False', observedGeneration: 1 },
      ],
    },
    creationTimestamp: '2026-10-02T08:00:00Z',
  }
}
const textField = { type: 'string' }
function closedObject(properties: Record<string, unknown>) {
  return {
    type: 'object',
    properties,
    required: Object.keys(properties),
    additionalProperties: false,
  }
}
const credentialRef = closedObject({ name: textField })
const s3Fields = closedObject({
  bucket: textField,
  region: textField,
  prefix: textField,
  bucketOwner: textField,
  expectedPrincipalArn: textField,
  credentialsSecretRef: credentialRef,
})
const objectSelector = closedObject({
  kind: { enum: ['prefix', 'object'], type: 'string' },
  path: textField,
})
const googleAuth = {
  type: 'object',
  oneOf: [
    { required: ['credentialsSecretRef'] },
    { required: ['authMode'], not: { required: ['credentialsSecretRef'] } },
  ],
}
const lakehouseSchema = {
  type: 'object',
  oneOf: [{ required: ['catalog'] }, { required: ['metadataPath'] }],
}
const providerTypes = [
  {
    id: 's3',
    label: 'Amazon S3',
    group: 'aws',
    kind: 'S3Connection',
    form: s3Fields,
    selector: objectSelector,
  },
  {
    id: 'gcs',
    label: 'Google Cloud Storage',
    group: 'google',
    kind: 'GCSConnection',
    form: googleAuth,
    selector: objectSelector,
  },
  {
    id: 'bigquery',
    label: 'BigQuery',
    group: 'google',
    kind: 'BigQueryConnection',
    form: googleAuth,
    selector: closedObject({
      kind: { type: 'string', enum: ['table'] },
      dataset: textField,
      table: textField,
    }),
  },
  {
    id: 'iceberg',
    label: 'Apache Iceberg',
    group: 'apache',
    kind: 'IcebergConnection',
    form: lakehouseSchema,
    selector: { type: 'object' },
  },
]
const schemaBytes = (schema: unknown) => Buffer.from(JSON.stringify(schema)).toString('base64')
const catalogProviders = providerTypes.map(({ id, label, group, kind, form, selector }) => ({
  id: 'prokrust.ai/' + id,
  displayName: label,
  enabled: true,
  capabilities: ['browse', 'inspect', 'probe'],
  connections: [
    {
      type: { apiVersion: group + '.sources.prokrust.ai/v1beta1', kind },
      displayName: kind,
      schemaJson: schemaBytes(form),
    },
  ],
  selectors: [{ schemaVersion: 'v1', defaultForNew: true, schemaJson: schemaBytes(selector) }],
}))

export const fileData = Buffer.from('verified parquet bytes')
export const file = {
  index: 0,
  filename: 'part-00000.parquet',
  mediaType: 'application/vnd.apache.parquet',
  sizeBytes: String(fileData.length),
  digest: 'sha256:' + createHash('sha256').update(fileData).digest('hex'),
}
export function frames(messages: unknown[]) {
  return Buffer.concat([
    ...messages.map((message) => {
      const data = Buffer.from(JSON.stringify(message)),
        head = Buffer.alloc(5)
      head.writeUInt32BE(data.length, 1)
      return Buffer.concat([head, data])
    }),
    Buffer.from([2, 0, 0, 0, 2, 123, 125]),
  ])
}
export async function mockApi(
  page: Page,
  oidc?: (headers: Record<string, string>, namespace: string) => boolean,
) {
  await page.route('**/auth/providers', (route) => route.fulfill({ status: 404 }))
  await page.route(/\/prokrust\.performance\.v1\.PerformanceService\/(List|Targets)$/, (route) => {
    const request = route.request()
    const headers = request.headers()
    const { namespace, targetRef } = request.postDataJSON()
    const authorized = oidc
      ? oidc(headers, namespace)
      : headers.authorization === 'Bearer test-token' && namespace === 'team-a'
    if (!authorized) return route.fulfill({ status: 403, json: { message: 'Access denied' } })
    if (request.method() !== 'POST' || !targetRef?.kind || !targetRef.name || !targetRef.uid)
      return route.fulfill({ status: 400, json: { message: 'Expected a resource target' } })
    return route.fulfill({
      json: request.url().endsWith('/List') ? { items: [] } : { targets: [] },
    })
  })
  let created = Date.parse('2026-10-02T08:00:00Z')
  const nextCreationTimestamp = () => new Date((created += 1000)).toISOString()
  const records: Record<string, RecordData[]> = {
    S3Connection: [
      resource('source', {
        bucket: 'commerce',
        prefix: 'exports/',
        region: 'us-east-1',
        bucketOwner: '123456789012',
        expectedPrincipalArn: 'arn:aws:iam::123456789012:role/source-reader',
        credentialsSecretRef: { name: 'source-credentials' },
      }),
    ],
    GCSConnection: [],
    BigQueryConnection: [
      resource('source', {
        project: 'analytics-project',
        billingProject: 'billing-project',
        location: 'us',
        datasets: ['sales'],
        expectedServiceAccountEmail: 'reader@analytics-project.iam.gserviceaccount.com',
        credentialsSecretRef: { name: 'bigquery-credentials' },
      }),
    ],
    IcebergConnection: [],
    Table: [
      resource('orders', {
        source: {
          connectionRef: {
            apiVersion: 'google.sources.prokrust.ai/v1beta1',
            kind: 'BigQueryConnection',
            name: 'source',
          },
          selector: {
            schemaVersion: 'v1',
            config: { kind: 'table', dataset: 'sales', table: 'orders' },
          },
        },
        columns: [
          { name: 'order_id', semanticType: 'Id', physicalType: 'Int64', feature: false },
          { name: 'amount', semanticType: 'Numerical', physicalType: 'Float64', feature: true },
        ],
        primaryKey: 'order_id',
        featureTimePolicy: 'Static',
      }),
    ],
    TableSnapshot: [resource('orders-snapshot', { tableRef: { name: 'orders' } })],
    Graph: [
      resource('commerce', { tables: { orders: { tableRef: { name: 'orders' } } }, relations: [] }),
    ],
    GraphSnapshot: [resource('commerce-snapshot', { graphRef: { name: 'commerce' } })],
    PredictionQuery: [
      resource('existing-query', {
        graphRef: { name: 'commerce' },
        pql: 'PREDICT orders.amount FOR EACH orders.order_id',
      }),
    ],
    SnapshotPreparation: [],
    TrainingStudy: [],
    TrainingRun: [
      {
        ...resource(
          'existing-run',
          {
            queryRef: { name: 'existing-query' },
            graphSnapshotSource: { kind: 'GraphSnapshot', name: 'commerce-snapshot' },
          },
          'Running',
        ),
        creationTimestamp: nextCreationTimestamp(),
      },
      {
        ...resource('study-trial', { queryRef: { name: 'existing-query' } }, 'Succeeded'),
        creationTimestamp: nextCreationTimestamp(),
      },
    ],
    Model: [
      {
        ...resource('revenue-model', {
          trainingRunRef: { name: 'study-trial', uid: 'study-trial-uid' },
          task: 'Regression',
          graphSnapshotDigest: digest,
          queryDigest: digest,
          artifact: { digest },
        }),
        creationTimestamp: nextCreationTimestamp(),
      },
    ],
    PredictionRun: [],
    InferenceEndpoint: [],
  }
  for (const kind of ['S3Connection', 'BigQueryConnection']) {
    const connection = records[kind]![0]!
    connection.status.runtime = { acceptsNewScans: true }
    connection.status.conditions.push({
      type: 'RuntimeReady',
      status: 'True',
      observedGeneration: 1,
    })
  }
  records.PredictionQuery![0]!.status.task = 'Regression'
  records.PredictionQuery![0]!.status.mode = 'Static'
  const calls: { method: string; body: any; authorization: string }[] = []
  const control = {
    denyArtifacts: false,
    failQuery: false,
    replaceGet: false,
    extraTablePage: false,
  }
  await page.route('**/prokrust.api.v1alpha1.*/**', async (route) => {
    const requestBytes = route.request().postDataBuffer()!
    const body = JSON.parse(
      (requestBytes[0] === 0 ? requestBytes.subarray(5) : requestBytes).toString(),
    )
    const method = route.request().url().split('/').at(-1)!,
      authorization = route.request().headers().authorization || ''
    calls.push({ method, body, authorization })
    const fail = (code: string, message: string, status = 400) =>
      route.fulfill({
        status,
        contentType: 'application/json',
        body: JSON.stringify({ code, message }),
      })
    const namespace = body.scope?.namespace ?? body.namespace
    if (oidc) {
      if (!oidc(route.request().headers(), namespace))
        return fail('unauthenticated', 'A workspace session is required', 401)
    } else {
      if (authorization !== 'Bearer test-token')
        return fail('unauthenticated', 'Expired test credential', 401)
      if (namespace !== 'team-a') return fail('permission_denied', 'Namespace denied', 403)
    }
    const send = (data: unknown) =>
      route.fulfill({ contentType: 'application/json', body: JSON.stringify(data) })
    const stream = (data: unknown[]) =>
      route.fulfill({ contentType: 'application/connect+json', body: frames(data) })
    if (route.request().url().includes('/prokrust.api.v1alpha1.ProviderCatalogService/')) {
      if (method === 'ListConnectorProviders') return send({ providers: catalogProviders })
      if (
        method === 'BrowseConnectorSources' &&
        body.connection?.type?.kind === 'BigQueryConnection'
      ) {
        const datasets =
          records.BigQueryConnection?.find(
            (c) => c.name === body.connection.name && c.uid === body.connection.uid,
          )?.spec.datasets || []
        const entries = body.parent
          ? []
          : datasets.map((dataset: string) =>
              sourceCandidate(dataset, { kind: 'dataset', dataset }, false),
            )
        return send({ responseJson: schemaBytes({ entries }) })
      }
      const entry = catalogProviders.find(({ connections }) => {
        const type = connections[0]!.type
        return type.apiVersion === body.type?.apiVersion && type.kind === body.type?.kind
      })
      if (!entry) return fail('invalid_argument', 'Unknown connection type')
      const connections = records[entry.connections[0]!.type.kind]!
      if (method === 'ListSourceConnections') {
        const start = Number(body.continueToken || 0)
        const end = start + (body.pageSize || 25)
        return send({
          connections: connections.slice(start, end),
          continueToken: end < connections.length ? String(end) : '',
        })
      }
      if (method === 'GetSourceConnection') {
        const connection = connections.find((item) => item.name === body.name)
        return connection ? send(connection) : fail('not_found', 'Missing source connection', 404)
      }
      if (method === 'CreateSourceConnection') {
        if (connections.some((item) => item.name === body.name))
          return fail('already_exists', 'Connection name already exists', 409)
        const spec = JSON.parse(Buffer.from(body.specJson, 'base64').toString('utf8'))
        const connection = resource(body.name, spec)
        connections.push(connection)
        return send(connection)
      }
      return fail('unimplemented', method, 501)
    }
    if (/(Files|Preview|Download|Report)/.test(method) && control.denyArtifacts)
      return fail('permission_denied', 'Secret get denied', 403)
    if (method === 'GetTrainingDiagnosticsSummary')
      return send({
        resourceUid: body.scope.uid,
        trainingRunUid: body.scope.uid,
        availability: 'NotRecorded',
      })
    if (method.endsWith('LogTargets'))
      return send({ targets: [{ podName: 'trainer-pod', container: 'main', phase: 'Running' }] })
    if (method.startsWith('Stream'))
      return stream([
        { podName: 'trainer-pod', container: 'main', line: 'Epoch 1 · validation loss 0.25' },
      ])
    if (method.endsWith('Files'))
      return send({ manifestDigest: digest, files: [file], hasMore: false, nextOffset: 1 })
    if (method.startsWith('Preview'))
      return send({
        manifestDigest: digest,
        file,
        columns: [
          { name: 'entity_id', dataType: 'int64', nullable: false },
          { name: 'prediction', dataType: 'float64', nullable: false },
          { name: 'anchor_time', dataType: 'timestamp_ns_utc', nullable: false },
        ],
        rows: [
          {
            values: [
              { text: '9223372036854775807' },
              { text: '24.125' },
              { text: '1767225600000000001' },
            ],
          },
        ],
        totalRows: '101',
        nextRowOffset: body.rowOffset === '50' ? '101' : '50',
        hasMore: body.rowOffset !== '50',
      })
    if (method.startsWith('Download'))
      return stream([
        { manifestDigest: digest, file, offset: '0', data: fileData.toString('base64') },
      ])
    if (method.endsWith('Report'))
      return send({
        manifestDigest: digest,
        reportDigest: digest,
        trainingRunUid:
          records.Model!.find((model) => model.name === body.name)?.spec.trainingRunRef?.uid ??
          body.uid ??
          'study-trial-uid',
        evaluationMode: 'ValidationOnly',
        contractVersion: 'prokrust.training/v2',
        reportJson: JSON.stringify({
          train: { meanLoss: 0.2, secondary: 0.3, count: 50 },
          validation: { meanLoss: 0.25, secondary: 0.35, count: 10 },
          selectedEpoch: 4,
        }),
      })
    if (method === 'ListSnapshotHistory') {
      const snapshotKind = body.snapshotKind as 'TableSnapshot' | 'GraphSnapshot'
      const parentKind = snapshotKind === 'TableSnapshot' ? 'Table' : 'Graph'
      const key = snapshotKind === 'TableSnapshot' ? 'tableRef' : 'graphRef'
      const list = (records[snapshotKind] || []).filter((r) =>
        body.orphanedOnly
          ? !(records[parentKind] || []).some((parent) => parent.name === r.spec.data?.[key]?.name)
          : r.spec.data?.[key]?.name === body.parentName,
      )
      return send({
        resources: body.pageSize ? list : [],
        totalCount: list.length,
        runningCount: list.filter((r) => r.status.phase === 'Running').length,
        failedCount: list.filter((r) => ['Failed', 'Corrupt'].includes(r.status.phase)).length,
      })
    }
    if (method === 'ListActivities') return send({ roots: [] })
    if (method === 'RetrySnapshot')
      return send(
        resource(
          'build-' + body.name,
          { request: { snapshotRef: { name: body.name, uid: body.uid, kind: body.kind } } },
          'Pending',
        ),
      )
    if (method === 'ListSnapshotPreparations')
      return send({ resources: records.SnapshotPreparation || [] })
    const kind = Object.keys(records).find(
      (k) =>
        method.toLowerCase().endsWith(k.toLowerCase()) ||
        method.toLowerCase() === `List${k}s`.toLowerCase() ||
        (k.endsWith('y') && method === `List${k.slice(0, -1)}ies`),
    )
    if (!kind) return fail('unimplemented', method, 501)
    const list = records[kind]!
    if (method.startsWith('List')) {
      if (kind === 'Table' && control.extraTablePage)
        return send(
          body.pageToken
            ? { resources: [resource('second-page-table')] }
            : { resources: list, nextPageToken: 'page-two' },
        )
      return send({ resources: list })
    }
    if (method.startsWith('Create') || method.startsWith('Update')) {
      if (method.startsWith('Update') && body.resourceVersion !== '1')
        return fail('aborted', 'Resource version conflict', 409)
      const r = resource(body.name, body.spec)
      const index = list.findIndex((x) => x.name === body.name)
      r.creationTimestamp = list[index]?.creationTimestamp ?? nextCreationTimestamp()
      if (kind === 'PredictionQuery') {
        r.status.task = 'Regression'
        r.status.mode = 'Static'
        if (control.failQuery) {
          r.status.phase = 'Invalid'
          r.status.conditions = [{ type: 'Ready', status: 'False', observedGeneration: 1 }]
          r.status.diagnostics = [
            {
              severity: 'Error',
              code: 'PQL_SYNTAX',
              message: 'Expected PREDICT',
              sourceSpan: { startLine: 1 },
            },
          ]
        }
      }
      if (kind === 'TrainingStudy') {
        const { queryRef, graphSnapshotSource } = body.spec.template
        const query = records.PredictionQuery!.find((entry) => entry.name === queryRef.name)
        if (query)
          r.status.pinnedInputs = {
            query: {
              name: query.name,
              uid: query.uid,
              semanticDigest: query.status.semanticDigest,
            },
          }
        const trial = resource(`${r.name}-trial`, { queryRef, graphSnapshotSource }, 'Succeeded')
        trial.creationTimestamp = nextCreationTimestamp()
        const trainingRun = { name: trial.name, uid: trial.uid }
        const model = resource(`${r.name}-model`, {
          trainingRunRef: trainingRun,
          task: 'Regression',
          queryDigest: digest,
          graphSnapshotDigest: digest,
          artifact: { digest },
        })
        model.creationTimestamp = nextCreationTimestamp()
        const modelRef = { name: model.name, uid: model.uid, artifactDigest: digest }
        trial.status.outputs = { model: modelRef }
        r.status.outputs = { model: modelRef }
        r.status.winner = {
          candidateIndex: 0,
          meanValidationScore: 0.25,
          trainingRun,
          modelRef,
        }
        r.status.trials = [
          {
            candidateIndex: 0,
            seed: '42',
            phase: 'Succeeded',
            validationScore: 0.25,
            trainingRun,
            modelRef,
          },
        ]
        records.TrainingRun!.push(trial)
        records.Model!.push(model)
      }
      if (index >= 0) list[index] = r
      else list.push(r)
      return send(r)
    }
    const r = list.find((x) => x.name === body.name)
    if (!r) return fail('not_found', 'Missing resource', 404)
    if (method.startsWith('Watch'))
      return stream([{ type: 'WATCH_EVENT_TYPE_SNAPSHOT', resource: r }])
    if (method.startsWith('Cancel')) {
      r.status.phase = 'Cancelled'
      return send(r)
    }
    return send(control.replaceGet ? { ...r, uid: 'replacement-uid' } : r)
  })
  return { records, calls, control }
}
export async function signIn(page: Page) {
  await page.goto('/ui/')
  await page.getByLabel('Namespace', { exact: true }).fill('team-a')
  await page.getByLabel('Kubernetes bearer token', { exact: true }).fill('test-token')
  await page.getByRole('button', { name: 'Open workspace' }).click()
  await expect(page.getByRole('heading', { name: 'Tables', exact: true, level: 1 })).toBeVisible()
}
export const browseSourceRpc =
  '**/prokrust.api.v1alpha1.ProviderCatalogService/BrowseConnectorSources'
export const inspectSourceRpc =
  '**/prokrust.api.v1alpha1.ProviderCatalogService/InspectConnectorSource'

export function providerReply(value: unknown) {
  return { json: { responseJson: schemaBytes(value) } }
}

export function sourceCandidate(
  displayName: string,
  config: Record<string, unknown>,
  selectable = true,
) {
  return {
    displayName,
    selectable,
    selector: { schemaVersion: 'v1', canonicalJson: schemaBytes(config) },
  }
}

export async function selectTableConnection(page: Page, kind: string) {
  await signIn(page)
  await page.getByRole('button', { name: 'Create Table', exact: true }).click()
  const form = page.getByRole('dialog', { name: 'Create Table', exact: true })
  await form.getByRole('combobox', { name: 'Table connection type', exact: true }).click()
  await page.getByRole('option', { name: new RegExp('^' + kind + ' ·') }).click()
  await form.getByRole('combobox', { name: 'Table source connection', exact: true }).click()
  await page.getByRole('option', { name: 'source', exact: true }).click()
  return form
}

export async function openSourceTable(page: Page, kind = 'S3Connection') {
  const form = await selectTableConnection(page, kind)
  if (kind === 'S3Connection') {
    await form.getByRole('combobox', { name: 'Kind', exact: true }).click()
    await page.getByRole('option', { name: 'object', exact: true }).click()
  }
  await expect(form.getByRole('button', { name: 'Inspect source metadata' })).toBeDisabled()
  return form
}

export async function addTableKey(page: Page, form: Locator, name: string) {
  await form.getByRole('button', { name: 'Add column', exact: true }).click()
  await form.getByLabel('Column 1 name', { exact: true }).fill(name)
  await form.getByRole('combobox', { name: 'Column 1 semantic role', exact: true }).click()
  await page.getByRole('option', { name: 'Id', exact: true }).click()
  await form.getByRole('combobox', { name: 'Definition primary key', exact: true }).click()
  await page.getByRole('option', { name, exact: true }).click()
}
export async function fillS3Connection(
  form: Locator,
  spec: {
    bucket: string
    region: string
    prefix: string
    bucketOwner: string
    expectedPrincipalArn: string
    credentialsSecretRef: { name: string }
  },
) {
  await form.getByRole('textbox', { name: 'Bucket', exact: true }).fill(spec.bucket)
  await form.getByRole('textbox', { name: 'Region', exact: true }).fill(spec.region)
  await form.getByRole('textbox', { name: 'Prefix', exact: true }).fill(spec.prefix)
  await form.getByRole('textbox', { name: 'Bucket Owner', exact: true }).fill(spec.bucketOwner)
  await form
    .getByRole('textbox', { name: 'Expected Principal Arn', exact: true })
    .fill(spec.expectedPrincipalArn)
  await form
    .getByRole('textbox', { name: 'Credentials Secret Ref Name', exact: true })
    .fill(spec.credentialsSecretRef.name)
}
export async function choose(page: Page, label: string, name: string) {
  await page.getByRole('combobox', { name: label, exact: true }).click()
  await page.getByRole('option', { name: new RegExp('^(?:.*\\()?' + name + '\\)? ·') }).click()
}

// Navigate to deep links without reloading the in-memory test session.
export async function navigate(page: Page, path: string) {
  await page.evaluate(async (destination) => {
    const appRoot = document.getElementById('app') as (HTMLElement & { __vue_app__?: App }) | null
    const router = appRoot?.__vue_app__?.config.globalProperties.$router as Router | undefined
    if (!router) throw new Error('Vue router is unavailable')
    await router.push(destination)
  }, path)
}
