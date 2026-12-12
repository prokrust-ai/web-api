<script setup lang="ts">
import PodPlacement from './PodPlacement.vue'
import { placementFields } from '../placement'
import { computed, provide, reactive, defineAsyncComponent, onScopeDispose, ref, watch } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import type { JsonObject } from '@bufbuild/protobuf'
import type { ConnectorProvider } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Message from 'primevue/message'
import DataTable from 'primevue/datatable'
import Column from 'primevue/column'
import StatusGlyph from './StatusGlyph.vue'
import ConnectionConfigField from './ConnectionConfigField.vue'
import { invalidConnectionFields } from '../connection-form'
import FieldTree from './FieldTree.vue'
import { providerCatalog as api, errorText, options, session } from '../api'
import { decodeJson, installedKinds, jsonBytes } from '../connectors'
import { protectContextDraft } from '../context-drafts'
import type { Schema } from '../config-schemas'
import { array, object } from '../resources'

const PerformanceCaptureView = defineAsyncComponent(
  () => import('./diagnostics/PerformanceCaptureView.vue'),
)

const route = useRoute(),
  router = useRouter()
const providers = ref<ConnectorProvider[]>([])
const kinds = computed(() => installedKinds(providers.value))
const key = ref(''),
  filter = ref(''),
  search = ref('')
const kind = computed(() => kinds.value.find((value) => value.key === key.value))
type Entry = { resource: Resource; key: string; label: string; enabled: boolean }
const rows = ref<Entry[]>([]),
  selected = ref<Resource>()
const visibleRows = computed(() => {
  const query = search.value.toLowerCase()
  return rows.value.filter(
    (row) =>
      (!filter.value || row.key === filter.value) &&
      row.resource.name.toLowerCase().includes(query),
  )
})
const enabledKinds = computed(() => kinds.value.filter((item) => item.provider.enabled))
const creating = computed(() => route.query.create === '1')
const runtimePlacement = ref('')
const name = ref(''),
  spec = ref<JsonObject | null>({}),
  error = ref(''),
  routeError = ref(''),
  busy = ref(false),
  discovering = ref(true),
  listingBusy = ref(false),
  readingBusy = ref(false),
  probe = ref<JsonObject>()
const lifetime = new AbortController()
let listing = new AbortController(),
  reading = new AbortController(),
  savedNavigation = false
