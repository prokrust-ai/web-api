<script setup lang="ts">
import { linkedModel } from '../query-history'
import { resourceTitle } from '../resource-title'
import ResourceTitleEdit from './ResourceTitleEdit.vue'
import { queryKinds, useQueryContext } from '../query-context'

import Button from 'primevue/button'
import DataTable from 'primevue/datatable'
import Column from 'primevue/column'
import StatusGlyph from './StatusGlyph.vue'
import Message from 'primevue/message'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import UiIcon from './UiIcon.vue'
import { catalog, options, session, type Kind } from '../api'
import SnapshotHistory from './SnapshotHistory.vue'
import DeleteResource from './DeleteResource.vue'
import { useList, phase, ready, licenseAdmission, field } from '../resources'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const context = useQueryContext()
const props = defineProps<{ kind: Kind; title: string; revision?: number; disabled?: boolean }>()
const emit = defineEmits<{ select: [resource: Resource, kind?: Kind] }>()
const { rows, loading, error, next, load } = useList(() => props.kind)
import { watch, ref, computed, onScopeDispose } from 'vue'
const snapshotKind = computed(() =>
  props.kind === 'Table' ? 'TableSnapshot' : props.kind === 'Graph' ? 'GraphSnapshot' : undefined,
)
const expanded = ref<Record<string, boolean>>({})
const search = ref('')
const status = ref('')
const statuses = computed(() => [
  { label: 'All statuses', value: '' },
  ...[...new Set(rows.value.map(phase))].sort().map((value) => ({ label: value, value })),
])
function display(resource: Resource) {
  return resourceTitle(props.kind, resource, context?.rows.value)
}
const selectedModels = computed(
  () =>
    new Set(
      (context?.rows.value.TrainingStudy || []).map((study) =>
        field(study.status, 'winner.modelRef.uid'),
      ),
    ),
)
const modelTitles = computed(() => {
  const titles = new Map<string, string>()
  if (!context || !['PredictionRun', 'InferenceEndpoint'].includes(props.kind)) return titles
  for (const resource of rows.value) {
    const model = linkedModel(resource, context.rows.value)
    if (model)
      titles.set(
        resource.uid,
        props.kind === 'InferenceEndpoint'
          ? model.name
          : resourceTitle('Model', model, context.rows.value),
      )
  }
  return titles
})
function updated(resource: Resource) {
  if (context && queryKinds.includes(props.kind))
    return context.updateResource(props.kind, resource)
  const index = rows.value.findIndex((row) => row.uid === resource.uid)
  if (index >= 0) rows.value[index] = resource
}
const visibleRows = computed(() => {
  const needle = search.value.trim().toLocaleLowerCase()
  return rows.value.filter(
    (resource) =>
      (!needle ||
        resource.name.toLocaleLowerCase().includes(needle) ||
        display(resource).toLocaleLowerCase().includes(needle) ||
        modelTitles.value.get(resource.uid)?.toLocaleLowerCase().includes(needle)) &&
      (!status.value || phase(resource) === status.value),
  )
})
function clearFilters() {
  search.value = ''
  status.value = ''
}
const counts = ref<Record<string, { total: number; running: number; failed: number } | undefined>>(
  {},
)
let countController = new AbortController()
async function loadCounts() {
  countController.abort()
  const current = (countController = new AbortController())
  const kind = snapshotKind.value
  if (!kind) return
  const parents = [...rows.value]
  counts.value = Object.fromEntries(
    parents
      .filter((parent) => counts.value[parent.uid])
      .map((parent) => [parent.uid, counts.value[parent.uid]]),
  )
  let index = 0
  await Promise.all(
    Array.from({ length: Math.min(4, parents.length) }, async () => {
      while (!current.signal.aborted) {
        const parent = parents[index++]
        if (!parent) return
        try {
          const result = await catalog.listSnapshotHistory(
            {
              namespace: session.namespace,
              snapshotKind: kind,
              parentName: parent.name,
              pageSize: 0,
            },
            options(current.signal),
          )
          if (!current.signal.aborted)
            counts.value[parent.uid] = {
              total: result.totalCount,
              running: result.runningCount,
              failed: result.failedCount,
            }
        } catch {
          if (!current.signal.aborted) counts.value[parent.uid] = undefined
        }
      }
    }),
  )
}
watch([rows, () => props.kind, () => session.namespace], () => void loadCounts())
watch(
  [() => props.kind, () => session.namespace],
  () => {
    expanded.value = {}
    counts.value = {}
    search.value = ''
    status.value = ''
  },
  { flush: 'sync' },
)
onScopeDispose(() => countController.abort())
watch(
  () => props.revision,
  () => load(),
)
</script>
<template>
  <slot name="before" :has-rows="rows.length > 0 && !error && !loading" />
  <section class="panel resource-list">
    <div class="actions between list-heading">
      <div class="list-title">
        <h3>{{ title }}</h3>
        <span class="list-count" :aria-label="`${rows.length} loaded`">{{ rows.length }}</span>
      </div>
      <Button
        v-if="!context || !queryKinds.includes(kind)"
        class="list-refresh"
        aria-label="Refresh"
        :title="`Refresh ${title.toLowerCase()}`"
        text
        severity="secondary"
        size="small"
        :loading="loading"
        @click="load()"
      >
        <template #icon>
          <svg
            aria-hidden="true"
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
          >
            <path d="M20 11a8 8 0 1 0-2.34 5.66L21 13m0 6v-6h-6" />
          </svg>
        </template>
      </Button>
    </div>
    <div v-if="rows.length || search || status" class="list-filters">
      <label class="list-search">
        <UiIcon name="search" />
        <InputText
          v-model="search"
          :aria-label="`Search ${title.toLowerCase()}`"
          placeholder="Search by title or name…"
        />
      </label>
      <Select
        v-model="status"
        :options="statuses"
        option-label="label"
        option-value="value"
        :aria-label="`${title} status`"
      />
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <DataTable
      v-if="rows.length || loading"
      v-model:expanded-rows="expanded"
      :value="visibleRows"
      :loading="loading && !rows.length"
      :pt="{ tableContainer: { tabindex: 0, role: 'region', 'aria-label': title + ' table' } }"
      data-key="uid"
      size="small"
      ><Column v-if="snapshotKind" expander style="width: 3rem" /><Column field="name" header="Name"
        ><template #body="{ data }"
          ><button class="resource-name" :disabled="disabled" @click="emit('select', data)">
            {{ display(data) }}</button
          ><small v-if="kind === 'Model' && selectedModels.has(data.uid)" class="selected-model"
            >Selected</small
          >
          <small v-if="display(data) !== data.name" class="technical-name muted">{{
            data.name
          }}</small>
          <small v-if="modelTitles.has(data.uid)" class="technical-name muted"
            >Model · {{ modelTitles.get(data.uid) }}</small
          >
        </template></Column
      ><Column header="Status"
        ><template #body="{ data }"
          ><StatusGlyph
            :value="phase(data)"
            :severity="
              licenseAdmission(data)
                ? 'warn'
                : ready(data)
                  ? 'success'
                  : ['Failed', 'Corrupt'].includes(phase(data))
                    ? 'danger'
                    : 'secondary'
            " /></template></Column
      ><Column v-if="snapshotKind" header="Snapshots"
        ><template #body="{ data }"
          ><span v-if="counts[data.uid]" class="snapshot-counts"
            ><span>{{ counts[data.uid]!.total }} total</span
            ><small
              >{{ counts[data.uid]!.running }} running ·
              {{ counts[data.uid]!.failed }} failed</small
            ></span
          ><span v-else class="muted">Snapshot counts unavailable</span></template
        ></Column
      ><Column field="creationTimestamp" header="Created"
        ><template #body="{ data }"
          ><span class="muted">{{
            data.creationTimestamp ? new Date(data.creationTimestamp).toLocaleString() : '—'
          }}</span></template
        ></Column
      ><Column header="Actions"
        ><template #body="{ data }"
          ><ResourceTitleEdit
            :kind="kind"
            :resource="data"
            :disabled="disabled"
            @updated="updated" /><DeleteResource
            :kind="kind"
            :resource="data"
            :disabled="disabled"
            @requested="load()" /></template></Column
      ><template #empty
        ><div class="filtered-empty">
          <strong>No matching {{ title.toLowerCase() }}</strong>
          <p>Search and status filters apply to the loaded resources.</p>
          <Button label="Clear filters" text @click="clearFilters" /></div
      ></template>
      <template v-if="snapshotKind" #expansion="{ data }"
        ><SnapshotHistory
          :key="data.uid"
          :parent="data"
          :snapshot-kind="snapshotKind"
          :disabled="disabled"
          @select="(resource, kind) => emit('select', resource, kind)"
          @changed="loadCounts" /></template
    ></DataTable>
    <div v-else-if="!error" class="empty">
      <h3>No {{ title.toLowerCase() }} yet</h3>
      <p>Create one to begin, or refresh after resources are added.</p>
    </div>
    <div v-if="rows.length || next" class="list-footer">
      <span
        >{{ visibleRows.length }} of {{ rows.length }} loaded<template v-if="next">
          · More available</template
        ></span
      >
      <Button
        v-if="next"
        label="Load more"
        text
        size="small"
        :disabled="loading"
        @click="load(true)"
      />
    </div>
  </section>
