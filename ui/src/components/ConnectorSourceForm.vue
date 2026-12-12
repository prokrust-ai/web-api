<script setup lang="ts">
import { computed, onScopeDispose, ref, useId, watch } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import type { ConnectorProvider } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'
import Select from 'primevue/select'
import Message from 'primevue/message'
import DescriptorFields from './DescriptorFields.vue'
import FieldTree from './FieldTree.vue'
import BigQuerySourcePicker from './BigQuerySourcePicker.vue'
import type { DatasetImportSource } from '../dataset-import'
import { bigQueryTableIssue } from '../table-definition'
import { providerCatalog as api, errorText, options, session } from '../api'
import {
  canOpenSource,
  decodeJson,
  installedKinds,
  jsonBytes,
  typeKey,
  unbase64,
  type SourceEntry,
} from '../connectors'
import type { Schema } from '../config-schemas'
import { field, object, text } from '../resources'

const props = defineProps<{
  modelValue?: JsonObject
  disabled?: boolean
  allowDatasetImport?: boolean
}>()
const emit = defineEmits<{
  'update:modelValue': [value: JsonObject]
  importDataset: [value: DatasetImportSource]
}>()
const connectionId = useId()
const providers = ref<ConnectorProvider[]>([])
const connection = ref<Resource>()
const connections = ref<Resource[]>([])
const kinds = computed(() =>
  installedKinds(providers.value).filter((item) => item.provider.enabled || item.key === key.value),
)
const key = computed(() => {
  const ref = object(props.modelValue?.connectionRef)
  return ref.apiVersion && ref.kind
    ? typeKey({ apiVersion: text(ref.apiVersion), kind: text(ref.kind) })
    : ''
})
const kind = computed(() => kinds.value.find((item) => item.key === key.value))
const name = computed(() => text(field(props.modelValue, 'connectionRef.name')))
const version = computed(() => text(field(props.modelValue, 'selector.schemaVersion')))
const config = computed(() => {
  const value = field(props.modelValue, 'selector.config')
  return value === null ? null : object(value)
})
const schema = computed(() => {
  const definition = kind.value?.provider.selectors.find(
    (item) => item.schemaVersion === version.value,
  )
  return definition ? decodeJson<Schema>(definition.schemaJson) : undefined
})
const bigQuery = computed(
  () => kind.value?.provider.id === 'prokrust.ai/bigquery' && version.value === 'v1',
)
const guided = computed(
  () => bigQuery.value && kind.value?.provider.capabilities.includes('browse'),
)
const sourceRef = computed(() => {
  const type = kind.value?.form.type
  const resource = connection.value
  return type && resource && resource.name === name.value
    ? {
        type: { apiVersion: type.apiVersion, kind: type.kind },
        name: resource.name,
        uid: resource.uid,
      }
    : undefined
})
const inspectIssue = computed(() => {
  if (!version.value || !schema.value) return 'Select a connection with a supported source format.'
  if (bigQuery.value) return bigQueryTableIssue(config.value)
  const selection = config.value
  if (!selection) return 'Choose a source or enter one manually.'
  return schema.value.required?.some((key) => !Object.hasOwn(selection, key))
    ? 'Complete the source fields before inspecting.'
    : ''
})
const error = ref('')
const loading = ref(false)
const discovering = ref(true)
const nextConnections = ref('')
const activity = ref(false)
const entries = ref<SourceEntry[]>([])
const browsed = ref(false)
const browsePath = ref<SourceEntry[]>([])
const seenTokens = new Set<string>()
const canImport = computed(
  () =>
    props.allowDatasetImport &&
    kind.value?.provider.capabilities.includes('browse') &&
    kind.value?.provider.capabilities.includes('inspect'),
)
function importLocation() {
  if (!canImport.value || !hasImportCandidates.value || !available.value || !sourceRef.value) return
  const location = browsePath.value.at(-1)
  emit('importDataset', {
    namespace: session.namespace,
    connection: sourceRef.value,
    datasetLabel: location?.displayName || name.value,
    parent: location?.selector,
  })
}
const nextSources = ref('')
const hasImportCandidates = computed(
  () => !!nextSources.value || entries.value.some((entry) => entry.selectable && entry.selector),
)

