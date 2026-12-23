import { reactive } from 'vue'
import { LicensingService } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/licensing_pb'
import { ProviderCatalogService } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import {
  createClient,
  createContextKey,
  createContextValues,
  ConnectError,
  Code,
  type CallOptions,
} from '@connectrpc/connect'
import { createConnectTransport } from '@connectrpc/connect-web'
import {
  CatalogService,
  TrainingService,
  PredictionService,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'

type BrowserIdentity = {
  provider: string
  issuer: string
  subject: string
  email: string | null
  groups: string[]
}
type WorkspaceInfo = { namespace: string; workspace_title?: string | null }
type AccessContext = WorkspaceInfo & {
  id: string
  service_account: string
  display_name?: string | null
}
type LicensePermission = 'license_report' | 'license_activation'
type InstallationPermissions = Partial<Record<LicensePermission, boolean>>
type OidcSession = {
  installation_permissions?: InstallationPermissions
  identity: BrowserIdentity
  contexts: AccessContext[]
  expires_in_seconds: number
}
type OidcProvider = { id: string; login_url: string }

const contextKey = 'prokrust.accessContext.v1'
export const session = reactive({
  installationPermissions: {} as InstallationPermissions,
  providers: null as OidcProvider[] | null,
  identity: null as BrowserIdentity | null,
  contexts: [] as AccessContext[],
  contextId: '',
  accessNotice: '',
  draftOwner: '',
  namespace: '',
  workspaceTitle: '',
  token: '',
  cookieSession: false,
  epoch: 0,
  query: '',
  recentQueries: [] as { name: string; uid: string; title: string }[],
  snapshot: '',
  model: '',
})
let lifetime = new AbortController()
let authIntent = 0
let accessRefreshRevision = 0
let expiration: ReturnType<typeof setTimeout> | undefined
function resetWorkspace(namespace = '') {
  lifetime.abort()
  lifetime = new AbortController()
  Object.assign(session, {
    namespace,
    workspaceTitle: '',
    contextId: '',
    query: '',
    recentQueries: [],
    snapshot: '',
    model: '',
    epoch: session.epoch + 1,
  })
}
function rememberContext(id?: string) {
  try {
    if (id !== undefined) {
      if (id) sessionStorage.setItem(contextKey, id)
      else sessionStorage.removeItem(contextKey)
      return
    }
    return sessionStorage.getItem(contextKey) || ''
  } catch {
    // Access remains usable when browser storage is disabled.
    return ''
  }
}
export function selectAccessContext(id: string) {
  const context = session.contexts.find((value) => value.id === id)
  if (!session.identity || !context) return false
  if (session.contextId !== id) {
    resetWorkspace(context.namespace)
    session.contextId = id
    session.token = '@cookie-session'
    session.accessNotice = ''
    rememberContext(id)
  }
  return true
}
export const workspaceDraftScope = () =>
  session.contextId ? `${session.draftOwner}.${session.contextId}` : ''

let authQueue: Promise<unknown> = Promise.resolve()
function authOperation<T>(action: () => Promise<T>): Promise<T> {
  const operation = authQueue.then(action, action)
  authQueue = operation.then(
    () => undefined,
    () => undefined,
  )
  return operation
}
export function disconnect() {
  authIntent++
  clearTimeout(expiration)
  resetWorkspace()
  Object.assign(session, {
    token: '',
    cookieSession: false,
    identity: null,
    installationPermissions: {},
    contexts: [],
    accessNotice: '',
    draftOwner: '',
  })
}
export function connect(namespace: string, token: string, workspaceTitle?: string | null) {
  if (!/^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/.test(namespace) || namespace.length > 63)
    throw new Error('Enter a valid Kubernetes namespace.')
  if (!token.trim() || /\s/.test(token.trim()))
    throw new Error('Enter the token only, without the Bearer prefix.')
  disconnect()
  session.namespace = namespace
  session.workspaceTitle = workspaceTitle?.trim() || ''
  session.token = token.trim()
}
function clearWorkspaceDrafts() {
  try {
    if (typeof sessionStorage !== 'undefined') {
      for (let i = sessionStorage.length - 1; i >= 0; i--) {
        const key = sessionStorage.key(i)
        if (key?.startsWith('prokrust.workspaceDraft.v1.')) sessionStorage.removeItem(key)
      }
    }
  } catch {
    /* Browser storage may be disabled; authentication remains usable. */
  }
  if (typeof window !== 'undefined')
    window.dispatchEvent(new Event('prokrust-workspace-drafts-cleared'))
}
// Serialize cookie-changing operations so late login/restore responses cannot
// resurrect a disconnected session or revoke a newer login.
async function revokeBrowserSession(): Promise<void> {
  const response = await fetch('/auth/session', {
    method: 'DELETE',
    credentials: 'same-origin',
    headers: { 'X-Prokrust-CSRF': '1' },
  })
  if (response.status === 501) return
  if (!response.ok)
    throw new Error('Server logout failed. Retry Disconnect before sharing this browser.')
}
export function connectBrowser(namespace: string, token: string): Promise<void> {
  const intent = ++authIntent
  return authOperation(async () => {
    if (intent !== authIntent) return
    if (!/^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/.test(namespace) || namespace.length > 63)
      throw new Error('Enter a valid Kubernetes namespace.')
    const bearer = token.trim()
    if (!bearer || /\s/.test(bearer))
      throw new Error('Enter the token only, without the Bearer prefix.')
    if (session.providers !== null) {
      const response = await fetch('/auth/service-account/verify', {
        method: 'POST',
        credentials: 'omit',
        cache: 'no-store',
        redirect: 'error',
        headers: {
          'Content-Type': 'application/json',
          'X-Prokrust-CSRF': '1',
          Authorization: `Bearer ${bearer}`,
        },
        body: JSON.stringify({ namespace }),
      })
      if (intent !== authIntent) return
      if (response.status === 401)
        throw new Error('The service account token is invalid or expired.')
      if (response.status === 403)
        throw new Error('Access denied while verifying the service account token.')
      if (!response.ok) throw new Error('Service account verification is unavailable. Try again.')
      const verified = (await response.json()) as WorkspaceInfo
      if (intent !== authIntent) return
      if (verified.namespace !== namespace)
        throw new Error('The verified namespace does not match the requested workspace.')
      clearWorkspaceDrafts()
      connect(namespace, bearer, verified.workspace_title)
      return
    }
    if (location.protocol !== 'https:') {
      clearWorkspaceDrafts()
      connect(namespace, bearer)
      return
    }
    const response = await fetch('/auth/session', {
      method: 'POST',
      credentials: 'same-origin',
      headers: {
        'Content-Type': 'application/json',
        'X-Prokrust-CSRF': '1',
        Authorization: `Bearer ${bearer}`,
      },
      body: JSON.stringify({ namespace }),
    })
    if (response.status === 501) {
      if (intent === authIntent) {
        clearWorkspaceDrafts()
        connect(namespace, bearer)
      }
      return
    }
    if (!response.ok)
      throw new Error('Could not establish workspace session. Check credentials or retry.')
    if (intent !== authIntent) {
      await revokeBrowserSession()
      return
    }
    const current = (await response.json()) as WorkspaceInfo
    if (intent !== authIntent) {
      await revokeBrowserSession()
      return
    }
    if (current.namespace !== namespace) {
      await revokeBrowserSession()
      throw new Error('Workspace session namespace mismatch.')
    }
    clearWorkspaceDrafts()
    disconnect()
    session.namespace = namespace
    session.workspaceTitle = current.workspace_title?.trim() || ''
    session.cookieSession = true
    session.token = '@cookie-session'
  })
}
export async function discoverBrowserProviders() {
  const response = await fetch('/auth/providers', {
    credentials: 'same-origin',
    cache: 'no-store',
  })
  if (
    [404, 405, 501].includes(response.status) ||
    (location.protocol !== 'https:' && response.headers.get('content-type')?.includes('text/html'))
  )
    return
  if (!response.ok) throw new Error('Sign-in providers are temporarily unavailable. Try again.')
  const current = (await response.json()) as { providers: OidcProvider[] }
  session.providers = current.providers.filter(
    ({ id, login_url }) => /^[a-z0-9_-]{1,63}$/i.test(id) && login_url === `/auth/login/${id}`,
  )
}
async function readBrowserSession() {
  return fetch('/auth/session', { credentials: 'same-origin', cache: 'no-store' })
}
export function restoreBrowserSession(): Promise<void> {
  const intent = ++authIntent
  return authOperation(async () => {
    if (intent !== authIntent || (location.protocol !== 'https:' && !session.providers)) return
    const response = await readBrowserSession()
    if (intent !== authIntent || [401, 404, 501].includes(response.status)) return
    if (!response.ok) throw new Error('Workspace session could not be restored. Try again.')
    const current = (await response.json()) as OidcSession | WorkspaceInfo
    if (intent !== authIntent) return
    if ('identity' in current) {
      const owner = new TextEncoder().encode(
        JSON.stringify([current.identity.issuer, current.identity.subject]),
      )
      const digest = await crypto.subtle.digest('SHA-256', owner)
      if (intent !== authIntent) return
      disconnect()
      session.draftOwner = Array.from(new Uint8Array(digest), (value) =>
        value.toString(16).padStart(2, '0'),
      ).join('')
      session.installationPermissions = current.installation_permissions || {}
      session.identity = current.identity
      session.cookieSession = true
      session.contexts = current.contexts
      const remembered = rememberContext()
      if (remembered) {
        if (!selectAccessContext(remembered))
          session.accessNotice =
            'Your previous workspace access is no longer available. Choose an authorized context.'
      } else if (current.contexts.length === 1) {
        selectAccessContext(current.contexts[0]!.id)
      }
      expiration = setTimeout(expireBrowserSession, current.expires_in_seconds * 1000)
      return
    }
    if (!current.namespace) return
    disconnect()
    session.namespace = current.namespace
    session.workspaceTitle = current.workspace_title?.trim() || ''
    session.cookieSession = true
    session.token = '@cookie-session'
  })
}
function expireBrowserSession() {
  disconnect()
  session.accessNotice = 'Your session ended. Sign in again.'
}
async function reloadAccessContexts(expectedEpoch: number) {
  const intent = authIntent
  const revision = ++accessRefreshRevision
  const isCurrent = () =>
    session.epoch === expectedEpoch && authIntent === intent && accessRefreshRevision === revision
  const response = await readBrowserSession()
  if (!isCurrent()) return
  if (response.status === 401) {
    expireBrowserSession()
    return
  }
  if (!response.ok) throw new Error('Workspace access could not be refreshed. Try again.')
  const current = (await response.json()) as OidcSession
  if (!isCurrent()) return
  if (
    current.identity.issuer !== session.identity?.issuer ||
    current.identity.subject !== session.identity?.subject ||
    current.identity.provider !== session.identity?.provider
  ) {
    expireBrowserSession()
    return
  }
  session.installationPermissions = current.installation_permissions || {}
  session.identity = current.identity
  session.contexts = current.contexts
  clearTimeout(expiration)
  expiration = setTimeout(expireBrowserSession, current.expires_in_seconds * 1000)
  if (session.contextId && !current.contexts.some(({ id }) => id === session.contextId))
    revokeAccessContext(current.contexts)
}
export async function refreshAccessContexts() {
  await reloadAccessContexts(session.epoch)
}
function revokeAccessContext(contexts?: AccessContext[]) {
  resetWorkspace()
  session.token = ''
  session.contexts = contexts || []
  session.accessNotice = 'Workspace access changed. Choose an authorized context to continue.'
  if (contexts) return
  const epoch = session.epoch
  void reloadAccessContexts(epoch).catch(() => {
    if (epoch === session.epoch)
      session.accessNotice = 'Workspace access changed. Refresh access to view eligible contexts.'
  })
}
export function disconnectBrowser(): Promise<void> {
  const intent = ++authIntent
  return authOperation(async () => {
    if (intent !== authIntent) return
    // Retain connected state on failure, allowing an explicit retry. Never claim
    // server logout succeeded while its HttpOnly cookie can still restore.
    if (
      session.cookieSession ||
      session.identity ||
      (location.protocol === 'https:' && !session.token)
    )
      await revokeBrowserSession()
    if (intent === authIntent) {
      clearWorkspaceDrafts()
      rememberContext('')
      disconnect()
    }
  })
}
export function options(signal?: AbortSignal): CallOptions {
  if (!session.token) throw new Error('Connect to a namespace first.')
  return {
    headers: session.cookieSession
      ? {
          'X-Prokrust-CSRF': '1',
          ...(session.contextId ? { 'X-Prokrust-Context': session.contextId } : {}),
        }
      : { Authorization: `Bearer ${session.token}` },
    signal: signal ? AbortSignal.any([signal, lifetime.signal]) : lifetime.signal,
  }
}
const installationCall = createContextKey<LicensePermission | undefined>(undefined)

export function licenseOptions(permission: LicensePermission, signal: AbortSignal): CallOptions {
  // Existing workspace and bearer sessions can still authorize installation reads through RBAC.
  if (!session.identity || session.installationPermissions[permission] !== true)
    return options(signal)
  return {
    headers: { 'X-Prokrust-CSRF': '1' },
    signal: AbortSignal.any([signal, lifetime.signal]),
    contextValues: createContextValues().set(installationCall, permission),
  }
}
const transport = createConnectTransport({
  baseUrl: typeof location === 'undefined' ? 'http://localhost' : location.origin,
  useBinaryFormat: false,
  interceptors: [
    (next) => async (request) => {
      const epoch = session.epoch
      const context = request.header.get('X-Prokrust-Context') || ''
      const permission = request.contextValues.get(installationCall)
      const assertCurrent = () => {
        const authorized = permission
          ? session.installationPermissions[permission] === true && !context
          : context === session.contextId
        if (request.signal?.aborted || epoch !== session.epoch || !authorized)
          throw new ConnectError('Workspace context changed.', Code.Canceled)
      }
      const handleError = (error: unknown) => {
        assertCurrent()
        const cause = ConnectError.from(error)
        if (permission && cause.code === Code.PermissionDenied)
          void refreshAccessContexts().catch(() => {})
        if (session.cookieSession && cause.code === Code.Unauthenticated) expireBrowserSession()
        if (
          context &&
          cause.code === Code.PermissionDenied &&
          cause.rawMessage === 'context_revoked'
        )
          revokeAccessContext()
        if (
          request.stream &&
          session.contextId &&
          [Code.Unavailable, Code.Internal, Code.Unknown].includes(cause.code)
        )
          void refreshAccessContexts().catch(() => {})
        throw error
      }
      assertCurrent()
      try {
        const response = await next(request)
        assertCurrent()
        if (!response.stream) return response
        return {
          ...response,
          message: {
            async *[Symbol.asyncIterator]() {
              try {
                for await (const message of response.message) {
                  assertCurrent()
                  yield message
                }
                assertCurrent()
              } catch (error) {
                handleError(error)
              }
            },
          },
        }
      } catch (error) {
        return handleError(error)
      }
    },
  ],
})
export const licensing = createClient(LicensingService, transport)
export const providerCatalog = createClient(ProviderCatalogService, transport)

async function sessionJson(path: string, payload: object, signal?: AbortSignal) {
  const scope = options(signal)
  const epoch = session.epoch
  const headers = new Headers(scope.headers)
  headers.set('Content-Type', 'application/json')
  headers.set('Connect-Protocol-Version', '1')
  const response = await fetch(path, {
    method: 'POST',
    headers,
    signal: scope.signal,
    credentials: 'same-origin',
    cache: 'no-store',
    redirect: 'error',
    body: JSON.stringify(payload),
  })
  const body = await response.json().catch(() => null)
  if (scope.signal?.aborted || epoch !== session.epoch)
    throw new ConnectError('Workspace context changed.', Code.Canceled)
  if (!response.ok) {
    if (session.cookieSession && (response.status === 401 || body?.code === 'unauthenticated'))
      expireBrowserSession()
    if (session.contextId && body?.message === 'context_revoked') revokeAccessContext()
  }
  return { response, body }
}

/** Platform profile service uses canonical Connect JSON and exact string counters. */
export async function profileRpc<T>(
  method: 'StartTableProfile' | 'GetTableProfile' | 'CancelTableProfile',
  payload: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<T> {
  const { response, body } = await sessionJson(
    '/prokrust.profile.v1.TableProfileService/' + method,
    payload,
    signal,
  )
  if (!response.ok) throw new Error(body?.message || 'Profile request failed.')
  if (!body || typeof body !== 'object') throw new Error('Profile response was invalid.')
  return body as T
}

export async function playgroundRpc<T>(
  method: 'Describe' | 'Predict',
  payload: object,
  signal: AbortSignal,
  progress: (message: string) => void,
): Promise<T> {
  const scope = options(signal).signal!
  for (let attempt = 0; ; attempt++) {
    scope.throwIfAborted()
    const { response, body } = await sessionJson(
      '/prokrust.api.v1alpha1.PlaygroundService/' + method,
      payload,
      scope,
    )
    if (response.ok) {
      if (!body || typeof body !== 'object') throw new Error('Invalid playground response.')
      return body as T
    }
    const warming = response.status === 503 && body?.code === 'TEMPORAL_INDEX_WARMING'
    const busy = response.status === 429 && body?.code === 'INFERENCE_OVERLOADED'
    const seconds = Number(response.headers.get('Retry-After') ?? 2)
    if (
      (!warming && !busy) ||
      attempt >= 2 ||
      !Number.isInteger(seconds) ||
      seconds < 0 ||
      seconds > 10
    )
      throw new Error(body?.message || 'Playground request failed. Please try again.')
    progress(
      (warming ? 'Warming the temporal index.' : 'Endpoint busy.') +
        ' Retrying in ' +
        seconds +
        's…',
    )
    await new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, seconds * 1000)
      scope.addEventListener(
        'abort',
        () => {
          clearTimeout(timer)
          resolve()
        },
        { once: true },
      )
    })
  }
}