const descriptorSchema = computed(() =>
  kind.value ? decodeJson<Schema>(kind.value.form.schemaJson) : undefined,
)
const supportsPlacement = computed(() => !!descriptorSchema.value?.properties?.placementTemplateRef)
const schema = computed(() => {
  const value = descriptorSchema.value
  if (!value || !supportsPlacement.value) return value
  const properties = { ...value.properties }
  delete properties.placementTemplateRef
  return { ...value, properties }
})
function runtimeCondition(resource: Resource | undefined) {
  if (!resource) return undefined
  return array(resource.status?.conditions)
    .map(object)
    .find(
      (condition) =>
        condition.type === 'RuntimeReady' &&
        String(condition.observedGeneration) === resource.generation.toString(),
    )
}
function runtimeReady(resource: Resource | undefined) {
  return runtimeCondition(resource)?.status === 'True'
}
function connectionStatus(resource: Resource, enabled: boolean) {
  if (resource.deletionTimestamp) return 'Deleting'
  if (!enabled) return 'Provider disabled'
  if (runtimeReady(resource)) return 'Ready'
  const reason = runtimeCondition(resource)?.reason
  return typeof reason === 'string' && reason ? reason : 'Pending'
}
function statusSeverity(resource: Resource, enabled: boolean) {
  if (!enabled || resource.deletionTimestamp) return 'secondary'
  return runtimeReady(resource) ? 'success' : 'warn'
}
function createdAt(resource: Resource) {
  return resource.creationTimestamp ? new Date(resource.creationTimestamp).toLocaleString() : '—'
}
const ready = computed(() => runtimeReady(selected.value))
const captureService = computed(() => {
  const runtime = object(selected.value?.status?.runtime)
  return typeof runtime.serviceName === 'string' && typeof runtime.serviceUID === 'string'
    ? { name: runtime.serviceName, uid: runtime.serviceUID }
    : undefined
})
const invalidFields = reactive(new Set<symbol>())
provide(invalidConnectionFields, invalidFields)
const configDirty = () => invalidFields.size > 0 || JSON.stringify(spec.value) !== '{}'
const draft = () => creating.value && (!!name.value || configDirty())
function mayNavigate() {
  if (savedNavigation) return true
  if (busy.value) return false
  return !draft() || window.confirm('Discard unsaved connection draft?')
}
onBeforeRouteLeave(mayNavigate)
onBeforeRouteUpdate((to, from) => to.fullPath === from.fullPath || mayNavigate())
protectContextDraft(() => busy.value || draft())
function connectionLocation(resource: Resource, type: string) {
  return {
    path: `/data/connections/${encodeURIComponent(resource.name)}`,
    query: { type, uid: resource.uid },
  }
}
async function discover() {
  discovering.value = true
  error.value = ''
  try {
    const response = await api.listConnectorProviders(
      { namespace: session.namespace },
      options(lifetime.signal),
    )
    if (lifetime.signal.aborted) return
    providers.value = response.providers
    key.value = kinds.value.find((item) => item.provider.enabled)?.key || kinds.value[0]?.key || ''
    discovering.value = false
    await Promise.all([load(), openRoute()])
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    if (!lifetime.signal.aborted) discovering.value = false
  }
}
async function load() {
  listing.abort()
  const current = (listing = new AbortController())
  listingBusy.value = true
  error.value = ''
  const failures: string[] = []
  const result = await Promise.all(
    kinds.value.map(async (item) => {
      if (!item.form.type) return []
      try {
        const found: Entry[] = []
        let continueToken = ''
        do {
          const page = await api.listSourceConnections(
            { namespace: session.namespace, type: item.form.type, continueToken, pageSize: 12 },
            options(current.signal),
          )
          found.push(
            ...page.connections.map((resource) => ({
              resource,
              key: item.key,
              label: item.label,
              enabled: item.provider.enabled,
            })),
          )
          continueToken = page.continueToken
        } while (continueToken && !current.signal.aborted)
        return found
      } catch (e) {
        if (!current.signal.aborted) failures.push(`${item.label}: ${errorText(e)}`)
        return []
      }
    }),
  )
  if (!current.signal.aborted) {
    rows.value = result.flat()
    error.value = failures.join(' · ')
    listingBusy.value = false
  }
}
async function openRoute() {
  reading.abort()
  const current = (reading = new AbortController())
  selected.value = undefined
  probe.value = undefined
  routeError.value = ''
  readingBusy.value = false
  if (creating.value) {
    if (!kind.value?.provider.enabled) key.value = enabledKinds.value[0]?.key || ''
    name.value = ''
    spec.value = {}
    return
  }
  const resourceName =
    typeof route.params.resourceName === 'string' ? route.params.resourceName : ''
  if (!resourceName || !providers.value.length) return
  const type = typeof route.query.type === 'string' ? route.query.type : ''
  const item = kinds.value.find((candidate) => candidate.key === type)
  if (!item?.form.type) {
    routeError.value = 'Connection type is unavailable. Select a connection from the list.'
    return
  }
  key.value = item.key
  readingBusy.value = true
  try {
    const found = await api.getSourceConnection(
      { namespace: session.namespace, type: item.form.type, name: resourceName },
      options(current.signal),
    )
    if (current.signal.aborted) return
    if (typeof route.query.uid === 'string' && found.uid !== route.query.uid)
      throw new Error('This connection was replaced. Select its current identity from the list.')
    if (typeof route.query.uid !== 'string') {
      await router.replace(connectionLocation(found, item.key))
      return
    }
    selected.value = found
  } catch (e) {
    if (!current.signal.aborted) routeError.value = errorText(e)
  } finally {
    if (!current.signal.aborted) readingBusy.value = false
  }
}
watch(
  () => route.fullPath,
  () => {
    if (providers.value.length) void openRoute()
  },
)
function selectKind(next: string) {
  if (next === key.value) return
  if (configDirty() && !window.confirm('Discard connection configuration for the previous type?'))
    return
  key.value = next
  runtimePlacement.value = ''
  spec.value = {}
}
async function create() {
  const type = kind.value?.form.type
  if (!type || !spec.value || invalidFields.size || busy.value) return
  busy.value = true
  error.value = ''
  try {
    const result = await api.createSourceConnection(
      {
        namespace: session.namespace,
        type,
        name: name.value,
        specJson: jsonBytes({
          ...spec.value,
          ...placementFields(
            'connectorRuntime',
            supportsPlacement.value ? runtimePlacement.value : '',
          ),
        }),
      },
      options(lifetime.signal),
    )
    if (lifetime.signal.aborted) return
    savedNavigation = true
    await router.replace(connectionLocation(result, key.value))
    savedNavigation = false
    name.value = ''
    spec.value = {}
    await load()
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    savedNavigation = false
    busy.value = false
  }
}
async function act(action: 'probe' | 'delete' | 'refresh') {
  const resource = selected.value,
    type = kind.value?.form.type
  if (!resource || !type || busy.value) return
  if (action === 'delete' && !window.confirm(`Request deletion of connection ${resource.name}?`))
    return
  busy.value = true
  error.value = ''
  try {
    const ref = { namespace: resource.namespace, type, name: resource.name }
    if (action === 'delete') {
      await api.deleteSourceConnection(
        { ...ref, uid: resource.uid, resourceVersion: resource.resourceVersion },
        options(lifetime.signal),
      )
      selected.value = undefined
      probe.value = undefined
      savedNavigation = true
      await router.replace('/data/connections')
      savedNavigation = false
      await load()
    } else if (action === 'probe') {
      probe.value = undefined
      const response = await api.probeSourceConnection(
        {
          namespace: resource.namespace,
          connection: { type, name: resource.name, uid: resource.uid },
        },
        options(lifetime.signal),
      )
      probe.value = decodeJson<JsonObject>(response.responseJson)
    } else {
      const current = await api.getSourceConnection(ref, options(lifetime.signal))
      if (current.uid !== resource.uid)
        throw new Error('Connection was replaced. Select its current identity from the list.')
      selected.value = current
    }
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    busy.value = false
  }
}
async function deleteEntry(entry: Entry) {
  const item = kinds.value.find((candidate) => candidate.key === entry.key)
  const type = item?.form.type
  if (!type || !item.provider.enabled || busy.value) return
  if (!window.confirm(`Request deletion of connection ${entry.resource.name}?`)) return
  busy.value = true
  error.value = ''
  try {
    await api.deleteSourceConnection(
      {
        namespace: entry.resource.namespace,
        type,
        name: entry.resource.name,
        uid: entry.resource.uid,
        resourceVersion: entry.resource.resourceVersion,
      },
      options(lifetime.signal),
    )
    if (selected.value?.uid === entry.resource.uid) {
      selected.value = undefined
      savedNavigation = true
      await router.replace('/data/connections')
      savedNavigation = false
    }
    await load()
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    savedNavigation = false
    busy.value = false
  }
}
void discover()
onScopeDispose(() => {
  lifetime.abort()
  listing.abort()
  reading.abort()
})
</script>

