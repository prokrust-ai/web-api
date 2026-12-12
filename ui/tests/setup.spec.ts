import { test, expect } from '@playwright/test'
import type { JsonObject } from '@bufbuild/protobuf'
import { mockApi, signIn, resource } from './mock-api'
const defaults = {
  execution: {
    contractVersion: 'prokrust.policy/v3',
    release: {
      mode: 'Preview',
      lock: { uri: 'oci://fixture@sha256:' + 'a'.repeat(64), digest: 'sha256:' + 'b'.repeat(64) },
    },
    images: { dataJob: 'fixture@sha256:' + 'c'.repeat(64) },
    identities: { artifactWriter: 'writer' },
    workflowPrograms: { tableSnapshot: { programId: 'fixture', version: '4' } },
  },
  authorization: {
    connections: {
      rules: [
        {
          connectionName: 'artifact',
          purpose: 'Artifact',
          bucket: 'fixture',
          allowedPrefixes: ['work/'],
          endpoint: {
            origin: 'https://s3.example.test',
            allowedResolvedCidrs: ['192.0.2.0/24'],
            denyCidrs: [],
            allowRedirects: false,
          },
          auth: {
            serviceAccounts: ['reader'],
            workloadIdentityServiceAccounts: [],
            secretRefs: [
              {
                name: 'existing',
                accessKeyIdKey: 'AWS_ACCESS_KEY_ID',
                secretAccessKeyKey: 'AWS_SECRET_ACCESS_KEY',
              },
            ],
          },
        },
      ],
    },
  },
  admission: { serving: { deploymentMode: 'Standard' } },
  limits: { preserved: true },
  advanced: { keep: 'exact' },
}
async function fixture(
  page: Parameters<typeof mockApi>[0],
  mode: 'admin' | 'existing-admin' | 'reader' | 'unknown' | 'gitops' | 'none' = 'admin',
) {
  await mockApi(page)
  const calls: { method: string; body: any }[] = []
  const policy =
    mode === 'reader' || mode === 'gitops' || mode === 'existing-admin'
      ? {
          ...resource('default', defaults),
          labels: mode === 'gitops' ? { 'app.kubernetes.io/managed-by': 'Helm' } : {},
        }
      : undefined
  await page.route('**/prokrust.api.v1alpha1.CatalogService/*', async (route, next) => {
    const method = route.request().url().split('/').at(-1)!,
      body = route.request().postDataJSON()
    if (
      ![
        'GetNamespaceSetup',
        'GetArtifactStore',
        'GetProkrustPolicy',
        'CreateArtifactStore',
        'CreateProkrustPolicy',
        'UpdateProkrustPolicy',
      ].includes(method)
    )
      return route.fallback()
    calls.push({ method, body })
    const capability = {
      get: mode !== 'none',
      create: mode === 'admin' || mode === 'existing-admin',
      update: mode === 'admin' || mode === 'gitops' || mode === 'existing-admin',
      known: mode !== 'unknown',
      message: '',
    }
    if (method === 'GetNamespaceSetup')
      return route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({
          artifactStore: capability,
          prokrustPolicy: capability,
          ...(mode !== 'none' ? { installedPolicyDefaults: defaults } : {}),
          defaultPolicyAvailable: mode !== 'none',
          policyDefaultsForbidden: mode === 'none',
          guidance: 'Review exact policy roots and service accounts.',
        }),
      })
    if (method === 'GetProkrustPolicy' && policy)
      return route.fulfill({ contentType: 'application/json', body: JSON.stringify(policy) })
    if (method.startsWith('Get'))
      return route.fulfill({
        status: 404,
        contentType: 'application/json',
        body: JSON.stringify({ code: 'not_found', message: 'Absent' }),
      })
    return route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(resource('default', body.spec)),
    })
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Policy', exact: true }).click()
  return calls
}
type SetupPolicy = ReturnType<typeof resource>
async function pollingSetup(
  page: Parameters<typeof mockApi>[0],
  initial: 'present' | 'absent' | 'forbidden' = 'present',
  holdInitial = false,
) {
  await page.clock.install()
  await mockApi(page)
  const installed = structuredClone(defaults)
  const actual = { ...structuredClone(defaults), advanced: { keep: 'actual installed policy' } }
  const state = {
    policy:
      initial === 'present' ? resource('default', actual) : (undefined as SetupPolicy | undefined),
    code: initial === 'forbidden' ? 403 : initial === 'absent' ? 404 : 200,
    defaults: installed,
    capability: { known: true, get: true, create: true, update: true },
    reads: 0,
    completed: 0,
    gate: undefined as Promise<void> | undefined,
    writes: [] as { method: string; body: any }[],
    hold() {
      let done!: () => void
      state.gate = new Promise<void>((resolve) => {
        done = resolve
      })
      return () => {
        state.gate = undefined
        done()
      }
    },
  }
  const release = holdInitial ? state.hold() : () => {}
  await page.route('**/prokrust.api.v1alpha1.CatalogService/*', async (route) => {
    const method = route.request().url().split('/').at(-1)!
    if (method === 'GetNamespaceSetup')
      return route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({
          prokrustPolicy: state.capability,
          artifactStore: { known: true, get: true, create: true, update: false },
          installedPolicyDefaults: state.defaults,
          defaultPolicyAvailable: true,
        }),
      })
    if (method === 'GetProkrustPolicy') {
      state.reads++
      const code = state.code,
        policy = structuredClone(state.policy),
        gate = state.gate
      if (gate) await gate
      await route.fulfill({
        status: code,
        contentType: 'application/json',
        body: JSON.stringify(
          code === 200
            ? policy
            : {
                code: code === 403 ? 'permission_denied' : 'not_found',
                message: code === 403 ? 'Policy read denied' : 'Absent',
              },
        ),
      })
      state.completed++
      return
    }
    if (method === 'GetArtifactStore')
      return route.fulfill({
        status: 404,
        contentType: 'application/json',
        body: JSON.stringify({ code: 'not_found', message: 'Absent' }),
      })
    if (method === 'UpdateProkrustPolicy' || method === 'CreateProkrustPolicy') {
      const body = route.request().postDataJSON()
      state.writes.push({ method, body })
      return route.fulfill({
        contentType: 'application/json',
        body: JSON.stringify({
          ...resource('default', body.spec),
          uid: body.uid || 'created-uid',
          resourceVersion: 'saved-version',
        }),
      })
    }
    return route.fallback()
  })
  await signIn(page)
  await page.getByRole('link', { name: 'Settings', exact: true }).click()
  await page.getByRole('tab', { name: 'Policy', exact: true }).click()
  await expect.poll(() => state.reads).toBe(1)
  return { state, release }
}
async function reveal(page: Parameters<typeof mockApi>[0], path: string) {
  const region = page.getByRole('region', { name: path, exact: true, includeHidden: true })
  await expect(region).toHaveCount(1)
  const closed = region.locator('xpath=ancestor::details[not(@open)]/summary')
  while (await closed.count()) await closed.first().click()
  return region
}
async function policyEditor(page: Parameters<typeof mockApi>[0]) {
  const region = await reveal(page, 'Policy Advanced Keep')
  return region.getByRole('textbox', { name: 'Policy Advanced Keep', exact: true })
}
async function preserved(page: Parameters<typeof mockApi>[0]) {
  const region = await reveal(page, 'Policy Limits Preserved')
  return region.getByRole('checkbox', { name: 'Policy Limits Preserved', exact: true })
}
async function healthPoll(
  page: Parameters<typeof mockApi>[0],
  state: Awaited<ReturnType<typeof pollingSetup>>['state'],
) {
  const before = state.reads
  await page.clock.fastForward(10001)
  await expect.poll(() => state.reads).toBe(before + 1)
  await expect.poll(() => state.completed).toBe(state.reads)
  await page.clock.runFor(20)
}
const reviewDialog = (page: Parameters<typeof mockApi>[0]) =>
  page.getByRole('dialog', { name: 'Review policy save', exact: true })