export const catalog = createClient(CatalogService, transport)
export const training = createClient(TrainingService, transport)
export const prediction = createClient(PredictionService, transport)
export type Kind =
  | 'Table'
  | 'Graph'
  | 'SnapshotBuild'
  | 'TableSnapshot'
  | 'GraphSnapshot'
  | 'SnapshotPreparation'
  | 'PredictionQuery'
  | 'TrainingRun'
  | 'TrainingStudy'
  | 'Model'
  | 'PredictionRun'
  | 'InferenceEndpoint'
type ResourceApi = {
  list: typeof catalog.listTables
  get: typeof catalog.getTable
  create?: typeof catalog.createTable
  update?: typeof catalog.updateTable
  watch?: typeof catalog.watchTableSnapshot
  remove?: typeof catalog.deleteTable
  cancel?: typeof catalog.cancelTableSnapshot
  targets?: typeof catalog.listTableSnapshotLogTargets
  logs?: typeof catalog.streamTableSnapshotLogs
}
export const resourceApi: Record<Kind, ResourceApi> = {
  Table: {
    remove: catalog.deleteTable,
    list: catalog.listTables,
    get: catalog.getTable,
    create: catalog.createTable,
    update: catalog.updateTable,
  },
  Graph: {
    remove: catalog.deleteGraph,
    list: catalog.listGraphs,
    get: catalog.getGraph,
    create: catalog.createGraph,
    update: catalog.updateGraph,
  },
  SnapshotBuild: {
    list: catalog.listSnapshotBuilds,
    get: catalog.getSnapshotBuild,
    create: catalog.createSnapshotBuild,
    remove: catalog.deleteSnapshotBuild,
    watch: catalog.watchSnapshotBuild,
    cancel: async (req, opts) => {
      const result = await catalog.cancelSnapshotBuild(req, opts)
      if (result.disposition === 3)
        throw new Error('Build is committing its publication; cancellation is too late.')
      if (!result.resource) throw new Error('Cancellation response omitted the build identity.')
      return result.resource
    },
    targets: catalog.listSnapshotBuildLogTargets,
    logs: catalog.streamSnapshotBuildLogs,
  },
  TableSnapshot: {
    remove: catalog.deleteTableSnapshot,
    list: catalog.listTableSnapshots,
    get: catalog.getTableSnapshot,
    create: catalog.createTableSnapshot,
    watch: catalog.watchTableSnapshot,
    cancel: catalog.cancelTableSnapshot,
    targets: catalog.listTableSnapshotLogTargets,
    logs: catalog.streamTableSnapshotLogs,
  },
  SnapshotPreparation: {
    list: catalog.listSnapshotPreparations,
    get: catalog.getSnapshotPreparation,
    create: catalog.createSnapshotPreparation,
    remove: catalog.deleteSnapshotPreparation,
    cancel: catalog.cancelSnapshotPreparation,
  },
  GraphSnapshot: {
    remove: catalog.deleteGraphSnapshot,
    list: catalog.listGraphSnapshots,
    get: catalog.getGraphSnapshot,
    create: catalog.createGraphSnapshot,
    watch: catalog.watchGraphSnapshot,
    cancel: catalog.cancelGraphSnapshot,
    targets: catalog.listGraphSnapshotLogTargets,
    logs: catalog.streamGraphSnapshotLogs,
  },
  PredictionQuery: {
    remove: catalog.deletePredictionQuery,
    list: catalog.listPredictionQueries,
    get: catalog.getPredictionQuery,
    create: catalog.createPredictionQuery,
    update: catalog.updatePredictionQuery,
  },
  TrainingRun: {
    remove: training.deleteTrainingRun,
    list: training.listTrainingRuns,
    get: training.getTrainingRun,
    create: training.createTrainingRun,
    watch: training.watchTrainingRun,
    cancel: training.cancelTrainingRun,
    targets: training.listTrainingRunLogTargets,
    logs: training.streamTrainingRunLogs,
  },
  TrainingStudy: {
    remove: training.deleteTrainingStudy,
    list: training.listTrainingStudies,
    get: training.getTrainingStudy,
    create: training.createTrainingStudy,
    watch: training.watchTrainingStudy,
    cancel: training.cancelTrainingStudy,
  },
  Model: { list: training.listModels, get: training.getModel },
  PredictionRun: {
    remove: prediction.deletePredictionRun,
    list: prediction.listPredictionRuns,
    get: prediction.getPredictionRun,
    create: prediction.createPredictionRun,
    watch: prediction.watchPredictionRun,
    cancel: prediction.cancelPredictionRun,
    targets: prediction.listPredictionRunLogTargets,
    logs: prediction.streamPredictionRunLogs,
  },
  InferenceEndpoint: {
    remove: prediction.deleteInferenceEndpoint,
    list: prediction.listInferenceEndpoints,
    get: prediction.getInferenceEndpoint,
    create: prediction.createInferenceEndpoint,
    update: prediction.updateInferenceEndpoint,
    watch: prediction.watchInferenceEndpoint,
  },
}
export function errorText(error: unknown) {
  const e = ConnectError.from(error)
  if (
    e.code === Code.InvalidArgument &&
    e.rawMessage.trimEnd() === 'Configuration does not match schema at'
  )
    return 'The connector rejected this configuration. Check the required fields for the selected type.'
  const hints: Partial<Record<Code, string>> = {
    [Code.Unauthenticated]: session.providers
      ? 'Session missing or expired. Sign in again.'
      : 'Token missing or expired. Disconnect and connect again.',
    [Code.PermissionDenied]: session.providers
      ? 'The selected ServiceAccount does not have permission for this action.'
      : 'Your token does not have permission for this action.',
    [Code.ResourceExhausted]:
      'The API read or output limit was reached. Try again after other reads finish; large row groups may exceed the source preview budget.',
    [Code.FailedPrecondition]: 'The operation prerequisites are not satisfied.',
    [Code.AlreadyExists]:
      'This name already exists. Keep editing and choose a different name; retry does not overwrite it.',
    [Code.NotFound]: 'Resource or live Pod logs no longer available.',
    [Code.DataLoss]: 'Artifact integrity verification failed. No content was accepted.',
  }
  return hints[e.code] ? `${hints[e.code]} ${e.rawMessage}` : e.rawMessage
}