<template>
  <section class="stack connections-workspace" aria-label="Source connections">
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <Message v-if="routeError" severity="error" role="alert">{{ routeError }}</Message>
    <p v-if="discovering" class="panel muted" role="status">Loading connection providers…</p>

    <form
      v-else-if="creating && enabledKinds.length"
      class="panel connection-form"
      @submit.prevent="create"
    >
      <header class="connection-form-heading">
        <UiIcon name="link" :size="21" />
        <div>
          <h2>New connection</h2>
          <p class="muted">Connection configuration is immutable after creation.</p>
        </div>
      </header>
      <section class="connection-form-section" aria-labelledby="connection-identity-heading">
        <h3 id="connection-identity-heading">Identity</h3>
        <div class="form-grid">
          <div class="field">
            <label for="connection-type">Connection type</label>
            <Select
              input-id="connection-type"
              aria-label="Connection type"
              :model-value="key"
              :options="enabledKinds"
              option-value="key"
              option-label="label"
              :disabled="busy"
              @update:model-value="selectKind"
            />
          </div>
          <div class="field">
            <label for="connection-name">Name</label>
            <InputText
              id="connection-name"
              v-model.trim="name"
              aria-label="Connection name"
              required
              :disabled="busy"
            />
          </div>
        </div>
      </section>
      <section class="connection-form-section" aria-labelledby="connection-config-heading">
        <h3 id="connection-config-heading">Provider configuration</h3>
        <ConnectionConfigField
          root
          path="Connection configuration"
          v-if="schema"
          :key="key"
          :model-value="spec"
          @update:model-value="spec = $event as JsonObject"
          :schema="schema"
          label="Connection configuration"
          :disabled="busy"
        />
        <p v-else class="muted">The selected provider has no configuration schema.</p>
        <PodPlacement
          v-if="supportsPlacement"
          role="connectorRuntime"
          v-model="runtimePlacement"
          :disabled="busy"
        />
      </section>
      <footer class="actions connection-form-footer">
        <Button
          label="Cancel"
          text
          severity="secondary"
          :disabled="busy"
          @click="router.push('/data/connections')"
        />
        <Button
          type="submit"
          label="Save connection"
          :loading="busy"
          :disabled="!name || !spec || !!invalidFields.size || !schema || !kind?.provider.enabled"
        />
      </footer>
    </form>

    <section v-else-if="creating" class="panel stack" aria-label="New connection">
      <p class="muted">An enabled provider is required to create a connection.</p>
      <Button label="Back to connections" text @click="router.push('/data/connections')">
        <template #icon><UiIcon name="back" /></template>
      </Button>
    </section>

    <div v-else class="connections-layout" :class="{ 'with-inspector': selected || readingBusy }">
      <section class="panel connection-inventory" aria-labelledby="connection-inventory-heading">
        <header class="connection-inventory-heading">
          <div>
            <h2 id="connection-inventory-heading">Source inventory</h2>
            <p v-if="kinds.length && !listingBusy" class="muted" role="status">
              {{ visibleRows.length }} of {{ rows.length }} connections
            </p>
          </div>
          <RefreshButton
            label="Refresh connections"
            text
            severity="secondary"
            :disabled="busy || listingBusy"
            @click="providers.length ? load() : discover()"
          />
        </header>
        <div v-if="kinds.length" class="connection-filters">
          <div class="connection-search">
            <UiIcon name="search" />
            <InputText
              v-model.trim="search"
              aria-label="Search connections by name"
              placeholder="Find a connection"
            />
          </div>
          <Select
            v-model="filter"
            aria-label="Filter connection type"
            :options="[{ key: '', label: 'All types' }, ...kinds]"
            option-value="key"
            option-label="label"
            :disabled="busy"
          />
        </div>
        <DataTable
          v-if="visibleRows.length || listingBusy"
          :value="visibleRows"
          :loading="listingBusy"
          :pt="{
            table: { 'aria-label': 'Connections inventory' },
            tableContainer: {
              tabindex: 0,
              role: 'region',
              'aria-label': 'Connections table, scroll for more columns',
            },
          }"
          size="small"
          data-key="resource.uid"
        >
          <Column header="Name">
            <template #body="{ data }">
              <button
                class="connection-name"
                :class="{ selected: selected?.uid === data.resource.uid }"
                :aria-current="selected?.uid === data.resource.uid ? 'page' : undefined"
                :disabled="busy"
                @click="router.push(connectionLocation(data.resource, data.key))"
              >
                <UiIcon name="link" />
                {{ data.resource.name }}
              </button>
            </template>
          </Column>
          <Column header="Type">
            <template #body="{ data }">{{ data.label }}</template>
          </Column>
          <Column header="Status">
            <template #body="{ data }">
              <StatusGlyph
                :value="connectionStatus(data.resource, data.enabled)"
                :severity="statusSeverity(data.resource, data.enabled)"
              />
            </template>
          </Column>
          <Column header="Created">
            <template #body="{ data }">
              <span class="muted">{{ createdAt(data.resource) }}</span>
            </template>
          </Column>
          <Column header="Actions">
            <template #body="{ data }">
              <Button
                label="Delete…"
                :aria-label="'Delete ' + data.resource.name"
                severity="danger"
                size="small"
                text
                :disabled="busy || !data.enabled"
                @click="deleteEntry(data)"
              />
            </template>
          </Column>
        </DataTable>
        <p v-else-if="!error" class="connection-empty muted">
          <UiIcon name="link" :size="20" />
          {{
            !kinds.length
              ? 'No source providers are registered for this installation.'
              : rows.length
                ? 'No connections match these filters.'
                : 'No connections have been created.'
          }}
        </p>
      </section>

      <aside v-if="readingBusy" class="panel connection-inspector muted" role="status">
        Loading connection details…
      </aside>
      <aside
        v-else-if="selected"
        class="panel connection-inspector"
        aria-label="Connection details"
      >
        <header class="connection-inspector-heading">
          <div>
            <p class="muted">{{ kind?.label }}</p>
            <h2>{{ selected.name }}</h2>
          </div>
          <Button
            aria-label="Close connection"
            title="Close connection"
            text
            severity="secondary"
            :disabled="busy"
            @click="router.push('/data/connections')"
          >
            <template #icon><UiIcon name="close" /></template>
          </Button>
        </header>
        <dl class="connection-facts">
          <div>
            <dt>Status</dt>
            <dd>
              <StatusGlyph
                :value="connectionStatus(selected, !!kind?.provider.enabled)"
                :severity="statusSeverity(selected, !!kind?.provider.enabled)"
              />
            </dd>
          </div>
          <div>
            <dt>Namespace</dt>
            <dd>{{ selected.namespace }}</dd>
          </div>
          <div>
            <dt>Created</dt>
            <dd>{{ createdAt(selected) }}</dd>
          </div>
        </dl>
        <Message v-if="kind && !kind.provider.enabled" severity="info">
          Provider disabled. Existing connections are read-only.
        </Message>
        <div class="actions connection-inspector-actions">
          <RefreshButton
            label="Refresh connection"
            text
            severity="secondary"
            :disabled="busy"
            @click="act('refresh')"
          />
          <Button
            v-if="kind?.provider.capabilities.includes('probe')"
            label="Check source access"
            outlined
            :disabled="busy || !ready || !kind.provider.enabled"
            @click="act('probe')"
          />
          <Button
            label="Delete connection"
            severity="danger"
            text
            :disabled="busy || !kind?.provider.enabled"
            @click="act('delete')"
          />
        </div>
        <section v-if="probe" class="connection-inspector-section">
          <h3>Source access result</h3>
          <FieldTree :value="probe" label="Source access result" />
        </section>
        <details class="connection-inspector-section">
          <summary>Configuration and status</summary>
          <div class="stack">
            <section>
              <h3>Configuration</h3>
              <FieldTree :value="selected.spec" label="Connection configuration" />
            </section>
            <section>
              <h3>Runtime status</h3>
              <FieldTree :value="selected.status" label="Connection status" />
            </section>
          </div>
        </details>
        <PerformanceCaptureView
          v-if="captureService"
          :key="captureService.uid"
          kind="ConnectorService"
          :name="captureService.name"
          :uid="captureService.uid"
        />
      </aside>
    </div>
  </section>