const summary = (page: Parameters<typeof mockApi>[0]) =>
  reviewDialog(page).locator('.structured-diff').first()

test('authorized setup preserves full defaults in structured policy and immutable store creation', async ({
  page,
}) => {
  const calls = await fixture(page)
  const prefix = await reveal(page, 'Policy Authorization Connections Rules 1 Allowed Prefixes 1')
  await prefix
    .getByRole('textbox', {
      name: 'Policy Authorization Connections Rules 1 Allowed Prefixes 1',
      exact: true,
    })
    .fill('owned-work/')
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  await reviewDialog(page).getByRole('button', { name: 'Confirm setup save', exact: true }).click()
  await expect.poll(() => calls.some((c) => c.method === 'CreateProkrustPolicy')).toBe(true)
  const created = calls.find((c) => c.method === 'CreateProkrustPolicy')!.body
  expect(created.name).toBe('default')
  expect(created.spec.advanced).toEqual(defaults.advanced)
  expect(created.spec.execution.images).toEqual(defaults.execution.images)
  expect(created.spec.authorization.connections.rules[0].auth).toEqual(
    defaults.authorization.connections.rules[0]!.auth,
  )
  expect(created.spec.authorization.connections.rules[0].allowedPrefixes).toEqual(['owned-work/'])
  await page.getByRole('tab', { name: 'Artifact storage' }).click()
  await fillArtifactStore(page)
  await page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true }).click()
  await page
    .getByRole('dialog', { name: 'Review ArtifactStore creation', exact: true })
    .getByRole('button', { name: 'Confirm setup save', exact: true })
    .click()
  await expect.poll(() => calls.some((c) => c.method === 'CreateArtifactStore')).toBe(true)
  expect(
    calls.find((c) => c.method === 'CreateArtifactStore')!.body.spec.storage.s3.auth.secretRef,
  ).toEqual({
    name: 'artifact-secret',
    accessKeyIdKey: 'AWS_ACCESS_KEY_ID',
    secretAccessKeyKey: 'AWS_SECRET_ACCESS_KEY',
  })
  const store = page.getByRole('tabpanel', { name: 'Artifact storage', exact: true })
  await expect(store).toContainText('Ready')
  await expect(store.locator('textarea')).toHaveCount(0)
  await expect(store.getByRole('textbox')).toHaveCount(0)
  expect(calls.some((c) => c.method === 'UpdateArtifactStore')).toBe(false)
})
for (const mode of ['reader', 'unknown', 'gitops', 'none'] as const)
  test(`setup ${mode} cannot acquire mutation rights through structured controls`, async ({
    page,
  }) => {
    const calls = await fixture(page, mode)
    await expect(
      page.getByRole('button', { name: 'Review policy save', exact: true }),
    ).toBeDisabled()
    await page.getByRole('tab', { name: 'Artifact storage' }).click()
    await expect(
      page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true }),
    ).toBeDisabled()
    await page.getByRole('tab', { name: 'Policy', exact: true }).click()
    if (mode === 'gitops')
      await expect(
        page.getByText('This policy is managed by GitOps or Helm.', { exact: false }),
      ).toBeVisible()
    if (mode === 'none')
      await expect(
        page.getByText('No caller-readable installed defaults are available.', { exact: false }),
      ).toBeVisible()
    await page
      .getByRole('button', { name: 'Show manifests for owning repository', exact: true })
      .click()
    await expect(page.getByRole('region', { name: 'Setup manifests', exact: true })).toBeVisible()
    expect(calls.some((c) => /^(Create|Update)/.test(c.method))).toBe(false)
    await expect(page.locator('textarea')).toHaveCount(0)
  })
