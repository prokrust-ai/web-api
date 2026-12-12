<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Message from 'primevue/message'
import { catalog, providerCatalog, options, session, errorText } from '../api'
import { decodeJson, unbase64, type SourceEntry } from '../connectors'
import { array, object, text } from '../resources'
import {
  datasetDraft,
  importIssues,
  inspectedColumns,
  type ImportDraft,
  type DatasetImportSource,
} from '../dataset-import'
import TableSpecEditor from './TableSpecEditor.vue'
import FieldTree from './FieldTree.vue'
import type { JsonObject } from '@bufbuild/protobuf'

const props = defineProps<{ source: DatasetImportSource }>()
const emit = defineEmits<{ back: []; done: []; busy: [value: boolean] }>()
const bigQueryDataset = computed(() => props.source.sourceKind === 'bigquery-dataset')
const rows = ref<ImportDraft[]>([])
const step = ref<'select' | 'edit' | 'review' | 'results'>('select')
const activeId = ref('')
const loading = ref(false),
  inspecting = ref(false),
  saving = ref(false)
const error = ref(''),
  next = ref(''),
  started = ref(false)
const selected = computed(() => rows.value.filter((r) => r.selected))
const pending = computed(() => selected.value.filter((r) => !r.created))
const created = computed(() => selected.value.filter((r) => r.created))
const issues = computed(
  () => new Map(pending.value.map((r) => [r.id, importIssues(r, selected.value)])),
)
const active = computed(() => pending.value.find((r) => r.id === activeId.value))
const ready = computed(
  () => pending.value.length > 0 && pending.value.every((r) => !issues.value.get(r.id)?.length),
)
const controller = new AbortController()
const epoch = session.epoch
const current = () =>
  !controller.signal.aborted &&
  session.epoch === epoch &&
  session.namespace === props.source.namespace
onScopeDispose(() => controller.abort())
watch(saving, (value) => emit('busy', value), { flush: 'sync' })
const seenTokens = new Set<string>()
const seenIds = new Set<string>()
async function loadPages(all: boolean) {
  if (loading.value || !current()) return
  loading.value = true
  error.value = ''
  try {
    while (!started.value || next.value) {
      const pageToken = next.value
      if (seenTokens.has(pageToken))
        throw new Error(
          'The connector repeated a page token. Reopen this location to refresh its sources.',
        )
      const result = await providerCatalog.browseConnectorSources(
        {
          namespace: props.source.namespace,
          connection: props.source.connection,
          ...(props.source.parent && {
            parent: {
              schemaVersion: props.source.parent.schemaVersion,
              configJson: unbase64(props.source.parent.canonicalJson),
            },
          }),
          pageSize: 100,
          pageToken: unbase64(pageToken),
        },
        options(controller.signal),
      )
      if (!current()) return
      const page = decodeJson<{ entries?: SourceEntry[]; nextPageToken?: string }>(
        result.responseJson,
      )
      const drafts = (page.entries || []).map((entry) => datasetDraft(entry, props.source))
      for (const draft of drafts)
        if (draft && !seenIds.has(draft.id)) {
          seenIds.add(draft.id)
          rows.value.push(draft)
        }
      seenTokens.add(pageToken)
      started.value = true
      next.value = page.nextPageToken || ''
      if (!all) break
    }
    if (all)
      rows.value.forEach((row) => {
        row.selected = true
      })
  } catch (e) {
    if (current()) error.value = errorText(e)
  } finally {
    loading.value = false
  }
}
async function edit(row: ImportDraft, retry = false) {
  activeId.value = row.id
  step.value = 'edit'
  if (row.inspected || (row.inspectionAttempted && !retry) || inspecting.value || !current()) return
  row.inspectionAttempted = true
  inspecting.value = true
  try {
    const result = await providerCatalog.inspectConnectorSource(
      {
        namespace: props.source.namespace,
        connection: props.source.connection,
        selector: {
          schemaVersion: row.selector.schemaVersion,
          configJson: unbase64(row.selector.canonicalJson),
        },
      },
      options(controller.signal),
    )
    if (!current()) return
    const schema = inspectedColumns(decodeJson<JsonObject>(result.responseJson))
    // Retrying a failed inspection must preserve a manually edited definition.
    if (!Array.isArray(row.spec.columns) || !row.spec.columns.length)
      row.spec.columns = schema.columns
    row.notices = schema.notices
    row.inspected = true
    row.error = ''
  } catch (e) {
    if (current()) row.error = errorText(e)
  } finally {
    inspecting.value = false
  }
}
const columns = computed(() => array(active.value?.spec.columns).map(object))
const tableOptions = computed(() =>
  pending.value.map((row) => ({
    value: row.id,
    label: issues.value.get(row.id)?.length ? row.label : row.label + ' · Ready',
  })),
)
const keyOptions = computed(() =>
  columns.value
    .filter((column) => ['Utf8', 'Int64'].includes(text(column.physicalType)))
    .map((column) => text(column.name)),
)
const timeOptions = computed(() => [
  { value: 'static', label: 'Static' },
  ...columns.value
    .filter((column) => column.physicalType === 'TimestampNanosecondUtc')
    .map((column) => ({
      value: 'column:' + column.name,
      label: 'Row event time · ' + column.name,
    })),
])
function chooseTable(id: string) {
  const row = pending.value.find((row) => row.id === id)
  if (row) void edit(row)
}
function chooseKey(key: string) {
  if (!active.value) return
  active.value.spec.primaryKey = key
  const column = columns.value.find((c) => c.name === key)
  if (column) {
    column.semanticType = 'Id'
    column.feature = false
  }
}
function chooseTime(value: string) {
  if (!active.value) return
  const spec = active.value.spec
  if (value === 'static') {
    spec.featureTimePolicy = 'Static'
    delete spec.eventTime
  } else if (value.startsWith('column:')) {
    const name = value.slice(7)
    const column = columns.value.find((c) => c.name === name)
    if (column) {
      spec.featureTimePolicy = 'RowEventTime'
      spec.eventTime = name
      column.semanticType = 'Timestamp'
      column.feature = false
    }
  }
}
async function create() {
  if (!ready.value || saving.value || !current()) return
  saving.value = true
  error.value = ''
  try {
    const connection = await providerCatalog.getSourceConnection(
      {
        namespace: props.source.namespace,
        type: props.source.connection.type,
        name: props.source.connection.name,
      },
      options(controller.signal),
    )
    if (!current()) return
    if (connection.uid !== props.source.connection.uid)
      throw new Error(
        'The source connection was replaced. Reopen this location using its current connection.',
      )
    step.value = 'results'
    for (const row of [...pending.value]) {
      if (!current()) return
      try {
        await catalog.createTable(
          { namespace: props.source.namespace, name: row.name, spec: row.spec },
          options(controller.signal),
        )
        row.created = true
        row.error = ''
      } catch (e) {
        if (current()) row.error = errorText(e)
      }
    }
  } catch (e) {
    if (current()) error.value = errorText(e)
  } finally {
    saving.value = false
  }
}
void loadPages(false)
</script>