const inspected = ref<JsonObject>()
const inspectedFields = computed(() => {
  const fields = field(inspected.value, 'schema.fields')
  return Array.isArray(fields) ? fields.map(object) : []
})
const lifetime = new AbortController()
let loadRequest = new AbortController()
let sourceRequest = new AbortController()
const available = computed(() => {
  const runtime = object(connection.value?.status?.runtime)
  return (
    !props.disabled &&
    kind.value?.provider.enabled &&
    connection.value?.uid &&
    runtime.acceptsNewScans === true &&
    name.value === connection.value?.name
  )
})
function update(connectionName: string, selectorVersion: string, configuration: JsonObject | null) {
  const type = kind.value?.form.type
  if (!type) return
  emit('update:modelValue', {
    connectionRef: { apiVersion: type.apiVersion, kind: type.kind, name: connectionName },
    selector: { schemaVersion: selectorVersion, config: configuration },
  })
}
function chooseKind(value: string) {
  const entry = kinds.value.find((item) => item.key === value)
  const type = entry?.form.type
  if (!entry || !type) return
  emit('update:modelValue', {
    connectionRef: { apiVersion: type.apiVersion, kind: type.kind, name: '' },
    selector: {
      schemaVersion:
        entry.provider.selectors.find((item) => item.defaultForNew)?.schemaVersion || '',
      config: {},
    },
  })
}
async function discover() {
  try {
    const result = await api.listConnectorProviders(
      { namespace: session.namespace },
      options(lifetime.signal),
    )
    providers.value = result.providers
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    if (!lifetime.signal.aborted) discovering.value = false
  }
}
async function load(append = false) {
  const type = kind.value?.form.type
  if (!type) return
  loadRequest.abort()
  const current = (loadRequest = new AbortController())
  loading.value = true
  try {
    const result = await api.listSourceConnections(
      {
        namespace: session.namespace,
        type,
        continueToken: append ? nextConnections.value : '',
        pageSize: 12,
      },
      options(current.signal),
    )
    if (current.signal.aborted) return
    const listed = append ? [...connections.value, ...result.connections] : result.connections
    if (connection.value && !listed.some((value) => value.uid === connection.value?.uid))
      listed.push(connection.value)
    connections.value = listed
    nextConnections.value = result.continueToken
  } catch (e) {
    if (!current.signal.aborted) error.value = errorText(e)
  } finally {
    if (!current.signal.aborted) loading.value = false
  }
}
async function refresh() {
  const type = kind.value?.form.type
  const resourceName = name.value
  if (!type || !resourceName) return
  try {
    const found = await api.getSourceConnection(
      { namespace: session.namespace, type, name: resourceName },
      options(lifetime.signal),
    )
    if (found.name !== name.value || !kind.value?.form.type || typeKey(type) !== key.value) return
    if (connection.value && connection.value.uid !== found.uid)
      throw new Error('Connection identity changed. Select it again before using the source.')
    connection.value = found
    if (!connections.value.some((value) => value.uid === found.uid)) connections.value.push(found)
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  }
}
watch(
  () => kind.value?.key,
  () => {
    error.value = ''
    connections.value = []
    nextConnections.value = ''
    if (kind.value) void load()
  },
)
watch([key, name, () => kind.value?.form.type], () => {
  connection.value = connections.value.find((value) => value.name === name.value)
  if (name.value && kind.value) void refresh()
})
watch(
  [
    key,
    name,
    version,
    config,
    () => sourceRef.value?.uid,
    () => session.epoch,
    () => session.namespace,
  ],
  () => {
    sourceRequest.abort()
    activity.value = false
    browsed.value = false
    entries.value = []
    inspected.value = undefined
    nextSources.value = ''
    browsePath.value = []
    seenTokens.clear()
  },
)
async function source(action: 'browse' | 'inspect', path: SourceEntry[] = [], more = false) {
  const type = kind.value?.form.type
  const selected = connection.value
  if (!available.value || !type || !selected || (action === 'inspect' && inspectIssue.value)) return
  const request = {
    namespace: session.namespace,
    connection: { type, name: selected.name, uid: selected.uid },
  }
  sourceRequest.abort()
  const current = (sourceRequest = new AbortController())
  activity.value = true
  error.value = ''
  try {
    if (action === 'browse') {
      const parent = path.at(-1)?.selector
      const token = more ? nextSources.value : ''
      if (more && seenTokens.has(token))
        throw new Error(
          'The connector repeated a page token. Browse this location again to refresh its sources.',
        )
      const response = await api.browseConnectorSources(
        {
          ...request,
          ...(parent
            ? {
                parent: {
                  schemaVersion: parent.schemaVersion,
                  configJson: unbase64(parent.canonicalJson),
                },
              }
            : {}),
          pageSize: 100,
          pageToken: unbase64(token),
        },
        options(current.signal),
      )
      if (current.signal.aborted) return
      const result = decodeJson<{ entries?: SourceEntry[]; nextPageToken?: string }>(
        response.responseJson,
      )
      if (!more) seenTokens.clear()
      seenTokens.add(token)
      browsePath.value = path
      entries.value = [...(more ? entries.value : []), ...(result.entries || [])]
      browsed.value = true
      nextSources.value = result.nextPageToken || ''
    } else if (config.value) {
      const response = await api.inspectConnectorSource(
        {
          ...request,
          selector: { schemaVersion: version.value, configJson: jsonBytes(config.value) },
        },
        options(current.signal),
      )
      if (!current.signal.aborted) inspected.value = decodeJson<JsonObject>(response.responseJson)
    }
  } catch (e) {
    if (!current.signal.aborted)
      error.value =
        (action === 'inspect'
          ? 'Could not inspect source metadata. '
          : 'Could not browse sources. ') + errorText(e)
  } finally {
    if (!current.signal.aborted) activity.value = false
  }
}
function selectEntry(entry: SourceEntry) {
  if (!entry.selector) return
  if (!entry.selectable) {
    if (canOpenSource(entry)) void source('browse', [...browsePath.value, entry])
    return
  }
  update(
    name.value,
    entry.selector.schemaVersion,
    decodeJson<JsonObject>(unbase64(entry.selector.canonicalJson)),
  )
}
void discover()
onScopeDispose(() => {
  lifetime.abort()
  loadRequest.abort()
  sourceRequest.abort()
})
</script>