async function fillArtifactStore(page: Parameters<typeof mockApi>[0]) {
  await page
    .getByRole('textbox', { name: 'S3 artifact storage Bucket', exact: true })
    .fill('fixture')
  await page.getByRole('textbox', { name: 'S3 artifact storage Prefix', exact: true }).fill('work/')
  await page.getByRole('textbox', { name: 'Secret name', exact: true }).fill('artifact-secret')
}
const s3Type = { apiVersion: 'aws.sources.prokrust.ai/v1beta1', kind: 'S3Connection' }
const s3Source = {
  bucket: 'fixture',
  region: 'us-east-1',
  prefix: 'source/',
  bucketOwner: '123456789012',
  expectedPrincipalArn: 'arn:aws:iam::123456789012:role/reader',
  credentialsSecretRef: { name: 'existing-reader' },
}
// Mirrors the published S3 provider's descriptor/connection-v1.json.
const s3Schema = {
  type: 'object',
  properties: {
    bucket: {
      type: 'string',
      minLength: 3,
      maxLength: 63,
      pattern: '^[a-z0-9][a-z0-9.-]*[a-z0-9]$',
    },
    region: { type: 'string', minLength: 3, maxLength: 32, pattern: '^[a-z0-9-]+$' },
    prefix: { type: 'string', maxLength: 1024 },
    bucketOwner: { type: 'string', pattern: '^[0-9]{12}$' },
    expectedPrincipalArn: { type: 'string', minLength: 20, maxLength: 2048 },
    credentialsSecretRef: {
      type: 'object',
      properties: {
        name: {
          type: 'string',
          minLength: 1,
          maxLength: 253,
          pattern: '^[a-z0-9][a-z0-9.-]*[a-z0-9]$|^[a-z0-9]$',
        },
      },
      required: ['name'],
      additionalProperties: false,
    },
  },
  required: Object.keys(s3Source),
  additionalProperties: false,
}
async function s3Draft(page: Parameters<typeof mockApi>[0]) {
  await mockApi(page)
  const writes: { namespace: string; type: typeof s3Type; name: string; spec: JsonObject }[] = []
  let connection: ReturnType<typeof resource> | undefined
  await page.route(
    '**/prokrust.api.v1alpha1.ProviderCatalogService/ListConnectorProviders',
    (route) =>
      route.fulfill({
        json: {
          providers: [
            {
              id: 'prokrust.ai/s3',
              displayName: 'Amazon S3',
              enabled: true,
              connections: [
                {
                  type: s3Type,
                  plural: 's3connections',
                  schemaJson: Buffer.from(JSON.stringify(s3Schema)).toString('base64'),
                },
              ],
            },
          ],
        },
      }),
  )
  await page.route(
    '**/prokrust.api.v1alpha1.ProviderCatalogService/ListSourceConnections',
    (route) => route.fulfill({ json: { connections: connection ? [connection] : [] } }),
  )
  await page.route(
    '**/prokrust.api.v1alpha1.ProviderCatalogService/GetSourceConnection',
    (route) => {
      const { namespace, type, name } = route.request().postDataJSON()
      if (
        connection &&
        namespace === connection.namespace &&
        type?.apiVersion === s3Type.apiVersion &&
        type?.kind === s3Type.kind &&
        name === connection.name
      )
        return route.fulfill({ json: connection })
      return route.fulfill({
        status: 404,
        json: { code: 'not_found', message: 'Missing source connection' },
      })
    },
  )
  await page.route(
    '**/prokrust.api.v1alpha1.ProviderCatalogService/CreateSourceConnection',
    (route) => {
      const { namespace, type, name, specJson } = route.request().postDataJSON()
      const spec = JSON.parse(Buffer.from(specJson, 'base64').toString('utf8'))
      writes.push({ namespace, type, name, spec })
      if (!spec.credentialsSecretRef?.name)
        return route.fulfill({
          status: 400,
          json: { code: 'invalid_argument', message: 'credentialsSecretRef.name is required' },
        })
      connection = resource(name, spec)
      return route.fulfill({ json: connection })
    },
  )
  await signIn(page)
  await page.getByRole('button', { name: 'Connections', exact: true }).click()
  await page.getByRole('button', { name: 'Create connection', exact: true }).click()
  await page.getByRole('textbox', { name: 'Connection name', exact: true }).fill('identity-source')
  for (const [label, value] of [
    ['Bucket', s3Source.bucket],
    ['Region', s3Source.region],
    ['Prefix', s3Source.prefix],
    ['Bucket Owner', s3Source.bucketOwner],
    ['Expected Principal Arn', s3Source.expectedPrincipalArn],
  ] as const)
    await page.getByRole('textbox', { name: label, exact: true }).fill(value)
  return writes
}

