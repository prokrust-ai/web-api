<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Checkbox from 'primevue/checkbox'
import Button from 'primevue/button'
import FieldHelp from './FieldHelp.vue'
import UiIcon from './UiIcon.vue'
import ConnectorSourceForm from './ConnectorSourceForm.vue'
import type { DatasetImportSource } from '../dataset-import'
import StructuredFields from './StructuredFields.vue'
import { tableSchema, type Schema } from '../config-schemas'
import { cloneSpec, patchTableColumn } from '../table-definition'
import { array, object, text } from '../resources'
import type { JsonObject, JsonValue } from '@bufbuild/protobuf'
const props = defineProps<{
  modelValue: JsonObject
  disabled?: boolean
  focusColumn?: string
  allowDatasetImport?: boolean
  fixedSource?: boolean
}>()
const emit = defineEmits<{
  'update:modelValue': [value: JsonObject]
  importDataset: [value: DatasetImportSource]
}>()
const query = ref(''),
  root = ref<HTMLElement>()
const columns = computed(() => array(props.modelValue.columns).map(object))
const visible = computed(() =>
  columns.value
    .map((column, index) => ({ column, index }))
    .filter(({ column }) => text(column.name).toLowerCase().includes(query.value.toLowerCase())),
)
const physical = [
  'Boolean',
  'Int64',
  'Float64',
  'Utf8',
  'TimestampNanosecondUtc',
  'ListBoolean',
  'ListInt64',
  'ListUtf8',
]
const roles = ['Id', 'Timestamp', 'Numerical', 'Categorical', 'Text', 'Multicategorical', 'Ignored']
const knownKeys = [
  'source',
  'ingestion',
  'columns',
  'primaryKey',
  'eventTime',
  'candidateEndTime',
  'featureTimePolicy',
]
const unknown = computed(() =>
  Object.keys(props.modelValue).filter((key) => !knownKeys.includes(key)),
)
function schemaFor(keys: string[]): Schema {
  return {
    type: 'object',
    properties: Object.fromEntries(keys.map((key) => [key, tableSchema.properties![key]!])),
    required: (tableSchema.required || []).filter((key) => keys.includes(key)),
  }
}
const conversionSchema = schemaFor(['ingestion'])
function group(keys: string[]) {
  return Object.fromEntries(
    keys.filter((key) => key in props.modelValue).map((key) => [key, props.modelValue[key]]),
  ) as JsonObject
}
function patchGroup(keys: string[], value: JsonObject) {
  const next = cloneSpec(props.modelValue)
  for (const key of keys) {
    if (key in value) next[key] = value[key]
    else delete next[key]
  }
  emit('update:modelValue', next)
}
function patch(key: string, value: JsonValue | undefined) {
  const next = cloneSpec(props.modelValue)
  if (value === undefined) delete next[key]
  else next[key] = value
  if (key === 'featureTimePolicy' && value === 'Static') delete next.eventTime
  emit('update:modelValue', next)
}
function columnPatch(index: number, key: string, value: JsonValue | undefined) {
  emit('update:modelValue', patchTableColumn(props.modelValue, index, key, value))
}
function addColumn() {
  const next = cloneSpec(props.modelValue)
  next.columns = [
    ...array(next.columns),
    { name: '', physicalType: 'Utf8', semanticType: 'Ignored', feature: false },
  ]
  emit('update:modelValue', next)
}
function removeColumn(index: number) {
  const next = cloneSpec(props.modelValue)
  next.columns = array(next.columns).filter((_, i) => i !== index)
  emit('update:modelValue', next)
}
async function focus() {
  if (!props.focusColumn) return
  query.value = ''
  await nextTick()
  const index = columns.value.findIndex((column) => column.name === props.focusColumn)
  const el = root.value?.querySelector<HTMLElement>(`[data-column-index="${index}"]`)
  el?.scrollIntoView({ block: 'center' })
  el?.querySelector<HTMLElement>('input')?.focus()
}
onMounted(focus)
watch(() => props.focusColumn, focus)
</script>
<template>
  <div ref="root" class="stack table-spec-editor">
    <details v-if="allowDatasetImport && !fixedSource" class="panel spec-section" open>
      <summary>Source and discovery</summary>
      <ConnectorSourceForm
        :model-value="object(modelValue.source)"
        :disabled="disabled"
        :allow-dataset-import="allowDatasetImport"
        @import-dataset="emit('importDataset', $event)"
        @update:model-value="patch('source', $event)"
      />
    </details>
    <section class="stack panel spec-section" aria-label="Table columns editor">
      <header class="actions between">
        <h3>
          <UiIcon name="data" />
          Columns
          <FieldHelp
            label="Editing columns"
            text="Update dependent keys and source mappings explicitly when you rename or remove a column."
          />
        </h3>
        <Button label="Add column" outlined size="small" :disabled="disabled" @click="addColumn">
          <template #icon><UiIcon name="plus" /></template>
        </Button>
      </header>
      <label v-if="columns.length" class="field column-search">
        <span>
          Find column<FieldHelp
            label="Find definition column"
            text="Filter by name. Saving uses the complete definition."
          />
        </span>
        <InputText
          v-model="query"
          aria-label="Find definition column"
          placeholder="Search by column name"
        />
      </label>
      <div
        v-for="{ column, index } in visible"
        :key="index"
        class="column-editor-row"
        :data-column-index="index"
      >
        <label class="field"
          ><span
            >Column {{ index + 1 }} name<FieldHelp
              :label="`Column ${index + 1} name`"
              text="Output column name. Source mappings, primary key and event-time references are preserved; update them explicitly if the name changes." /></span
          ><InputText
            :model-value="text(column.name)"
            :aria-label="`Column ${index + 1} name`"
            :disabled="disabled"
            @update:model-value="columnPatch(index, 'name', String($event))"
        /></label>
        <label class="field"
          ><span
            >Physical type<FieldHelp
              :label="`Column ${index + 1} physical type`"
              text="Declared stored type after conversion. Source conversion settings remain unchanged until explicitly edited." /></span
          ><Select
            :model-value="column.physicalType"
            :options="physical"
            :aria-label="`Column ${index + 1} physical type`"
            :disabled="disabled"
            @update:model-value="columnPatch(index, 'physicalType', $event)"
        /></label>
        <label class="field"
          ><span
            >Semantic role<FieldHelp
              :label="`Column ${index + 1} semantic role`"
              text="Id supports Int64 or Utf8; Timestamp requires TimestampNanosecondUtc. A role change does not change the primary key or feature flag." /></span
          ><Select
            :model-value="column.semanticType"
            :options="roles"
            :aria-label="`Column ${index + 1} semantic role`"
            :disabled="disabled"
            @update:model-value="columnPatch(index, 'semanticType', $event)"
        /></label>
        <label class="column-feature"
          ><Checkbox
            :model-value="column.feature === true"
            binary
            :input-id="`table-feature-${index}`"
            :disabled="disabled"
            :aria-label="`Column ${index + 1} feature`"
            @update:model-value="columnPatch(index, 'feature', $event === true)" /><span
            >Feature</span
          ><FieldHelp
            :label="`Column ${index + 1} feature`"
            text="Include this column as a model feature where supported. This flag is independent of primary key selection."
        /></label>
        <Button
          label="Remove"
          :aria-label="`Remove column ${index + 1}`"
          severity="danger"
          size="small"
          text
          :disabled="disabled"
          @click="removeColumn(index)"
        />
        <label
          v-if="
            (column.semanticType === 'Multicategorical' && column.physicalType === 'ListUtf8') ||
            column.multicategoricalDelimiter != null
          "
          class="field column-delimiter"
          ><span
            >Source delimiter (optional)<FieldHelp
              :label="`Column ${index + 1} source delimiter`"
              text="Split a Utf8 source into a ListUtf8 multicategorical column using this nonempty delimiter. Requires an explicit ingestion recipe; leave empty for a native list source." /></span
          ><InputText
            :model-value="text(column.multicategoricalDelimiter)"
            :aria-label="`Column ${index + 1} source delimiter`"
            :disabled="disabled"
            @update:model-value="
              columnPatch(index, 'multicategoricalDelimiter', $event ? String($event) : undefined)
            "
        /></label>
      </div>
      <p v-if="!visible.length" class="muted">
        {{
          columns.length
            ? 'No columns match this search.'
            : 'Add a column to define your Table schema.'
        }}
      </p>
    </section>
    <section class="panel stack spec-section" aria-label="Table key and time policy">
      <h3><UiIcon name="key" /> Key and feature time</h3>
      <div class="form-grid">
        <label class="field"
          ><span
            >Primary key<FieldHelp
              label="Primary key"
              text="Choose an existing Int64 or Utf8 Id column. Ingestion validates uniqueness. Making another column Id does not change this choice." /></span
          ><Select
            :model-value="modelValue.primaryKey"
            :options="
              columns
                .filter(
                  (c) =>
                    c.semanticType === 'Id' && ['Int64', 'Utf8'].includes(text(c.physicalType)),
                )
                .map((c) => c.name)
            "
            aria-label="Definition primary key"
            :disabled="disabled"
            @update:model-value="patch('primaryKey', $event)"
        /></label>
        <label class="field"
          ><span
            >Feature time policy<FieldHelp
              label="Feature time policy"
              text="Static omits eventTime. RowEventTime uses an existing Timestamp column for point-in-time filtering. Switching to Static explicitly removes eventTime." /></span
          ><Select
            :model-value="modelValue.featureTimePolicy"
            :options="['Static', 'RowEventTime']"
            aria-label="Definition feature time policy"
            :disabled="disabled"
            @update:model-value="patch('featureTimePolicy', $event)"
        /></label>
        <label v-if="modelValue.featureTimePolicy === 'RowEventTime'" class="field"
          ><span
            >Event-time column<FieldHelp
              label="Event-time column"
              text="An existing Timestamp column stored as TimestampNanosecondUtc. No timezone or conversion rule is inferred." /></span
          ><Select
            :model-value="modelValue.eventTime"
            :options="
              columns
                .filter(
                  (c) =>
                    c.semanticType === 'Timestamp' && c.physicalType === 'TimestampNanosecondUtc',
                )
                .map((c) => c.name)
            "
            aria-label="Definition event-time column"
            :disabled="disabled"
            @update:model-value="patch('eventTime', $event)"
        /></label>
        <label class="field"
          ><span
            >Candidate end-time column (optional)<FieldHelp
              label="Candidate end-time column"
              text="An optional Timestamp column marking when a link candidate stops being available." /></span
          ><Select
            :model-value="modelValue.candidateEndTime ?? null"
            :options="
              columns
                .filter(
                  (c) =>
                    c.semanticType === 'Timestamp' && c.physicalType === 'TimestampNanosecondUtc',
                )
                .map((c) => c.name)
            "
            aria-label="Definition candidate end-time column"
            :disabled="disabled"
            show-clear
            @update:model-value="patch('candidateEndTime', $event || undefined)"
        /></label>
      </div>
    </section>

    <details v-if="!allowDatasetImport && !fixedSource" class="panel spec-section" open>
      <summary>Source and discovery</summary>
      <ConnectorSourceForm
        :model-value="object(modelValue.source)"
        :disabled="disabled"
        @update:model-value="patch('source', $event)"
      />
    </details>
    <details class="panel spec-section">
      <summary>Conversions and source mappings</summary>
      <p class="muted conversion-hint">
        Add an ingestion recipe to map source fields or configure conversions, null tokens and
        workers.
      </p>
      <StructuredFields
        :model-value="group(['ingestion'])"
        :schema="conversionSchema"
        label="Table conversions"
        path-prefix="spec"
        :disabled="disabled"
        @update:model-value="patchGroup(['ingestion'], $event)"
      />
    </details>
    <p v-if="unknown.length" class="muted">
      Stored fields outside this editor: {{ unknown.join(', ') }}.
    </p>
  </div>