<template>
  <section class="connector-source" aria-label="Table source">
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <div class="form-grid">
      <label class="field">
        <span>Connection type</span>
        <Select
          :model-value="key"
          aria-label="Table connection type"
          placeholder="Select a provider type"
          :options="kinds"
          option-value="key"
          option-label="label"
          :disabled="disabled || discovering"
          @update:model-value="chooseKind"
        />
      </label>
      <div v-if="kind" class="field">
        <label :for="connectionId">Connection</label>
        <div class="connector-source-input">
          <Select
            :input-id="connectionId"
            :model-value="name"
            aria-label="Table source connection"
            placeholder="Select a connection"
            :options="connections"
            :loading="loading"
            option-label="name"
            option-value="name"
            :disabled="disabled || !kind.provider.enabled || loading"
            @update:model-value="update($event, version, guided && name !== $event ? null : config)"
          />
          <RefreshButton
            v-if="name"
            label="Refresh source connection"
            outlined
            severity="secondary"
            @click="refresh"
          />
        </div>
      </div>
    </div>
    <p v-if="!discovering && !kinds.length && !error" class="muted">
      Register a source connection before defining a Table.
    </p>
    <Message v-if="kind && !kind.provider.enabled" severity="info">
      This provider is disabled. Existing source details remain available.
    </Message>
    <template v-if="kind">
      <Button
        v-if="nextConnections"
        class="connector-source-more"
        label="More connections"
        size="small"
        text
        :disabled="loading"
        @click="load(true)"
      />
      <section class="connector-source-selector" aria-label="Source selector">
        <h4 v-if="!guided">Source selector</h4>
        <label
          v-if="kind.provider.selectors.length > 1 || (version && !schema)"
          class="field selector-version"
        >
          <span>Selector version</span>
          <Select
            :model-value="version"
            aria-label="Source selector version"
            :options="kind.provider.selectors"
            option-label="schemaVersion"
            option-value="schemaVersion"
            :disabled="disabled || !kind.provider.enabled"
            @update:model-value="update(name, $event, {})"
          />
        </label>
        <BigQuerySourcePicker
          v-if="guided && sourceRef"
          :key="sourceRef.uid"
          :connection="sourceRef"
          :config="config"
          :available="!!available"
          :allow-dataset-import="canImport"
          @select="(v, c) => update(name, v, c)"
          @import-dataset="emit('importDataset', $event)"
        />
        <details v-if="guided && schema && name" class="manual-selector">
          <summary>Enter source manually</summary>
          <DescriptorFields
            :key="key + version"
            :model-value="config"
            :schema="schema"
            label="Source selector"
            :disabled="disabled || !kind.provider.enabled"
            @update:model-value="update(name, version, $event)"
          />
        </details>
        <DescriptorFields
          v-else-if="!guided && schema"
          :key="key + version"
          :model-value="config"
          :schema="schema"
          label="Source selector"
          :disabled="disabled || !kind.provider.enabled"
          @update:model-value="update(name, version, $event)"
        />
        <div class="actions">
          <Button
            v-if="!guided && kind.provider.capabilities.includes('browse')"
            label="Browse sources"
            outlined
            :disabled="!available || activity"
            @click="source('browse')"
          >
            <template #icon><UiIcon name="search" /></template>
          </Button>
          <Button
            v-if="kind.provider.capabilities.includes('inspect')"
            label="Inspect source metadata"
            outlined
            :disabled="!available || !!inspectIssue || activity"
            :title="inspectIssue || undefined"
            @click="source('inspect')"
          >
            <template #icon><UiIcon name="data" /></template>
          </Button>
        </div>
      </section>
      <div v-if="browsed" class="actions">
        <Button
          v-if="browsePath.length"
          label="Back to parent"
          text
          :disabled="activity || !available"
          @click="source('browse', browsePath.slice(0, -1))"
        />
        <Button
          v-if="canImport"
          label="Import tables from this location"
          outlined
          :disabled="activity || !available || !hasImportCandidates"
          @click="importLocation"
        />
      </div>
      <section v-if="browsed" class="connector-source-results" aria-label="Source candidates">
        <h4>Source candidates</h4>
        <p v-if="browsePath.length" class="muted">
          {{ [name, ...browsePath.map((entry) => entry.displayName || 'Source')].join(' / ') }}
        </p>
        <ul v-if="entries.length">
          <li v-for="(entry, index) in entries" :key="index">
            <template v-if="entry.selectable && canOpenSource(entry)">
              <span>{{ entry.displayName || 'Source' }}</span>
              <Button
                label="Open folder"
                :aria-label="'Open ' + (entry.displayName || 'source')"
                text
                :disabled="activity || !available"
                @click="source('browse', [...browsePath, entry])"
              />
              <Button
                label="Import as table"
                :aria-label="'Import ' + (entry.displayName || 'source') + ' as table'"
                text
                :disabled="activity || !available"
                @click="selectEntry(entry)"
              />
            </template>
            <Button
              v-else
              :label="entry.displayName || 'Source'"
              text
              :disabled="
                !available ||
                activity ||
                !entry.selector ||
                (!entry.selectable && !canOpenSource(entry))
              "
              @click="selectEntry(entry)"
            >
              <template #icon><UiIcon :name="entry.selectable ? 'data' : 'chevron'" /></template>
            </Button>
          </li>
        </ul>
        <p v-else class="muted" role="status">No source candidates on this page.</p>
        <Button
          v-if="nextSources"
          label="More sources"
          text
          :disabled="activity"
          @click="source('browse', browsePath, true)"
        />
      </section>
      <section v-if="inspected" class="connector-source-results" aria-label="Source metadata">
        <h4>Source metadata</h4>
        <dl v-if="inspectedFields.length" class="source-columns">
          <div v-for="column in inspectedFields" :key="text(column.name)">
            <dt>{{ column.name }}</dt>
            <dd>{{ text(field(column, 'type.kind')).replace(/^TYPE_KIND_/, '') }}</dd>
          </div>
        </dl>
        <FieldTree
          v-if="inspected.metadata"
          :value="inspected.metadata"
          label="Source statistics"
        />
        <FieldTree
          v-if="inspected.diagnostics"
          :value="inspected.diagnostics"
          label="Inspection diagnostics"
        />
        <details>
          <summary>Inspection details</summary>
          <FieldTree :value="inspected" label="Raw source metadata" />
        </details>
      </section>
    </template>
  </section>