test('S3 provider submits the exact expected principal and existing Secret reference', async ({
  page,
}) => {
  const writes = await s3Draft(page)
  await page
    .getByRole('textbox', { name: 'Credentials Secret Ref Name', exact: true })
    .fill(s3Source.credentialsSecretRef.name)
  await expect(page.locator('textarea')).toHaveCount(0)
  await page.getByRole('button', { name: 'Save connection', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'identity-source', exact: true })).toBeVisible()
  expect(writes).toEqual([
    { namespace: 'team-a', type: s3Type, name: 'identity-source', spec: s3Source },
  ])
})

test('S3 provider validation retains the source draft when its Secret reference is missing', async ({
  page,
}) => {
  const writes = await s3Draft(page)
  const save = page.getByRole('button', { name: 'Save connection', exact: true })
  await save.click()
  await expect(
    page.getByRole('alert').filter({ hasText: 'credentialsSecretRef.name is required' }),
  ).toBeVisible()
  expect(writes).toHaveLength(1)
  await expect(
    page.getByRole('textbox', { name: 'Expected Principal Arn', exact: true }),
  ).toHaveValue(s3Source.expectedPrincipalArn)
  await page
    .getByRole('textbox', { name: 'Credentials Secret Ref Name', exact: true })
    .fill(s3Source.credentialsSecretRef.name)
  await save.click()
  await expect(page.getByRole('heading', { name: 'identity-source', exact: true })).toBeVisible()
  expect(writes).toHaveLength(2)
  expect(writes[1]?.spec).toEqual(s3Source)
})