</template>
<style scoped>
.selected-model {
  margin-left: 0.5rem;
  font-weight: 600;
  color: var(--color-primary);
}
.resource-list {
  padding: 0;
  overflow: hidden;
}
.list-heading,
.list-filters,
.list-footer {
  padding: 1rem 1.2rem;
}
.list-heading {
  border-bottom: 1px solid var(--color-border);
}
.list-title,
.list-filters,
.list-footer {
  display: flex;
  align-items: center;
  gap: 0.7rem;
}
.list-title h3 {
  margin: 0;
  font-size: 0.95rem;
}
.list-count {
  background: var(--color-subtle);
  color: var(--color-muted);
  padding: 0.15rem 0.45rem;
  border-radius: 5px;
  font-size: 0.75rem;
  font-variant-numeric: tabular-nums;
}
.list-filters {
  flex-wrap: wrap;
}
.list-search {
  display: flex;
  align-items: center;
  flex: 1 1 12rem;
  min-width: 0;
  position: relative;
}
.list-search > svg {
  position: absolute;
  left: 0.65rem;
  color: var(--color-muted);
}
.list-search :deep(input) {
  width: 100%;
  padding-left: 2.1rem;
}
.resource-list :deep(.p-datatable-thead > tr > th) {
  background: var(--color-background);
  color: var(--color-muted);
  font-weight: 500;
}
.resource-list :deep(.p-datatable-tbody > tr > td) {
  padding-block: 0.9rem;
}
.technical-name {
  display: block;
  overflow-wrap: anywhere;
  max-width: 24rem;
}
.resource-name {
  overflow-wrap: anywhere;
  max-width: 24rem;
}
.snapshot-counts {
  display: grid;
  gap: 0.2rem;
  white-space: nowrap;
}
.snapshot-counts small,
.list-footer {
  color: var(--color-muted);
  font-size: 0.75rem;
}
.list-footer {
  justify-content: space-between;
  min-height: 3.5rem;
}
.resource-list > .empty {
  margin: 1.2rem;
}
.filtered-empty {
  text-align: center;
  padding: 1.8rem 0.5rem;
  color: var(--color-muted);
}
.filtered-empty p {
  margin: 0.4rem 0;
}
.resource-list :deep(.p-datatable-row-expansion > td) {
  padding: 0;
}
.list-refresh svg {
  flex-shrink: 0;
}
@media (pointer: coarse) {
  .list-refresh {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>