</template>

<style scoped>
.connector-source,
.connector-source-selector {
  display: grid;
  gap: 14px;
  min-width: 0;
}
.connector-source {
  margin-top: 14px;
}
.connector-source-input {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 7px;
}
.connector-source-input:has(.refresh-button) {
  grid-template-columns: minmax(0, 1fr) auto;
}
.connector-source-more,
.selector-version {
  justify-self: start;
}
.selector-version {
  width: min(100%, 240px);
}
.connector-source-selector {
  border-top: 1px solid var(--color-border);
  padding-top: 14px;
}
.connector-source h4,
.connector-source p,
.connector-source-results ul {
  margin: 0;
}
.connector-source h4 {
  font-size: 0.95rem;
}
.connector-source-results {
  padding: 14px;
  background: var(--color-background);
  border: 1px solid var(--color-border);
  border-radius: 8px;
  min-width: 0;
}
.connector-source-results ul {
  display: grid;
  padding: 0;
  list-style: none;
}
.connector-source-results li + li {
  border-top: 1px solid var(--color-border);
}
.connector-source-results li :deep(.p-button) {
  justify-content: flex-start;
  width: 100%;
  text-align: left;
  overflow-wrap: anywhere;
}
.connector-source-results p {
  padding-block: 8px;
}
.manual-selector summary {
  cursor: pointer;
  margin-bottom: 8px;
}
.source-columns {
  margin: 0;
}
.source-columns > div {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 8px;
  padding-block: 4px;
}
.source-columns dd {
  margin: 0;
  color: var(--color-muted);
}
</style>