test('dismissing the S3 provider form sends no create', async ({ page }) => {
  const writes = await s3Draft(page)
  page.once('dialog', (dialog) => dialog.accept())
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await expect(page.getByRole('region', { name: 'Source inventory', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Save connection', exact: true })).toHaveCount(0)
  expect(writes).toEqual([])
})

test('existing policy uses guarded UID/version and retains structured draft after bounded conflict', async ({
  page,
}) => {
  await fixture(page, 'existing-admin')
  const field = await preserved(page)
  await field.uncheck()
  let sent: any
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateProkrustPolicy', (route) => {
    sent = route.request().postDataJSON()
    return route.fulfill({
      status: 409,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'aborted', message: 'Policy resource version conflict' }),
    })
  })
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  const review = reviewDialog(page)
  await review.getByRole('button', { name: 'Confirm setup save', exact: true }).click()
  await expect(
    review.getByRole('alert').filter({ hasText: /updating too quickly|resource version conflict/ }),
  ).toContainText(/updating too quickly|resource version conflict/)
  await expect(review).not.toContainText('The policy was changed elsewhere.')
  expect(sent.uid).toBe('default-uid')
  expect(sent.resourceVersion).toBe('1')
  expect(sent.spec.advanced).toEqual(defaults.advanced)
  await review.getByRole('button', { name: 'Keep setup draft', exact: true }).click()
  await expect(field).not.toBeChecked()
})
test('ArtifactStore draft survives refresh, navigation guard and existing immutable store read', async ({
  page,
}) => {
  const calls = await fixture(page)
  await page.getByRole('tab', { name: 'Artifact storage' }).click()
  const input = page.getByRole('textbox', { name: 'S3 artifact storage Bucket', exact: true })
  await input.fill('draft-artifact')
  await page.getByRole('button', { name: 'Refresh setup', exact: true }).click()
  await expect(input).toHaveValue('draft-artifact')
  let prompted = false
  page.once('dialog', async (d) => {
    prompted = true
    await d.dismiss()
  })
  await page.getByRole('link', { name: 'Data', exact: true }).click()
  await expect.poll(() => prompted).toBe(true)
  await expect(input).toHaveValue('draft-artifact')
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetArtifactStore', (route) =>
    route.fulfill({
      contentType: 'application/json',
      body: JSON.stringify(
        resource('default', {
          storage: {
            backend: 'S3',
            s3: {
              bucket: 'created-elsewhere',
              prefix: 'work/',
              region: 'us-east-1',
              auth: { type: 'Secret', secretRef: { name: 'artifact-secret' } },
            },
          },
          publication: 'ManifestLast',
          retentionPolicy: 'Retain',
        }),
      ),
    }),
  )
  await page.getByRole('button', { name: 'Refresh setup', exact: true }).click()
  const name = await reveal(page, 'S3 artifact storage Bucket')
  await expect(name).toContainText('draft-artifact')
  await expect(name.getByRole('textbox')).toHaveCount(0)
  await expect(
    page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true }),
  ).toHaveCount(0)
  await page.getByRole('button', { name: 'Discard ArtifactStore draft', exact: true }).click()
  await expect(name).toContainText('created-elsewhere')
  expect(calls.some((c) => c.method.startsWith('Create'))).toBe(false)
})
test('actual policy hydration and health polls retain field identity, caret, focus, scroll and exports', async ({
  page,
}) => {
  const { state, release } = await pollingSetup(page, 'present', true)
  await expect(
    page.getByRole('region', { name: 'Policy Advanced Keep', exact: true, includeHidden: true }),
  ).toHaveCount(0)
  release()
  const editor = await policyEditor(page)
  await expect(editor).toHaveValue('actual installed policy')
  await page
    .getByRole('button', { name: 'Show manifests for owning repository', exact: true })
    .click()
  await editor.evaluate((el: HTMLInputElement) => {
    const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!
    const writes: string[] = []
    Object.defineProperty(el, 'value', {
      configurable: true,
      get() {
        return descriptor.get!.call(this)
      },
      set(v: string) {
        writes.push(v)
        descriptor.set!.call(this, v)
      },
    })
    ;(window as any).setupEditor = el
    ;(window as any).setupWrites = writes
    el.focus()
    el.setSelectionRange(2, 6)
    ;(window as any).setupPosition = {
      start: el.selectionStart,
      end: el.selectionEnd,
      scroll: el.scrollLeft,
      page: scrollY,
    }
  })
  for (let i = 0; i < 3; i++) {
    state.policy = { ...state.policy!, resourceVersion: String(i + 2) }
    const release = state.hold(),
      reads = state.reads
    await page.clock.fastForward(10001)
    await expect.poll(() => state.reads).toBe(reads + 1)
    await expect(editor).toHaveValue('actual installed policy')
    await expect(page.getByRole('button', { name: 'Refresh setup', exact: true })).toBeEnabled()
    await expect(page.locator('.page-heading .p-button-loading-icon')).toHaveCount(0)
    release()
    await expect.poll(() => state.completed).toBe(state.reads)
    await page.clock.runFor(20)
    expect(
      await editor.evaluate((el: HTMLInputElement) => {
        const p = (window as any).setupPosition
        return (
          el === (window as any).setupEditor &&
          document.activeElement === el &&
          el.selectionStart === p.start &&
          el.selectionEnd === p.end &&
          el.scrollLeft === p.scroll &&
          scrollY === p.page
        )
      }),
    ).toBe(true)
  }
  expect(await page.evaluate(() => (window as any).setupWrites)).toEqual([])
  await expect(page.getByRole('region', { name: 'Setup manifests', exact: true })).toBeVisible()
  await expect(page.getByText('The policy was changed elsewhere.', { exact: false })).toHaveCount(0)
  expect(state.writes).toEqual([])
})
test('confirmed absence alone hydrates defaults; later default polls never reset object draft', async ({
  page,
}) => {
  const { state, release } = await pollingSetup(page, 'absent', true)
  await expect(
    page.getByRole('region', { name: 'Policy Advanced Keep', exact: true, includeHidden: true }),
  ).toHaveCount(0)
  release()
  const editor = await policyEditor(page)
  await expect(editor).toHaveValue('exact')
  state.defaults = { ...state.defaults, advanced: { keep: 'new defaults' } }
  await healthPoll(page, state)
  await expect(editor).toHaveValue('exact')
  expect(state.writes).toEqual([])
})
test('forbidden initial policy never seeds defaults; later confirmed absence can hydrate', async ({
  page,
}) => {
  const { state } = await pollingSetup(page, 'forbidden')
  await expect(page.getByRole('tabpanel', { name: 'Policy', exact: true })).toContainText(
    'Forbidden',
  )
  await expect(
    page.getByRole('region', { name: 'Policy Advanced Keep', exact: true, includeHidden: true }),
  ).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Review policy save', exact: true })).toBeDisabled()
  state.code = 404
  await healthPoll(page, state)
  await expect(await policyEditor(page)).toHaveValue('exact')
  await expect(page.getByRole('button', { name: 'Review policy save', exact: true })).toBeEnabled()
  expect(state.writes).toEqual([])
})
test('external policy change retains clean draft and open structured comparison until explicit reload', async ({
  page,
}) => {
  const { state } = await pollingSetup(page),
    editor = await policyEditor(page)
  state.policy = {
    ...state.policy!,
    resourceVersion: 'external-2',
    generation: '2',
    spec: { ...state.policy!.spec, advanced: { keep: 'external policy' } },
  }
  await healthPoll(page, state)
  await expect(editor).toHaveValue('actual installed policy')
  await expect(page.getByText('The policy was changed elsewhere.', { exact: false })).toBeVisible()
  const details = page.getByRole('group', { name: 'Compare latest policy', exact: true })
  await page.getByText('Compare latest policy', { exact: true }).click()
  await expect(details).toHaveAttribute('open', '')
  await expect(details).toContainText('external policy')
  state.policy = { ...state.policy, resourceVersion: 'external-3' }
  await healthPoll(page, state)
  await expect(details).toHaveAttribute('open', '')
  await expect(editor).toHaveValue('actual installed policy')
  await page
    .getByRole('button', { name: 'Reload latest policy (discard draft)', exact: true })
    .click()
  await expect(await policyEditor(page)).toHaveValue('external policy')
  await expect(
    page.getByRole('region', { name: 'Latest policy comparison', exact: true }),
  ).toHaveCount(0)
  expect(state.writes).toEqual([])
})
test('structured review freezes across status polls and uses fresh CAS version while preserving baseline', async ({
  page,
}) => {
  const { state } = await pollingSetup(page)
  const field = await preserved(page)
  await field.uncheck()
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  const review = reviewDialog(page),
    value = (await summary(page).textContent())!
  state.policy = { ...state.policy!, resourceVersion: 'status-only-99' }
  await healthPoll(page, state)
  await expect(summary(page)).toHaveText(value)
  let sent: any
  await page.route('**/prokrust.api.v1alpha1.CatalogService/UpdateProkrustPolicy', (route) => {
    sent = route.request().postDataJSON()
    return route.fulfill({
      status: 409,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'aborted', message: 'Policy resource version conflict' }),
    })
  })
  await review.getByRole('button', { name: 'Confirm setup save', exact: true }).click()
  await expect(
    review.getByRole('alert').filter({ hasText: /updating too quickly|resource version conflict/ }),
  ).toContainText(/updating too quickly|resource version conflict/)
  await expect(review).not.toContainText('The policy was changed elsewhere.')
  expect(sent.uid).toBe('default-uid')
  expect(sent.resourceVersion).toBe('status-only-99')
  expect(sent.spec.limits.preserved).toBe(false)
  expect(sent.spec.advanced).toEqual(state.policy.spec.advanced)
  await healthPoll(page, state)
  await expect(summary(page)).toHaveText(value)
  await review.getByRole('button', { name: 'Keep setup draft', exact: true }).click()
  await expect(field).not.toBeChecked()
  await expect(page.getByText('The policy was changed elsewhere.', { exact: false })).toHaveCount(0)
  await page
    .getByRole('button', { name: 'Reload latest policy (discard draft)', exact: true })
    .click()
  await expect(await preserved(page)).toBeChecked()
  await (await preserved(page)).uncheck()
  await page.unroute('**/prokrust.api.v1alpha1.CatalogService/UpdateProkrustPolicy')
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  await review.getByRole('button', { name: 'Confirm setup save', exact: true }).click()
  await expect.poll(() => state.writes.length).toBe(1)
  expect(state.writes[0]!.body.resourceVersion).toBe('status-only-99')
  expect(state.writes[0]!.body.uid).toBe('default-uid')
})
test('replacement during structured review retains draft until explicit identity reload', async ({
  page,
}) => {
  const { state } = await pollingSetup(page),
    editor = await policyEditor(page)
  await editor.fill('my unsaved draft')
  await page
    .getByRole('button', { name: 'Show manifests for owning repository', exact: true })
    .click()
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  const review = reviewDialog(page),
    value = (await summary(page).textContent())!
  state.policy = {
    ...state.policy!,
    uid: 'replacement-uid',
    resourceVersion: 'replacement-version',
    spec: { ...state.policy!.spec, advanced: { keep: 'replacement policy' } },
  }
  await healthPoll(page, state)
  await expect(summary(page)).toHaveText(value)
  await expect(review).toContainText('The policy was replaced elsewhere.')
  await expect(
    review.getByRole('button', { name: 'Confirm setup save', exact: true }),
  ).toBeDisabled()
  await review.getByRole('button', { name: 'Keep setup draft', exact: true }).click()
  await expect(editor).toHaveValue('my unsaved draft')
  await expect(page.getByRole('region', { name: 'Setup manifests', exact: true })).toBeVisible()
  expect(state.writes).toEqual([])
  await page
    .getByRole('button', { name: 'Reload latest policy (discard draft)', exact: true })
    .click()
  await expect(await policyEditor(page)).toHaveValue('replacement policy')
  await (await preserved(page)).uncheck()
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  await review.getByRole('button', { name: 'Confirm setup save', exact: true }).click()
  await expect.poll(() => state.writes.length).toBe(1)
  expect(state.writes[0]!.body.uid).toBe('replacement-uid')
  expect(state.writes[0]!.body.resourceVersion).toBe('replacement-version')
})
test('forbidden and deleted existing policies retain structured draft rather than becoming creation defaults', async ({
  page,
}) => {
  const { state } = await pollingSetup(page),
    editor = await policyEditor(page)
  state.code = 403
  await healthPoll(page, state)
  await expect(editor).toHaveValue('actual installed policy')
  await expect(page.getByRole('button', { name: 'Review policy save', exact: true })).toBeDisabled()
  state.code = 404
  state.policy = undefined
  await healthPoll(page, state)
  await expect(page.getByText('The policy was removed elsewhere.', { exact: false })).toBeVisible()
  await expect(editor).toHaveValue('actual installed policy')
  await expect(page.getByRole('button', { name: 'Review policy save', exact: true })).toBeDisabled()
  expect(state.writes).toEqual([])
  await page
    .getByRole('button', { name: 'Reload latest policy (discard draft)', exact: true })
    .click()
  await expect(await policyEditor(page)).toHaveValue('exact')
  await expect(page.getByRole('tabpanel', { name: 'Policy', exact: true })).toContainText('Missing')
  await expect(page.getByRole('button', { name: 'Review policy save', exact: true })).toBeEnabled()
})
test('a pre-create store read cannot overwrite successful immutable Present state', async ({
  page,
}) => {
  await page.clock.install()
  const calls = await fixture(page)
  await page.getByRole('tab', { name: 'Artifact storage' }).click()
  const region = page.getByRole('tabpanel', { name: 'Artifact storage', exact: true })
  await expect(region).toContainText('Missing')
  let release!: () => void,
    started = false,
    completed = false
  const pending = new Promise<void>((r) => (release = r))
  await page.route('**/prokrust.api.v1alpha1.CatalogService/GetArtifactStore', async (route) => {
    started = true
    await pending
    await route.fulfill({
      status: 404,
      contentType: 'application/json',
      body: JSON.stringify({ code: 'not_found', message: 'Absent at request start' }),
    })
    completed = true
  })
  await page.clock.fastForward(10001)
  await expect.poll(() => started).toBe(true)
  await page.getByRole('tab', { name: 'Artifact storage' }).click()
  await fillArtifactStore(page)
  await page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true }).click()
  await page
    .getByRole('dialog', { name: 'Review ArtifactStore creation', exact: true })
    .getByRole('button', { name: 'Confirm setup save', exact: true })
    .click()
  await expect(region).toContainText('Ready')
  release()
  await expect.poll(() => completed).toBe(true)
  await page.clock.runFor(20)
  await expect(region).toContainText('Ready')
  await expect(region.locator('textarea')).toHaveCount(0)
  await expect(region.getByRole('textbox')).toHaveCount(0)
  await expect(
    page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true }),
  ).toHaveCount(0)
  expect(calls.filter((c) => c.method === 'CreateArtifactStore')).toHaveLength(1)
})
test('health and permissions refresh while structured draft and review remain frozen', async ({
  page,
}) => {
  const { state } = await pollingSetup(page),
    editor = await policyEditor(page)
  state.policy = {
    ...state.policy!,
    resourceVersion: 'health-version',
    status: {
      ...state.policy!.status,
      conditions: [
        {
          type: 'Ready',
          status: 'False',
          observedGeneration: 1,
          reason: 'DependencyChanged',
          message: 'Current dependency needs attention',
        },
      ],
    },
  }
  await healthPoll(page, state)
  await expect(page.getByRole('tabpanel', { name: 'Policy', exact: true })).toContainText(
    'Current dependency needs attention',
  )
  await expect(editor).toHaveValue('actual installed policy')
  await (await preserved(page)).uncheck()
  await page.getByRole('button', { name: 'Review policy save', exact: true }).click()
  const review = reviewDialog(page),
    value = (await summary(page).textContent())!
  state.capability.update = false
  await healthPoll(page, state)
  await expect(
    review.getByRole('button', { name: 'Confirm setup save', exact: true }),
  ).toBeDisabled()
  await expect(summary(page)).toHaveText(value)
  await review.getByRole('button', { name: 'Keep setup draft', exact: true }).click()
  const field = await reveal(page, 'Policy Limits Preserved')
  await expect(field).toContainText('No')
  await expect(field.getByRole('checkbox')).toBeDisabled()
  expect(state.writes).toEqual([])
})

