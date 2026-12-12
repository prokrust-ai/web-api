<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import Button from 'primevue/button'
import Select from 'primevue/select'
import Message from 'primevue/message'
import { errorText, options, providerCatalog, session } from '../api'
import { canOpenSource, decodeJson, unbase64, type SourceEntry } from '../connectors'
import type { DatasetImportSource } from '../dataset-import'

const props = defineProps<{
  connection: DatasetImportSource['connection']
  config: JsonObject | null
  available: boolean
  allowDatasetImport?: boolean
}>()
const emit = defineEmits<{
  select: [version: string, config: JsonObject | null]
  importDataset: [source: DatasetImportSource]
}>()
type Choice = {
  value: string
  label: string
  selector: NonNullable<SourceEntry['selector']>
  disabled: boolean
}
const datasets = ref<Choice[]>([])
const tables = ref<Choice[]>([])
const dataset = ref('')
const table = computed(() => (typeof props.config?.table === 'string' ? props.config.table : ''))
const selectedDataset = computed(() =>
  datasets.value.find((entry) => entry.value === dataset.value),
)
const nextPage = ref('')
const error = ref('')
const loadingDatasets = ref(false)
const loadingTables = ref(false)
let rootRequest = new AbortController()
let tableRequest = new AbortController()
function choices(entries: SourceEntry[], level: 'dataset' | 'table') {
  return entries.flatMap((entry) => {
    if (!entry.selector || entry.selector.schemaVersion !== 'v1') return []
    if (level === 'dataset' && !canOpenSource(entry)) return []
    const config = decodeJson<JsonObject>(unbase64(entry.selector.canonicalJson))
    const value = config[level]
    if (
      config.kind !== level ||
      typeof value !== 'string' ||
      (level === 'table' && config.dataset !== dataset.value)
    )
      return []
    return [
      {
        value,
        label: entry.displayName || value,
        selector: entry.selector,
        disabled: level === 'table' && !entry.selectable,
      },
    ]
  })
}
async function browse(signal: AbortSignal, parent?: Choice, token = '') {
  const result = await providerCatalog.browseConnectorSources(
    {
      namespace: session.namespace,
      connection: props.connection,
      pageSize: 100,
      ...(parent
        ? {
            parent: {
              schemaVersion: parent.selector.schemaVersion,
              configJson: unbase64(parent.selector.canonicalJson),
            },
          }
        : {}),
      pageToken: token ? unbase64(token) : new Uint8Array(),
    },
    options(signal),
  )
  return decodeJson<{ entries?: SourceEntry[]; nextPageToken?: string }>(result.responseJson)
}
async function loadTables(more = false) {
  tableRequest.abort()
  const request = (tableRequest = new AbortController())
  const parent = selectedDataset.value
  if (!more) {
    tables.value = []
    nextPage.value = ''
  }
  if (!props.available || !parent) {
    loadingTables.value = false
    return
  }
  error.value = ''
  loadingTables.value = true
  try {
    const page = await browse(request.signal, parent, more ? nextPage.value : '')
    if (request.signal.aborted) return
    tables.value = [...tables.value, ...choices(page.entries || [], 'table')]
    nextPage.value = page.nextPageToken || ''
  } catch (e) {
    if (!request.signal.aborted) error.value = 'Could not list tables. ' + errorText(e)
  } finally {
    if (!request.signal.aborted) loadingTables.value = false
  }
}
async function loadDatasets() {
  rootRequest.abort()
  tableRequest.abort()
  const request = (rootRequest = new AbortController())
  datasets.value = []
  tables.value = []
  nextPage.value = ''
  loadingTables.value = false
  error.value = ''
  if (!props.available) {
    loadingDatasets.value = false
    return
  }
  loadingDatasets.value = true
  try {
    // The released BigQuery connection accepts at most 16 datasets per connection.
    const page = await browse(request.signal)
    if (request.signal.aborted) return
    datasets.value = choices(page.entries || [], 'dataset')
    if (!dataset.value && datasets.value.length === 1) dataset.value = datasets.value[0]!.value
  } catch (e) {
    if (!request.signal.aborted) error.value = 'Could not list datasets. ' + errorText(e)
  } finally {
    if (!request.signal.aborted) loadingDatasets.value = false
  }
}
watch(
  () => props.config?.dataset,
  (value) => {
    if (typeof value === 'string') dataset.value = value
  },
  { immediate: true },
)
watch(() => props.available, loadDatasets, { immediate: true })
watch(selectedDataset, () => {
  void loadTables()
})
function chooseDataset(value: string) {
  dataset.value = value
  emit('select', 'v1', null)
}
function chooseTable(value: string) {
  const entry = tables.value.find((t) => t.value === value && !t.disabled)
  if (entry)
    emit(
      'select',
      entry.selector.schemaVersion,
      decodeJson<JsonObject>(unbase64(entry.selector.canonicalJson)),
    )
}
function importDataset() {
  const selected = selectedDataset.value
  if (selected)
    emit('importDataset', {
      namespace: session.namespace,
      connection: props.connection,
      datasetLabel: selected.label,
      sourceKind: 'bigquery-dataset',
      parent: selected.selector,
    })
}
onScopeDispose(() => {
  rootRequest.abort()
  tableRequest.abort()
})
</script>
<template>
  <div class="form-grid">
    <label class="field"
      ><span>Dataset</span>
      <Select
        aria-label="Dataset"
        placeholder="Select a dataset"
        :model-value="dataset"
        :options="datasets"
        option-label="label"
        option-value="value"
        :disabled="!available || loadingDatasets"
        :loading="loadingDatasets"
        @update:model-value="chooseDataset"
      >
        <template #value="slot">{{
          selectedDataset?.label || dataset || slot.placeholder
        }}</template>
      </Select>
    </label>
    <label class="field"
      ><span>Table</span>
      <Select
        aria-label="Source table"
        placeholder="Select a table"
        :model-value="table"
        :options="tables"
        option-label="label"
        option-value="value"
        option-disabled="disabled"
        :disabled="!available || !selectedDataset || loadingTables"
        :loading="loadingTables"
        filter
        @update:model-value="chooseTable"
      >
        <template #value="slot">{{
          tables.find((entry) => entry.value === table)?.label || table || slot.placeholder
        }}</template>
      </Select>
    </label>
  </div>
  <div v-if="nextPage || (allowDatasetImport && selectedDataset && available)" class="actions">
    <Button
      v-if="nextPage"
      label="More tables"
      text
      :disabled="loadingTables"
      @click="loadTables(true)"
    />
    <Button
      v-if="allowDatasetImport && selectedDataset && available"
      label="Import tables from this dataset"
      :disabled="loadingTables || (!nextPage && !tables.some((table) => !table.disabled))"
      outlined
      @click="importDataset"
    />
  </div>
  <Message v-if="error" severity="error" role="alert"
    >{{ error }}
    <Button label="Retry" text @click="selectedDataset ? loadTables(!!nextPage) : loadDatasets()"
  /></Message>
</template>