<template>
  <section
    class="stack dataset-import"
    :aria-label="bigQueryDataset ? 'Import dataset tables' : 'Import source tables'"
  >
    <header>
      <h2>Import tables from {{ source.datasetLabel }}</h2>
      <p>
        Creates Table definitions in {{ source.namespace }}. Prepare a snapshot to read source data.
      </p>
    </header>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <template v-if="step === 'select'">
      <div class="actions">
        <Button
          :label="
            bigQueryDataset ? 'Select all tables in dataset' : 'Select all tables in this location'
          "
          :loading="loading"
          :disabled="loading"
          @click="loadPages(true)"
        />
        <Button
          label="Clear selection"
          text
          :disabled="loading || !selected.length"
          @click="rows.forEach((r) => (r.selected = false))"
        />
      </div>
      <p aria-live="polite">
        {{ selected.length }} selected · {{ rows.length }} eligible tables loaded
      </p>
      <label v-for="row in rows" :key="row.id" class="dataset-choice">
        <input v-model="row.selected" type="checkbox" :disabled="loading" /> {{ row.label }}
      </label>
      <p v-if="started && !rows.length && !next" role="status">
        No importable tables in this {{ bigQueryDataset ? 'dataset' : 'location' }}.
      </p>
      <Button
        v-if="next || (!started && error)"
        label="Load tables"
        outlined
        :disabled="loading"
        @click="loadPages(false)"
      />
      <div class="actions">
        <Button label="Back to single table" text @click="emit('back')" />
        <Button
          label="Configure selected tables"
          :disabled="!selected.length || loading"
          @click="edit(selected[0]!)"
        />
      </div>
    </template>
    <template v-else-if="step === 'edit' && active">
      <label class="field">
        <span>Source table to configure</span>
        <Select
          aria-label="Source table to configure"
          :model-value="activeId"
          :options="tableOptions"
          option-label="label"
          option-value="value"
          :disabled="inspecting"
          @update:model-value="chooseTable"
        />
      </label>
      <p>
        For each table, assign an Id column and primary key, then choose the feature-time policy.
      </p>
      <Message v-if="active.error" severity="warn">{{ active.error }}</Message>
      <Button
        v-if="active.error && !active.inspected"
        label="Retry inspection"
        text
        :disabled="inspecting"
        @click="edit(active, true)"
      />
      <p v-if="inspecting" role="status">Inspecting {{ active.label }}…</p>
      <template v-else>
        <ul v-if="active.notices.length">
          <li v-for="notice in active.notices" :key="notice">{{ notice }}</li>
        </ul>
        <label class="field"
          ><span>Table definition name</span><InputText v-model.trim="active.name"
        /></label>
        <div class="form-grid">
          <label class="field"
            ><span>Primary key</span>
            <Select
              aria-label="Primary key"
              :model-value="active.spec.primaryKey || null"
              placeholder="Select a primary key"
              :options="keyOptions"
              @update:model-value="chooseKey"
            />
          </label>
          <label class="field"
            ><span>Feature time</span>
            <Select
              aria-label="Feature time"
              :model-value="
                active.spec.featureTimePolicy === 'Static'
                  ? 'static'
                  : active.spec.eventTime
                    ? 'column:' + active.spec.eventTime
                    : null
              "
              placeholder="Select a time policy"
              :options="timeOptions"
              option-label="label"
              option-value="value"
              @update:model-value="chooseTime"
            />
          </label>
        </div>
        <details :key="active.id" open>
          <summary>Edit columns, features and conversions ({{ columns.length }} columns)</summary>
          <TableSpecEditor v-model="active.spec" fixed-source />
        </details>
        <ul v-if="issues.get(active.id)?.length" aria-label="Required changes">
          <li v-for="issue in issues.get(active.id)" :key="issue">{{ issue }}</li>
        </ul>
      </template>
      <div class="actions">
        <Button
          v-if="!created.length"
          label="Change selection"
          text
          :disabled="inspecting"
          @click="step = 'select'"
        />
        <Button
          v-if="pending.indexOf(active) > 0"
          label="Previous table"
          outlined
          :disabled="inspecting"
          @click="edit(pending[pending.indexOf(active) - 1]!)"
        />
        <Button
          v-if="pending.indexOf(active) < pending.length - 1"
          label="Next table"
          outlined
          :disabled="inspecting"
          @click="edit(pending[pending.indexOf(active) + 1]!)"
        />
        <Button
          label="Review definitions"
          :disabled="!ready || inspecting"
          @click="step = 'review'"
        />
      </div>
    </template>
    <template v-else-if="step === 'review'">
      <h3>
        Review {{ pending.length }} table {{ pending.length === 1 ? 'definition' : 'definitions' }}
      </h3>
      <p>
        Existing definitions keep their names and contents. A name conflict will be reported for
        that table.
      </p>
      <details v-for="row in pending" :key="row.id" class="panel">
        <summary>{{ row.label }} → {{ row.name }}</summary>
        <FieldTree :value="row.spec" label="Reviewed Table definition" />
      </details>
      <div class="actions">
        <Button label="Back to definitions" text :disabled="saving" @click="edit(pending[0]!)" />
        <Button
          label="Create reviewed definitions"
          :loading="saving"
          :disabled="saving || !ready"
          @click="create"
        />
      </div>
    </template>
    <template v-else-if="step === 'results'">
      <p role="status">
        {{
          saving
            ? 'Creating definitions…'
            : `Created ${created.length} of ${selected.length} table definitions.`
        }}
      </p>
      <ul>
        <li v-for="row in selected" :key="row.id">
          {{ row.name }} — {{ row.created ? 'Created' : row.error || 'Pending' }}
        </li>
      </ul>
      <div class="actions">
        <Button
          v-if="pending.length"
          label="Edit remaining definitions"
          outlined
          :disabled="saving"
          @click="edit(pending[0]!)"
        />
        <Button label="Return to tables" :disabled="saving" @click="emit('done')" />
      </div>
    </template>
  </section>
</template>
<style scoped>
.dataset-import {
  gap: 14px;
}
.dataset-import header p {
  color: var(--color-text-muted);
}
.dataset-choice {
  display: flex;
  align-items: center;
  gap: 8px;
}
.dataset-import .field {
  max-width: 32rem;
}
.dataset-import details {
  padding: 12px;
}
.dataset-import summary {
  cursor: pointer;
  overflow-wrap: anywhere;
}
</style>