test('clean browser Setup navigation and refresh produce no unhandled application exception', async ({
  page,
}) => {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  await fixture(page)
  await page.getByRole('button', { name: 'Refresh setup', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Workspace', exact: true })).toBeVisible()
  expect(errors).toEqual([])
})

for (const finalMode of ['Secret', 'WorkloadIdentity', 'ADC', 'Federation'] as const) {
  test(`ArtifactStore creates only the selected ${finalMode} authentication fields`, async ({
    page,
  }) => {
    const calls = await fixture(page)
    await page.getByRole('tab', { name: 'Artifact storage' }).click()
    const choose = async (name: string, option: string) => {
      await page.getByRole('combobox', { name, exact: true }).click()
      await page.getByRole('option', { name: option, exact: true }).click()
    }
    const input = (name: string) => page.getByRole('textbox', { name, exact: true })
    const review = page.getByRole('button', { name: 'Review ArtifactStore creation', exact: true })
    const arn = 'arn:aws:iam::123456789012:role/artifacts'
    let expected: object
    if (finalMode === 'Secret' || finalMode === 'WorkloadIdentity') {
      await fillArtifactStore(page)
      await choose('Authentication', 'Workload identity')
      await expect(input('Secret name')).toHaveCount(0)
      await expect(review).toBeDisabled()
      await choose('Provider', 'EKSPodIdentity')
      await input('IAM role ARN').fill(arn)
      await expect(review).toBeDisabled()
      await input('Service account name').fill('artifact-writer')
      expected = {
        type: 'WorkloadIdentity',
        workloadIdentity: { provider: 'EKSPodIdentity', roleArn: arn },
      }
      if (finalMode === 'Secret') {
        await choose('Authentication', 'Kubernetes Secret')
        await expect(input('IAM role ARN')).toHaveCount(0)
        await expect(input('Service account name')).toHaveCount(0)
        await input('Secret name').fill('artifact-secret')
        await page.getByText('Secret key mapping', { exact: true }).click()
        await page
          .getByRole('checkbox', { name: 'Use session token key AWS_SESSION_TOKEN' })
          .check()
        await choose('Access key names', 'accessKeyId / secretAccessKey')
        expected = {
          type: 'Secret',
          secretRef: {
            name: 'artifact-secret',
            accessKeyIdKey: 'accessKeyId',
            secretAccessKeyKey: 'secretAccessKey',
            sessionTokenKey: 'sessionToken',
          },
        }
      }
    } else {
      await choose('Artifact storage backend', 'GCS')
      await input('GCS artifact storage Bucket').fill('fixture')
      await input('GCS artifact storage Prefix').fill('work/')
      await expect(review).toBeEnabled()
      await input('Service account name').fill('artifact-writer')
      await choose('Authentication', 'Workload identity federation')
      await expect(review).toBeDisabled()
      await input('Audience').fill('identity-pool')
      await input('ConfigMap name').fill('external-account')
      await expect(review).toBeDisabled()
      await input('ConfigMap key').fill('config.json')
      expected = {
        federation: {
          audience: 'identity-pool',
          configMapRef: { name: 'external-account' },
          configKey: 'config.json',
        },
      }
      if (finalMode === 'ADC') {
        await choose('Authentication', 'Application Default Credentials')
        await expect(input('Audience')).toHaveCount(0)
        expected = {}
      }
    }
    await review.click()
    await page
      .getByRole('dialog', { name: 'Review ArtifactStore creation' })
      .getByRole('button', { name: 'Confirm setup save' })
      .click()
    await expect.poll(() => calls.some((c) => c.method === 'CreateArtifactStore')).toBe(true)
    const { storage } = calls.find((c) => c.method === 'CreateArtifactStore')!.body.spec
    const config = storage[storage.backend.toLowerCase()]
    expect(config.auth).toEqual(expected)
    if (finalMode === 'Secret') expect(config).not.toHaveProperty('serviceAccountName')
    else expect(config.serviceAccountName).toBe('artifact-writer')
  })
}