</template>
<style scoped>
.table-spec-editor,
.column-editor-row,
.field {
  min-width: 0;
}
.table-spec-editor {
  gap: 14px;
  container-type: inline-size;
}
.spec-section {
  gap: 12px;
  padding: 14px;
}
.spec-section h3 {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  font-size: 1rem;
}
.spec-section h3 > .ui-icon {
  color: var(--color-primary);
}
.spec-section p {
  margin: 0;
  font-size: 0.875rem;
}
.spec-section .conversion-hint {
  margin: 12px 0;
}
.column-search {
  width: min(100%, 340px);
}
.column-editor-row {
  display: grid;
  grid-template-columns: minmax(0, 1.3fr) minmax(0, 1fr) minmax(0, 1fr) auto auto;
  gap: 10px;
  align-items: end;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  padding: 10px;
  background: var(--color-background);
}
.column-feature {
  display: flex;
  gap: 6px;
  align-items: center;
  min-height: 34px;
}
.column-delimiter {
  grid-column: 1 / -1;
}
.column-editor-row :deep(.p-inputtext),
.column-editor-row :deep(.p-select) {
  width: 100%;
  min-width: 0;
}
.column-editor-row :deep(.p-button) {
  justify-self: start;
}
summary {
  cursor: pointer;
  font-weight: 600;
}
@container (max-width: 680px) {
  .column-editor-row {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
@container (max-width: 360px) {
  .column-editor-row {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