</template>

<style scoped>
.connections-layout {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-items: start;
  gap: 16px;
}
.connections-layout.with-inspector {
  grid-template-columns: minmax(0, 1fr) minmax(275px, 32%);
}
.connection-inventory {
  min-width: 0;
  overflow: hidden;
  padding: 0;
}
.connection-inventory-heading,
.connection-inspector-heading,
.connection-form-heading {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}
.connection-inventory-heading,
.connection-inspector-heading {
  justify-content: space-between;
}
.connection-inventory-heading,
.connection-filters,
.connection-empty {
  padding: 14px 16px;
}
.connection-inventory-heading h2,
.connection-inspector-heading h2,
.connection-form-heading h2 {
  margin: 0;
  font-size: 1.1rem;
  overflow-wrap: anywhere;
}
.connection-inventory-heading p,
.connection-inspector-heading p,
.connection-form-heading p {
  margin: 4px 0 0;
  font-size: 0.85rem;
}
.connection-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  border-top: 1px solid var(--color-border);
}
.connection-search {
  position: relative;
  flex: 1 1 200px;
  max-width: 320px;
  color: var(--color-muted);
}
.connection-search > .ui-icon {
  position: absolute;
  top: 50%;
  left: 10px;
  transform: translateY(-50%);
  pointer-events: none;
}
.connection-search :deep(input) {
  width: 100%;
  padding-inline-start: 34px;
}
.connection-inventory :deep(.p-datatable-thead > tr > th) {
  white-space: nowrap;
}
.connection-inventory :deep(.p-datatable-table-container:focus-visible) {
  outline: 2px solid var(--color-primary);
  outline-offset: -2px;
}
.connection-name {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  padding: 5px 7px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--color-primary);
  font: inherit;
  font-weight: 650;
  text-align: left;
  overflow-wrap: anywhere;
  cursor: pointer;
}
.connection-name:enabled:hover,
.connection-name.selected {
  background: var(--color-subtle);
}
.connection-name:disabled {
  cursor: default;
}
.connection-name:focus-visible {
  outline: 2px solid var(--color-primary);
  outline-offset: 2px;
}
.connection-empty {
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 0;
  border-top: 1px solid var(--color-border);
}
.connection-inspector {
  display: grid;
  min-width: 0;
  gap: 14px;
}
.connection-inspector-heading p {
  margin: 0 0 4px;
}
.connection-facts {
  display: grid;
  gap: 10px;
  margin: 0;
  padding: 12px 0;
  border-block: 1px solid var(--color-border);
}
.connection-facts > div {
  display: grid;
  grid-template-columns: minmax(75px, 0.55fr) minmax(0, 1fr);
  align-items: baseline;
  gap: 8px;
  font-size: 0.88rem;
}
.connection-facts dt {
  color: var(--color-muted);
}
.connection-facts dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.connection-inspector-actions {
  gap: 6px;
}
.connection-inspector-section {
  border-top: 1px solid var(--color-border);
  padding-top: 12px;
  min-width: 0;
}
.connection-inspector-section summary {
  cursor: pointer;
  font-weight: 600;
}
.connection-inspector-section details,
.connection-inspector-section .stack {
  margin-top: 12px;
}
.connection-inspector-section h3,
.connection-form-section h3 {
  margin: 0;
  font-size: 0.95rem;
}
.connection-form {
  width: min(100%, 880px);
  padding: 0;
  overflow: hidden;
}
.connection-form-heading,
.connection-form-section,
.connection-form-footer {
  padding: 16px;
}
.connection-form-heading {
  align-items: center;
}
.connection-form-heading > .ui-icon {
  color: var(--color-primary);
}
.connection-form-section {
  display: grid;
  gap: 12px;
  border-top: 1px solid var(--color-border);
}
.connection-form-footer {
  justify-content: flex-end;
  border-top: 1px solid var(--color-border);
  background: var(--color-background);
}
@media (max-width: 1020px) {
  .connections-layout.with-inspector {
    grid-template-columns: minmax(0, 1fr);
  }
  .connection-inspector {
    grid-row: 1;
  }
}
</style>
