<script setup lang="ts">
import PodPlacement from '../components/PodPlacement.vue'
import { placementName, setPlacement, workspacePlacementKey } from '../placement'
import { protectContextDraft } from '../context-drafts'
import { computed, onScopeDispose, provide, ref, shallowRef } from 'vue'
import {
  onBeforeRouteLeave,
  onBeforeRouteUpdate,
  useRoute,
  useRouter,
  type RouteLocationNormalized,
} from 'vue-router'
import { Code, ConnectError } from '@connectrpc/connect'
import Button from 'primevue/button'
import StatusGlyph from '../components/StatusGlyph.vue'
import UiIcon from '../components/UiIcon.vue'
import RefreshButton from '../components/RefreshButton.vue'
import Dialog from 'primevue/dialog'
import Select from 'primevue/select'
import ArtifactStorageAuthentication from '../components/ArtifactStorageAuthentication.vue'
import { secretAuth, storageAuthComplete } from '../artifact-storage'
import StructuredFields from '../components/StructuredFields.vue'
import StructuredDiff from '../components/StructuredDiff.vue'
import { policySchema, artifactStoreSchema } from '../config-schemas'
import { cloneObject, sameObject } from '../object-draft'
import { updateWithBaseline, DefinitionConflict } from '../definition-update'
import Message from 'primevue/message'
import FieldHelp from '../components/FieldHelp.vue'
import ResourceHealth from '../components/ResourceHealth.vue'
import DeleteResource from '../components/DeleteResource.vue'
import BallistaSetup from '../components/BallistaSetup.vue'
import { catalog, options, session, errorText } from '../api'
import { array, object, text, json, field } from '../resources'
import { changedSpecFields, frozenDefinition } from '../table-definition'
import type { JsonObject } from '@bufbuild/protobuf'
import type {
  Resource,
  GetNamespaceSetupResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute()
const router = useRouter()
const tabs = [
  { id: 'storage', label: 'Artifact storage', icon: 'data' },
  { id: 'policy', label: 'Policy', icon: 'book' },
  { id: 'ballista', label: 'Ballista', icon: 'cube' },
] as const
type SettingsTab = (typeof tabs)[number]['id']
function tabFor(location: RouteLocationNormalized): SettingsTab {
  return (
    tabs.find(({ id }) => id === location.params.settingsTab)?.id ??
    tabs.find(({ id }) => id === location.query.tab)?.id ??
    tabs.find(({ id }) => `#${id}` === location.hash)?.id ??
    'storage'
  )
}
const activeTab = computed(() => tabFor(route))
function selectTab(tab: SettingsTab) {
  if (tab === activeTab.value) return
  const { tab: _legacyTab, ...query } = route.query
  void router.push({ path: `/settings/workspace/${tab}`, query })
}
function handleTabKey(event: KeyboardEvent) {
  if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return
  const buttons = Array.from(
    (event.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>('[role="tab"]'),
  )
  const current = buttons.indexOf(event.target as HTMLButtonElement)
  const next =
    event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? buttons.length - 1
        : (current + (event.key === 'ArrowRight' ? 1 : -1) + buttons.length) % buttons.length
  event.preventDefault()
  buttons[next]?.focus()
  buttons[next]?.click()
}
const setup = shallowRef<GetNamespaceSetupResponse>(),
  policy = shallowRef<Resource>(),
  policyHealth = shallowRef<Resource>(),
  store = shallowRef<Resource>(),
  latestPolicy = shallowRef<Resource>()
type StorageBackend = 'S3' | 'GCS'
function storageDefaults(backend: StorageBackend): JsonObject {
  if (backend === 'GCS') return { bucket: '', prefix: '', auth: {} }
  return {
    bucket: '',
    prefix: '',
    region: 'us-east-1',
    forcePathStyle: true,
    tls: { verify: true },
    auth: secretAuth(),
  }
}
const storageDrafts: Partial<Record<StorageBackend, JsonObject>> = {}
const policyDraft = ref<JsonObject>({}),
  policyBaseline = ref<JsonObject>({}),
  storeDraft = ref<JsonObject>({
    storage: { backend: 'S3', s3: storageDefaults('S3') },
    publication: 'ManifestLast',
    retentionPolicy: 'Retain',
  })
const policyState = ref('Not loaded'),
  storeState = ref('Not loaded'),
  error = ref(''),
  loadError = ref(''),
  loading = ref(false),
  saving = ref(false),
  review = shallowRef<{
    kind: 'policy' | 'store'
    baseline?: Resource
    spec: JsonObject
    uid?: string
    resourceVersion?: string
  }>(),
  showManifest = ref(false)
provide(workspacePlacementKey, {
  policy: computed(() =>
    policyState.value === 'Present' ? object(field(policyHealth.value?.status, 'placement')) : {},
  ),
  problem: computed(() =>
    ['Forbidden', 'Authorization unknown', 'Read failed'].includes(policyState.value)
      ? policyState.value
      : '',
  ),
  refreshPlacement: () => load('refresh'),
})

const policyInitialized = ref(false)
let policyRevision = 0
let storeRevision = 0
let activeLoad: Promise<void> | undefined
const controller = new AbortController()
const namespace = session.namespace
const policySpec = computed(() => policyDraft.value),
  storeSpec = computed(() => storeDraft.value)
const storeBaseline = ref<JsonObject>(cloneObject(storeDraft.value))
const policyDirty = computed(() => !sameObject(policyDraft.value, policyBaseline.value))
const storeDirty = computed(() => !sameObject(storeDraft.value, storeBaseline.value))
const ballistaDirty = ref(false)
const tabDrafts = { storage: storeDirty, policy: policyDirty, ballista: ballistaDirty }
const dirty = computed(() => policyDirty.value || storeDirty.value || ballistaDirty.value)
onBeforeRouteUpdate((to, from) => {
  const previous = tabFor(from)
  return (
    previous === tabFor(to) ||
    (!saving.value &&
      (!tabDrafts[previous].value ||
        window.confirm('Switch tabs and keep unsaved settings edits?')))
  )
})
onBeforeRouteLeave(() => !dirty.value || window.confirm('Discard unsaved namespace setup draft?'))
function managedResource(resource: Resource | undefined) {
  return (
    !!resource &&
    (!!resource.annotations['meta.helm.sh/release-name'] ||
      !!resource.annotations['argocd.argoproj.io/tracking-id'] ||
      !!resource.labels['argocd.argoproj.io/instance'] ||
      resource.labels['app.kubernetes.io/managed-by'] === 'Helm')
  )
}
const managed = computed(() => [policy.value, policyHealth.value].some(managedResource))
const policyNotice = computed(() => {
  if (latestPolicy.value) {
    if (!policy.value) return 'A policy was created elsewhere.'
    return policy.value.uid === latestPolicy.value.uid
      ? 'The policy was changed elsewhere.'
      : 'The policy was replaced elsewhere.'
  }
  return policy.value && policyState.value === 'Absent' ? 'The policy was removed elsewhere.' : ''
})
const canSavePolicy = computed(
  () =>
    !!policySpec.value &&
    !!field(policySpec.value, 'execution.contractVersion') &&
    !!field(policySpec.value, 'execution.release.lock') &&
    !!field(policySpec.value, 'execution.images') &&
    !managed.value &&
    !policyNotice.value &&
    setup.value?.prokrustPolicy?.known &&
    (policy.value
      ? setup.value.prokrustPolicy.update && policyState.value === 'Present' && policyDirty.value
      : setup.value.prokrustPolicy.create && policyState.value === 'Absent'),
)
const storageBackend = computed<StorageBackend>(() =>
  field(storeSpec.value, 'storage.backend') === 'GCS' ? 'GCS' : 'S3',
)
const storageKey = computed(() => (storageBackend.value === 'GCS' ? 'gcs' : 's3'))
function locationFields<T>(source: Record<string, T>) {
  return Object.fromEntries(
    Object.entries(source).filter(([key]) => key !== 'auth' && key !== 'serviceAccountName'),
  )
}
const storageSchema = computed(() => {
  const schema = artifactStoreSchema.properties?.storage?.properties?.[storageKey.value]
  if (!schema) return
  const properties = locationFields(schema.properties || {})
  if (properties.forcePathStyle) {
    properties.forcePathStyle = {
      ...properties.forcePathStyle,
      description:
        'Use endpoint/bucket/key for S3 requests. Clear this option to use bucket.endpoint/key.',
    }
  }
  return { ...schema, properties }
})
const storageConfig = computed<JsonObject>({
  get: () => object(field(storeSpec.value, 'storage.' + storageKey.value)),
  set: (value) => {
    storeDraft.value = {
      ...storeDraft.value,
      storage: { backend: storageBackend.value, [storageKey.value]: value },
    }
  },
})
const locationConfig = computed<JsonObject>({
  get: () => locationFields(storageConfig.value),
  set: (value) => {
    const { auth, serviceAccountName } = storageConfig.value
    storageConfig.value = {
      ...value,
      ...(auth !== undefined && { auth }),
      ...(serviceAccountName !== undefined && { serviceAccountName }),
    }
  },
})
const canSaveStore = computed(
  () =>
    !!text(storageConfig.value.bucket).trim() &&
    !!text(storageConfig.value.prefix).trim() &&
    (storageBackend.value === 'GCS' || !!text(storageConfig.value.region).trim()) &&
    storageAuthComplete(storageBackend.value, storageConfig.value) &&
    !store.value &&
    storeState.value === 'Absent' &&
    setup.value?.artifactStore?.known &&
    setup.value.artifactStore.create,
)
const storeAdditionalSchema = {
  ...artifactStoreSchema,
  properties: Object.fromEntries(
    Object.entries(artifactStoreSchema.properties || {}).filter(([key]) => key !== 'storage'),
  ),
  required: artifactStoreSchema.required?.filter((key) => key !== 'storage'),
}
const storeAdditionalDraft = computed({
  get: () =>
    Object.fromEntries(
      Object.entries(storeDraft.value).filter(([key]) => key !== 'storage'),
    ) as JsonObject,
  set: (value: JsonObject) => {
    storeDraft.value = { ...value, storage: storeDraft.value.storage! }
  },
})
const rules = computed(() =>
  array(field(policySpec.value, 'authorization.connections.rules')).map(object),
)
const admittedArtifacts = computed(() =>
  [
    ...rules.value,
    ...array(field(policySpec.value, 'authorization.connections.gcpRules')).map(object),
  ].filter((rule) => rule.purpose === 'Artifact' && rule.connectionName === 'default'),
)
const policyChanges = computed(() =>
  policySpec.value ? changedSpecFields(object(policy.value?.spec), policySpec.value) : [],
)
function discardStoreDraft() {
  delete storageDrafts.S3
  delete storageDrafts.GCS
  storeDraft.value = cloneObject(store.value ? store.value.spec || {} : storeBaseline.value)
  storeBaseline.value = cloneObject(storeDraft.value)
}
function selectStorageBackend(backend: StorageBackend) {
  if (backend === storageBackend.value) return
  storageDrafts[storageBackend.value] = cloneObject(storageConfig.value)
  storeDraft.value = {
    ...storeDraft.value,
    storage: {
      backend,
      [backend === 'GCS' ? 'gcs' : 's3']: storageDrafts[backend] || storageDefaults(backend),
    },
  }
}
function patchRule(index: number, key: string, value: unknown) {
  const next = cloneObject(policyDraft.value)
  if (!next) return
  const list = array(field(next, 'authorization.connections.rules')).map(object)
  const rule = list[index]
  if (!rule) return
  rule[key] = value as JsonObject[string]
  next.authorization = {
    ...object(next.authorization),
    connections: { ...object(field(next, 'authorization.connections')), rules: list },
  }
  policyDraft.value = next
}
// Compare definitions rather than status/resourceVersion churn. The editor keeps
// its original UID/resourceVersion until an explicit reload or successful save.
function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical)
  if (value && typeof value === 'object')
    return Object.fromEntries(
      Object.entries(value)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, item]) => [key, canonical(item)]),
    )
  return value
}
function samePolicyDefinition(current: Resource) {
  return (
    !!policy.value &&
    policy.value.uid === current.uid &&
    policy.value.generation === current.generation &&
    JSON.stringify(canonical(policy.value.spec)) === JSON.stringify(canonical(current.spec))
  )
}
function hydratePolicy(current: Resource | undefined, preserveDraft = false) {
  const baseline = cloneObject(
    current ? current.spec || {} : setup.value?.installedPolicyDefaults || {},
  )
  policy.value = current ? frozenDefinition(current) : undefined
  policyHealth.value = current
  policyBaseline.value = cloneObject(baseline)
  if (!preserveDraft) policyDraft.value = cloneObject(baseline)
  policyInitialized.value = true
  latestPolicy.value = undefined
  policyRevision++
}
function discardPolicyDraft() {
  policyDraft.value = cloneObject(policyBaseline.value)
  review.value = undefined
  error.value = ''
}
function beginReview(kind: 'policy' | 'store') {
  if (kind === 'policy' ? !canSavePolicy.value : !canSaveStore.value) return
  const value = kind === 'policy' ? policyDraft.value : storeDraft.value
  const spec = cloneObject(value)
  if (!spec) return
  review.value = {
    kind,
    baseline:
      kind === 'policy' && policy.value
        ? {
            ...policy.value,
            spec: cloneObject(policy.value.spec),
            labels: { ...policy.value.labels },
            annotations: { ...policy.value.annotations },
          }
        : undefined,
    spec,
    ...(kind === 'policy' && policy.value
      ? { uid: policy.value.uid, resourceVersion: policy.value.resourceVersion }
      : {}),
  }
}
async function readResource(kind: 'policy' | 'store', replacePolicy: boolean) {
  const capabilities = kind === 'policy' ? setup.value?.prokrustPolicy : setup.value?.artifactStore
  const state = kind === 'policy' ? policyState : storeState
  const revision = kind === 'policy' ? policyRevision : storeRevision
  const staleRead = () =>
    controller.signal.aborted || revision !== (kind === 'policy' ? policyRevision : storeRevision)
  if (!capabilities?.known) {
    state.value = 'Authorization unknown'
    return ''
  }
  if (!capabilities.get) {
    state.value = 'Forbidden'
    return ''
  }
  try {
    const result = await (kind === 'policy' ? catalog.getProkrustPolicy : catalog.getArtifactStore)(
      { namespace, name: 'default' },
      options(controller.signal),
    )
    if (staleRead()) return ''
    if (kind === 'policy') {
      if (!policyInitialized.value || replacePolicy)
        hydratePolicy(result, !replacePolicy && policyDirty.value)
      else {
        policyHealth.value = result
        latestPolicy.value = samePolicyDefinition(result) ? undefined : frozenDefinition(result)
      }
    } else {
      store.value = result
      if (!storeDirty.value) {
        storeDraft.value = cloneObject(result.spec || {})
        storeBaseline.value = cloneObject(storeDraft.value)
      }
    }
    state.value = 'Present'
    return ''
  } catch (e) {
    if (staleRead()) return ''
    if (e instanceof ConnectError && e.code === Code.NotFound) {
      state.value = 'Absent'
      if (kind === 'policy') {
        policyHealth.value = undefined
        latestPolicy.value = undefined
        // Installed defaults are a creation template only after confirmed absence.
        if (!policyInitialized.value || replacePolicy)
          hydratePolicy(undefined, !replacePolicy && policyDirty.value)
      }
    } else if (e instanceof ConnectError && e.code === Code.PermissionDenied)
      state.value = 'Forbidden'
    else {
      state.value = 'Read failed'
      return errorText(e)
    }
    return ''
  }
}
async function load(mode: 'background' | 'refresh' | 'reload' = 'refresh'): Promise<void> {
  if (controller.signal.aborted || (mode === 'background' && saving.value)) return
  if (activeLoad) {
    if (mode === 'background') return
    await activeLoad
    return load(mode)
  }
  if (mode === 'reload' && (saving.value || review.value)) return
  if (mode !== 'background') {
    loading.value = true
    error.value = ''
  }
  const task = (async () => {
    try {
      const result = await catalog.getNamespaceSetup({ namespace }, options(controller.signal))
      if (controller.signal.aborted) return
      setup.value = result
      const failures = await Promise.all([
        readResource('policy', mode === 'reload'),
        readResource('store', false),
      ])
      if (!controller.signal.aborted) loadError.value = failures.filter(Boolean).join(' · ')
    } catch (e) {
      if (!controller.signal.aborted) loadError.value = errorText(e)
    }
  })()
  activeLoad = task
  try {
    await task
  } finally {
    if (activeLoad === task) activeLoad = undefined
    if (mode !== 'background') loading.value = false
  }
}
async function save() {
  const reviewed = review.value
  if (
    saving.value ||
    !reviewed ||
    (reviewed.kind === 'policy' ? !canSavePolicy.value : !canSaveStore.value)
  )
    return
  saving.value = true
  error.value = ''
  try {
    if (reviewed.kind === 'policy') {
      const request = { namespace, name: 'default', spec: reviewed.spec }
      const result = reviewed.uid
        ? await updateWithBaseline({
            baseline: reviewed.baseline!,
            spec: reviewed.spec,
            get: catalog.getProkrustPolicy,
            update: catalog.updateProkrustPolicy,
            signal: controller.signal,
          })
        : await catalog.createProkrustPolicy(request, options(controller.signal))
      if (controller.signal.aborted) return
      hydratePolicy(result)
      policyState.value = 'Present'
    } else {
      const result = await catalog.createArtifactStore(
        { namespace, name: 'default', spec: reviewed.spec },
        options(controller.signal),
      )
      if (controller.signal.aborted) return
      storeRevision++
      store.value = result
      storeDraft.value = cloneObject(result.spec || {})
      storeBaseline.value = cloneObject(storeDraft.value)
      storeState.value = 'Present'
    }
    review.value = undefined
  } catch (e) {
    if (!controller.signal.aborted) {
      if (e instanceof DefinitionConflict && e.latest) latestPolicy.value = e.latest
      error.value = errorText(e)
    }
  } finally {
    saving.value = false
  }
}
function manifest(kind: string, spec: JsonObject | undefined) {
  return json({
    apiVersion: 'platform.prokrust.ai/v1beta1',
    kind,
    metadata: { namespace, name: 'default' },
    spec,
  })
}
void load()
const timer = setInterval(() => {
  void load('background')
}, 10000)
onScopeDispose(() => {
  controller.abort()
  clearInterval(timer)
})
protectContextDraft(() => dirty.value || saving.value || !!review.value)
</script>
<template>
  <div class="settings-page namespace-setup">
    <header class="settings-heading">
      <div>
        <h1>Workspace</h1>
        <p>
          Namespace <code>{{ namespace }}</code>
        </p>
      </div>
      <RefreshButton
        label="Refresh setup"
        severity="secondary"
        :loading="loading"
        :disabled="saving"
        @click="load('refresh')"
      />
    </header>
    <div
      class="settings-tabs"
      role="tablist"
      aria-label="Workspace settings"
      @keydown="handleTabKey"
    >
      <button
        v-for="tab in tabs"
        :key="tab.id"
        :id="`tab-${tab.id}`"
        type="button"
        role="tab"
        :tabindex="activeTab === tab.id ? 0 : -1"
        :aria-selected="activeTab === tab.id"
        :aria-controls="`workspace-${tab.id}`"
        @click="selectTab(tab.id)"
      >
        <UiIcon :name="tab.icon" />
        {{ tab.label }}
      </button>
    </div>
    <Message v-if="error && !review" severity="error" role="alert">{{ error }}</Message>
    <Message v-if="loadError" severity="warn" role="status"
      >{{ loadError }} Drafts are retained.</Message
    >
    <section
      v-show="activeTab === 'policy'"
      id="workspace-policy"
      role="tabpanel"
      aria-labelledby="tab-policy"
      class="panel stack settings-card"
      aria-label="Default ProkrustPolicy setup"
    >
      <header id="policy" class="settings-card-header">
        <div>
          <h2>ProkrustPolicy/default</h2>
          <p>Set workspace admission rules and execution defaults.</p>
        </div>
        <div class="actions">
          <StatusGlyph v-if="policyDirty" value="Unsaved draft" severity="info" />
          <StatusGlyph
            v-if="policyState !== 'Present'"
            :value="policyState === 'Absent' ? 'Missing' : policyState"
            :severity="policyState === 'Not loaded' ? 'secondary' : 'warn'"
          />
        </div>
      </header>
      <Message
        v-if="['Forbidden', 'Authorization unknown', 'Read failed'].includes(policyState)"
        severity="warn"
        >Policy could not be read. The editor is retained. Installed defaults are used only after
        confirmed absence.</Message
      >
      <Message v-if="policyNotice" severity="warn"
        >{{ policyNotice }} Compare the latest definition or reload explicitly before
        saving.</Message
      >
      <Message v-if="setup && !setup.prokrustPolicy?.known" severity="warn"
        >Authorization could not be determined. Refresh or ask an administrator before
        saving.</Message
      >
      <Message
        v-else-if="
          setup?.prokrustPolicy?.known &&
          !(policy ? setup.prokrustPolicy.update : setup.prokrustPolicy.create)
        "
        severity="info"
        >Your identity cannot {{ policy ? 'update' : 'create' }} this policy. Prepare a manifest for
        its owner.</Message
      >
      <Message v-if="managed" severity="info"
        >This policy is managed by GitOps or Helm. Update its owning repository or release.</Message
      >
      <Message v-if="setup?.policyDefaultsForbidden" severity="warn"
        >Installed policy defaults are forbidden for this identity. Ask the platform administrator
        for an authorized template.</Message
      >
      <div class="settings-split">
        <div class="settings-card-section settings-field-group">
          <h3>Configuration</h3>
          <StructuredFields
            v-model="policyDraft"
            :schema="policySchema"
            label="Policy configuration"
            path-prefix="Policy"
            :disabled="saving || !!review"
            :read-only="
              managed ||
              !setup?.prokrustPolicy?.known ||
              !(policy ? setup?.prokrustPolicy?.update : setup?.prokrustPolicy?.create)
            "
          />
        </div>
        <aside class="settings-aside" aria-label="Policy context">
          <div v-if="policyHealth && policyState === 'Present'" class="panel">
            <h3>Resource status</h3>
            <ResourceHealth :resource="policyHealth" />
          </div>
          <div class="panel settings-card-section">
            <h3>Review checklist</h3>
            <p v-if="policyChanges.length" class="muted">
              Changed fields · {{ policyChanges.join(', ') }}
            </p>
            <p class="muted">Check identities, limits, serving and release pins before saving.</p>
            <p v-if="setup && !setup.defaultPolicyAvailable" class="muted">
              No caller-readable installed defaults are available. Enter the installed release’s
              image, program and runtime references, or ask the administrator for a template.
            </p>
          </div>
        </aside>
      </div>
      <section
        v-if="latestPolicy"
        class="settings-card-section"
        aria-label="Latest policy comparison"
      >
        <h3>Latest policy · version {{ latestPolicy.resourceVersion }}</h3>
        <details aria-label="Compare latest policy">
          <summary>Compare latest policy</summary>
          <StructuredDiff
            :before="policy?.spec"
            :after="latestPolicy.spec || {}"
            label="Concurrent policy changes"
          />
        </details>
      </section>
      <div class="settings-actions">
        <div class="actions">
          <DeleteResource
            v-if="policyHealth"
            kind="ProkrustPolicy"
            :resource="policyHealth"
            :disabled="dirty || saving || !!review"
          />
          <Button
            v-if="policyInitialized"
            label="Reload latest policy (discard draft)"
            severity="secondary"
            text
            :loading="loading"
            :disabled="saving || !!review"
            @click="load('reload')"
          />
          <Button
            v-if="policyDirty"
            label="Discard local policy edits"
            severity="secondary"
            text
            :disabled="saving || !!review"
            @click="discardPolicyDraft"
          />
        </div>
        <div class="actions">
          <Button
            label="Show manifests for owning repository"
            severity="secondary"
            outlined
            :aria-expanded="showManifest"
            @click="showManifest = !showManifest"
          />
          <Button
            label="Review policy save"
            :disabled="!canSavePolicy"
            @click="beginReview('policy')"
          />
        </div>
      </div>
    </section>
    <section
      v-show="activeTab === 'storage'"
      id="workspace-storage"
      role="tabpanel"
      aria-labelledby="tab-storage"
      class="panel stack settings-card"
      aria-label="Default ArtifactStore setup"
    >
      <header id="artifact-store" class="settings-card-header">
        <div>
          <h2>ArtifactStore/default</h2>
          <p>
            {{
              store
                ? 'Saved storage configuration is immutable.'
                : 'Configure where this workspace stores artifacts.'
            }}
          </p>
        </div>
        <div class="actions">
          <StatusGlyph v-if="storeDirty" value="Unsaved draft" severity="info" />
          <StatusGlyph
            v-if="storeState !== 'Present'"
            :value="storeState === 'Absent' ? 'Missing' : storeState"
            :severity="storeState === 'Not loaded' ? 'secondary' : 'warn'"
          />
        </div>
      </header>
      <Message v-if="setup && !setup.artifactStore?.known" severity="warn"
        >ArtifactStore authorization is unknown. Direct create is disabled.</Message
      >
      <Message
        v-else-if="setup?.artifactStore?.known && !store && !setup.artifactStore.create"
        severity="info"
        >Your identity cannot create ArtifactStore/default. Ask its administrator or use the owning
        repository.</Message
      >
      <div class="settings-split">
        <div class="settings-card-section">
          <div class="settings-card-section settings-field-group">
            <h3>Storage location</h3>
            <label v-if="!store" class="field storage-backend-field">
              <span
                >Storage backend<FieldHelp
                  label="Storage backend"
                  text="The ArtifactStore owns its bucket, prefix and credential references. Choose a storage root admitted by policy."
              /></span>
              <Select
                :model-value="storageBackend"
                :options="['S3', 'GCS']"
                aria-label="Artifact storage backend"
                :disabled="
                  saving || !!review || !setup?.artifactStore?.create || storeState !== 'Absent'
                "
                @update:model-value="selectStorageBackend"
              />
            </label>
            <p v-else>
              Storage backend <strong>{{ storageBackend }}</strong>
            </p>
            <StructuredFields
              v-if="storageSchema"
              :key="storageBackend"
              v-model="locationConfig"
              :schema="storageSchema"
              :label="storageBackend + ' artifact storage'"
              :path-prefix="storageBackend + ' artifact storage'"
              :disabled="
                saving || !!review || !setup?.artifactStore?.create || storeState !== 'Absent'
              "
              :read-only="!!store"
            />
            <ArtifactStorageAuthentication
              v-model="storageConfig"
              :backend="storageBackend"
              :disabled="
                saving || !!review || !setup?.artifactStore?.create || storeState !== 'Absent'
              "
              :read-only="!!store"
            />
          </div>
          <div class="settings-card-section settings-field-group">
            <h3>Publication and retention</h3>
            <PodPlacement
              role="artifactStoreProbe"
              :model-value="placementName(storeDraft, 'probePlacementTemplateRef')"
              :disabled="
                saving || !!review || !setup?.artifactStore?.create || storeState !== 'Absent'
              "
              @update:model-value="
                storeDraft = setPlacement(storeDraft, 'probePlacementTemplateRef', $event)
              "
            />
            <StructuredFields
              v-model="storeAdditionalDraft"
              :schema="storeAdditionalSchema"
              label="Artifact publication and retention"
              path-prefix="ArtifactStore"
              :disabled="
                saving || !!review || !setup?.artifactStore?.create || storeState !== 'Absent'
              "
              :read-only="!!store"
            />
          </div>
        </div>
        <aside class="settings-aside" aria-label="Artifact storage context">
          <div v-if="store && storeState === 'Present'" class="panel">
            <h3>Resource status</h3>
            <ResourceHealth :resource="store" />
          </div>
          <div class="panel settings-card-section">
            <h3>Storage access</h3>
            <div v-if="admittedArtifacts.length">
              <p class="muted">Policy storage roots</p>
              <ul class="storage-roots">
                <li v-for="(rule, index) in admittedArtifacts" :key="index">
                  <code>{{ text(rule.bucket) }}</code> ·
                  {{ array(rule.allowedPrefixes).join(', ') }}
                </li>
              </ul>
            </div>
            <p class="muted">
              Artifact access needs policy, Kubernetes authorization and cloud permissions.
            </p>
            <p v-if="store" class="muted">
              Keep the existing store and its artifacts when changing storage configuration.
            </p>
            <p v-else class="muted">
              The server validates overlap with source storage. Probe failures appear in resource
              status.
            </p>
          </div>
        </aside>
      </div>
      <section
        v-if="storeDirty && store"
        class="settings-card-section"
        aria-label="Retained storage draft"
      >
        <h3>The saved store differs from your draft</h3>
        <StructuredDiff
          :before="storeDraft"
          :after="store.spec || {}"
          label="Saved ArtifactStore changes"
        />
      </section>
      <div class="settings-actions">
        <div class="actions">
          <DeleteResource
            v-if="store"
            kind="ArtifactStore"
            :resource="store"
            :disabled="dirty || saving || !!review"
          />
          <Button
            v-if="storeDirty"
            label="Discard ArtifactStore draft"
            severity="secondary"
            text
            @click="discardStoreDraft"
          />
        </div>
        <Button
          v-if="!store"
          label="Review ArtifactStore creation"
          :disabled="!canSaveStore"
          @click="beginReview('store')"
        />
      </div>
    </section>
    <div
      v-show="activeTab === 'ballista'"
      id="workspace-ballista"
      role="tabpanel"
      aria-labelledby="tab-ballista"
      aria-label="Ballista"
    >
      <BallistaSetup :capabilities="setup?.ballistaCluster" @dirty="ballistaDirty = $event" />
    </div>
    <section
      v-if="showManifest && activeTab === 'policy'"
      class="panel stack settings-card"
      aria-label="Setup manifests"
    >
      <header class="settings-card-header">
        <div>
          <h2>Manifest drafts for the owning repository</h2>
          <p>Platform review and server admission are required for these local drafts.</p>
        </div>
      </header>
      <pre>{{ manifest('ProkrustPolicy', policySpec) }}</pre>
      <pre>{{ manifest('ArtifactStore', storeSpec) }}</pre>
    </section>
    <Dialog
      :visible="!!review"
      modal
      :header="review?.kind === 'policy' ? 'Review policy save' : 'Review ArtifactStore creation'"
      class="review-workspace"
      :closable="!saving"
      @update:visible="
        (value) => {
          if (!value) review = undefined
        }
      "
      ><p>
        Save {{ review?.kind === 'policy' ? 'ProkrustPolicy' : 'ArtifactStore' }}/default in
        {{ namespace }}. Policy changes affect admission of future work. No cloud role,
        service-account association or RBAC is created.
      </p>
      <StructuredDiff v-if="review" :before="review.baseline?.spec" :after="review.spec" />
      <Message v-if="review?.kind === 'policy' && policyNotice" severity="warn"
        >{{ policyNotice }} This review remains frozen. Keep the draft, then compare or reload
        before saving.</Message
      >
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message><template #footer
        ><Button
          label="Keep setup draft"
          severity="secondary"
          :disabled="saving"
          @click="review = undefined" /><Button
          label="Confirm setup save"
          :disabled="review?.kind === 'policy' ? !canSavePolicy : !canSaveStore"
          :loading="saving"
          @click="save" /></template
    ></Dialog>
  </div>
</template>

<style scoped>
.storage-backend-field {
  max-width: 240px;
}
.storage-roots {
  margin: 4px 0 0;
  padding-left: 16px;
}
</style>
