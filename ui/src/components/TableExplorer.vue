<script setup lang="ts">
import StatusGlyph from './StatusGlyph.vue'
import { computed, onScopeDispose, ref, watch } from 'vue'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import Popover from 'primevue/popover'
import Select from 'primevue/select'
import DeleteResource from './DeleteResource.vue'
import FieldTree from './FieldTree.vue'
import GraphEditor from './GraphEditor.vue'
import ResourceHealth from './ResourceHealth.vue'
import TableDefinitionEditor from './TableDefinitionEditor.vue'
import TableProfiler from './TableProfiler.vue'
import UiIcon from './UiIcon.vue'
import { catalog, options, errorText } from '../api'
import { typeKey } from '../connectors'
import { healthSummary } from '../resource-health'
import { columns, draft, type Endpoint } from '../relationships'
import { useList, field, text } from '../resources'
import { sourceTableName } from '../table-definition'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const props = defineProps<{ resource: Resource }>()
const emit = defineEmits<{
  updated: [resource: Resource]
  dirty: [value: boolean]
  busy: [value: boolean]
  close: []
  addGraph: []
  createSnapshot: []
}>()
const tabs = ['Columns', 'Source profile', 'Relationships', 'Definition'] as const
const tab = ref<(typeof tabs)[number]>('Columns')
const graphName = ref('')
const from = ref<Endpoint>()
const inspectedRelation = ref<number>()
const search = ref('')
const resourceError = ref('')
const refreshing = ref(false)
const moreActions = ref<InstanceType<typeof Popover>>()
const moreOpen = ref(false)

const {
  rows: graphs,
  loading: graphsLoading,
  error: graphsError,
  next: moreGraphs,
  load: loadGraphs,
} = useList('Graph')
const graphDirty = ref(false)
const graphBusy = ref(false)
const definitionDirty = ref(false)
const definitionBusy = ref(false)
const busy = computed(() => graphBusy.value || definitionBusy.value)
const anyDirty = computed(() => graphDirty.value || definitionDirty.value || busy.value)
watch(anyDirty, (value) => emit('dirty', value), { flush: 'sync' })
watch(busy, (value) => emit('busy', value), { flush: 'sync' })

const memberships = computed(() =>
  graphs.value.flatMap((resource) => {
    const { tables, relations } = draft(resource)
    const aliases = Object.keys(tables).filter(
      (alias) => tables[alias]?.tableRef.name === props.resource.name,
    )
    return aliases.length ? [{ resource, tables, relations, aliases }] : []
  }),
)
const graph = computed(() =>
  graphName.value
    ? graphs.value.find((entry) => entry.name === graphName.value)
    : memberships.value[0]?.resource,
)
const graphContext = computed({
  get: () => graph.value?.name || '',
  set: (value: string) => {
    from.value = undefined
    inspectedRelation.value = undefined
    graphName.value = value
  },
})
const relationshipsByColumn = computed(() => {
  const membership = memberships.value.find((entry) => entry.resource.uid === graph.value?.uid)
  const byColumn = new Map<string, { index: number; name: string; other: Endpoint }[]>()
  if (!membership) return byColumn
  const aliases = new Set(membership.aliases)
  function remember(column: string, index: number, name: string, other: Endpoint) {
    byColumn.set(column, [...(byColumn.get(column) || []), { index, name, other }])
  }
  membership.relations.forEach(({ source, destination, name }, index) => {
    if (aliases.has(source.table)) remember(source.column, index, name, destination)
    if (
      aliases.has(destination.table) &&
      (source.table !== destination.table || source.column !== destination.column)
    )
      remember(destination.column, index, name, source)
  })
  return byColumn
})

const schema = computed(() => columns(props.resource))
const visibleColumns = computed(() => {
  const query = search.value.trim().toLowerCase()
  return schema.value.filter((column) => column.name.toLowerCase().includes(query))
})
const health = computed(() => healthSummary(props.resource))
const description = computed(() => text(props.resource.spec?.description))
const connection = computed(() => ({
  apiVersion: text(field(props.resource.spec, 'source.connectionRef.apiVersion')),
  kind: text(field(props.resource.spec, 'source.connectionRef.kind')),
  name: text(field(props.resource.spec, 'source.connectionRef.name')),
}))
const connectionRoute = computed(() => ({
  path: '/data/connections/' + encodeURIComponent(connection.value.name),
  query: { type: typeKey(connection.value) },
}))
const sourceTable = computed(() => {
  const name = sourceTableName(props.resource)
  if (!name) return ''
  const dataset = text(field(props.resource.spec, 'source.selector.config.dataset'))
  return [dataset, name].filter(Boolean).join('.')
})
const primaryKey = computed(() => text(props.resource.spec?.primaryKey))
const eventTime = computed(() => text(props.resource.spec?.eventTime))
const featureTimePolicy = computed(() => text(props.resource.spec?.featureTimePolicy))
const generation = computed(() => props.resource.generation.toString())
const observedGeneration = computed(() => text(props.resource.status?.observedGeneration))

const resourceController = new AbortController()
async function refreshTable() {
  if (refreshing.value) return
  refreshing.value = true
  resourceError.value = ''
  const version = props.resource.resourceVersion
  try {
    const result = await catalog.getTable(
      { namespace: props.resource.namespace, name: props.resource.name },
      options(resourceController.signal),
    )
    if (
      resourceController.signal.aborted ||
      anyDirty.value ||
      props.resource.resourceVersion !== version
    )
      return
    if (result.uid !== props.resource.uid || result.namespace !== props.resource.namespace)
      throw new Error('Resource was replaced. Select its new identity from the list.')
    emit('updated', result)
  } catch (e) {
    if (!resourceController.signal.aborted) resourceError.value = errorText(e)
  } finally {
    refreshing.value = false
  }
}
void refreshTable()
const refreshTimer = setInterval(() => {
  if (!anyDirty.value && !refreshing.value) void refreshTable()
}, 10000)

function link(column: string) {
  inspectedRelation.value = undefined
  from.value = { table: props.resource.name, column }
  tab.value = 'Relationships'
}
function inspect(index: number) {
  from.value = undefined
  inspectedRelation.value = index
  tab.value = 'Relationships'
}
function saved(result: Resource) {
  const i = graphs.value.findIndex((g) => g.uid === result.uid)
  if (i >= 0) graphs.value.splice(i, 1, result)
  graphDirty.value = false
}
function addGraph() {
  moreActions.value?.hide()
  emit('addGraph')
}
onScopeDispose(() => {
  clearInterval(refreshTimer)
  resourceController.abort()
})
</script>

<template>
  <section class="table-workspace" aria-label="Table workspace">
    <nav class="table-crumbs" aria-label="Breadcrumb">
      <RouterLink to="/data">Data</RouterLink>
      <span aria-hidden="true">/</span>
      <button type="button" aria-label="Close table" :disabled="busy" @click="emit('close')">
        Tables
      </button>
      <span aria-hidden="true">/</span>
      <span aria-current="page">{{ resource.name }}</span>
    </nav>

    <header class="table-header">
      <div>
        <div class="table-title">
          <h1>{{ resource.name }}</h1>
          <StatusGlyph :value="health.label" :severity="health.severity" />
        </div>
        <p v-if="description">{{ description }}</p>
      </div>
      <div class="actions table-actions">
        <Button
          label="Edit table"
          size="small"
          severity="secondary"
          outlined
          :disabled="anyDirty && tab !== 'Definition'"
          @click="tab = 'Definition'"
        />
        <Button
          label="Create snapshot"
          size="small"
          :disabled="anyDirty"
          @click="emit('createSnapshot')"
        >
          <template #icon><UiIcon name="plus" /></template>
        </Button>
        <Button
          aria-label="More table actions"
          :aria-expanded="moreOpen"
          size="small"
          severity="secondary"
          outlined
          :disabled="anyDirty"
          @click="moreActions?.toggle($event)"
        >
          <template #icon><UiIcon name="more" /></template>
        </Button>
        <Popover ref="moreActions" @show="moreOpen = true" @hide="moreOpen = false">
          <div class="table-action-menu">
            <Button label="Add graph" text size="small" @click="addGraph">
              <template #icon><UiIcon name="graph" /></template>
            </Button>
            <Button
              label="Refresh Table"
              text
              size="small"
              :loading="refreshing"
              @click="refreshTable"
            >
              <template #icon><UiIcon name="refresh" /></template>
            </Button>
            <DeleteResource kind="Table" :resource="resource" :disabled="anyDirty" />
          </div>
        </Popover>
      </div>
    </header>

    <Message v-if="resourceError" severity="error" role="alert">{{ resourceError }}</Message>
    <div class="table-tabs" role="group" aria-label="Table views">
      <Button
        v-for="view in tabs"
        :key="view"
        :label="view"
        text
        :aria-pressed="tab === view"
        :disabled="anyDirty && tab !== view"
        @click="tab = view"
      />
    </div>
    <ResourceHealth v-if="health.severity !== 'success'" :resource="resource" />

    <div class="table-body" :class="{ 'relationships-open': tab === 'Relationships' }">
      <div class="table-content">
        <div v-if="tab === 'Columns'" class="table-schema">
          <section class="table-card columns-card" aria-labelledby="table-columns-heading">
            <div class="columns-header">
              <h2 id="table-columns-heading">
                Columns <span>{{ schema.length }}</span>
              </h2>
              <div class="column-search">
                <UiIcon name="search" />
                <InputText
                  v-model="search"
                  size="small"
                  aria-label="Find a column"
                  placeholder="Find a column…"
                />
              </div>
            </div>
            <div class="table-scroll" tabindex="0" role="region" aria-label="Table columns">
              <table class="schema-grid">
                <thead>
                  <tr>
                    <th scope="col">Column</th>
                    <th scope="col">Physical type</th>
                    <th scope="col">Semantic type</th>
                    <th scope="col">Role</th>
                    <th scope="col">Related to</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="column in visibleColumns" :key="column.name">
                    <th scope="row">
                      <span class="column-name">
                        <UiIcon
                          :name="
                            column.name === primaryKey
                              ? 'key'
                              : relationshipsByColumn.has(column.name)
                                ? 'link'
                                : column.semanticType === 'Timestamp'
                                  ? 'clock'
                                  : 'data'
                          "
                        />
                        <code>{{ column.name }}</code>
                      </span>
                    </th>
                    <td>
                      <code>{{ column.physicalType }}</code>
                    </td>
                    <td>{{ column.semanticType }}</td>
                    <td>
                      <div class="column-roles">
                        <StatusGlyph v-if="column.name === primaryKey" value="Primary key" />
                        <StatusGlyph
                          v-if="relationshipsByColumn.has(column.name)"
                          value="Relationship"
                        />
                        <StatusGlyph v-if="column.name === eventTime" value="Event time" />
                        <StatusGlyph v-if="column.feature" value="Feature" />
                        <StatusGlyph
                          v-if="column.name === resource.spec?.candidateEndTime"
                          value="End time"
                        />
                        <StatusGlyph v-if="column.semanticType === 'Ignored'" value="Ignored" />
                      </div>
                    </td>
                    <td>
                      <div v-if="relationshipsByColumn.has(column.name)" class="column-relations">
                        <button
                          v-for="relationship in relationshipsByColumn.get(column.name)"
                          :key="
                            relationship.index +
                            ':' +
                            relationship.other.table +
                            '.' +
                            relationship.other.column
                          "
                          type="button"
                          :title="relationship.name"
                          @click="inspect(relationship.index)"
                        >
                          <code
                            >{{ relationship.other.table }}.{{ relationship.other.column }}</code
                          >
                          <UiIcon name="arrow" />
                        </button>
                      </div>
                      <Button
                        v-else-if="
                          column.semanticType === 'Id' && graph && column.name !== primaryKey
                        "
                        :label="'Link ' + column.name"
                        text
                        size="small"
                        @click="link(column.name)"
                      />
                      <span v-else>—</span>
                    </td>
                  </tr>
                  <tr v-if="!visibleColumns.length">
                    <td colspan="5">
                      {{ search.trim() ? 'No columns match your search.' : 'No columns defined.' }}
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
            <footer class="columns-footer" aria-live="polite">
              <span
                >{{
                  visibleColumns.length === schema.length
                    ? schema.length
                    : visibleColumns.length + ' of ' + schema.length
                }}
                {{ schema.length === 1 ? 'column' : 'columns' }}</span
              >
              <span v-if="graph">Graph context {{ graph.name }}</span>
            </footer>
          </section>
          <div v-if="eventTime && featureTimePolicy === 'RowEventTime'" class="time-note">
            <UiIcon name="clock" />
            <div>
              <strong>Time-aware features</strong>
              <p>
                Values use <code>{{ eventTime }}</code> as event time to keep future data out of
                training.
              </p>
            </div>
          </div>
        </div>

        <div v-show="tab === 'Definition'" class="table-card table-tab-panel stack">
          <TableDefinitionEditor
            :resource="resource"
            @saved="emit('updated', $event)"
            @busy="definitionBusy = $event"
            @cancel="tab = 'Columns'"
            @dirty="definitionDirty = $event"
          />
          <details>
            <summary>Advanced definition and status</summary>
            <ResourceHealth :resource="resource" />
            <FieldTree :value="resource.spec" label="Table definition fields" />
            <FieldTree :value="resource.status" label="Table status fields" />
          </details>
        </div>

        <div v-if="tab === 'Source profile'" class="table-card table-tab-panel">
          <TableProfiler :table="resource" />
        </div>

        <div v-show="tab === 'Relationships'" class="table-relationships">
          <GraphEditor
            v-if="graph && (tab === 'Relationships' || graphDirty || graphBusy)"
            :key="graph.uid"
            :graph="graph"
            :from="from"
            :initial-relation="inspectedRelation"
            @saved="saved"
            @dirty="graphDirty = $event"
            @busy="graphBusy = $event"
          />
          <p v-else class="table-card table-tab-panel muted">
            Select a graph to inspect or edit its relationships.
          </p>
        </div>
      </div>

      <aside class="table-sidebar" aria-label="Table details and graph context">
        <section class="table-card detail-card" aria-labelledby="table-details-heading">
          <h2 id="table-details-heading">Table details</h2>
          <dl>
            <div v-if="connection.name">
              <dt>Source connection</dt>
              <dd>
                <RouterLink v-if="connection.apiVersion && connection.kind" :to="connectionRoute">
                  <code>{{ connection.name }}</code><UiIcon name="arrow" />
                </RouterLink>
                <code v-else>{{ connection.name }}</code>
                <span v-if="connection.kind">{{ connection.kind.replace(/Connection$/, '') }}</span>
              </dd>
            </div>
            <div v-if="sourceTable">
              <dt>Source table</dt>
              <dd>
                <code>{{ sourceTable }}</code>
              </dd>
            </div>
            <div>
              <dt>Primary key</dt>
              <dd>
                <code>{{ primaryKey || '—' }}</code>
              </dd>
            </div>
            <div>
              <dt>Feature time</dt>
              <dd>
                <code v-if="eventTime">{{ eventTime }}</code><span v-else>{{
                  featureTimePolicy || '—'
                }}</span>
              </dd>
            </div>
            <div class="table-generation">
              <dt>Definition</dt>
              <dd>
                <span>Generation {{ generation }}</span>
                <StatusGlyph v-if="health.current" value="Observed" />
                <span v-else-if="observedGeneration">Observed {{ observedGeneration }}</span>
              </dd>
            </div>
          </dl>
        </section>

        <section class="table-card detail-card graph-card">
          <h2>Used in graph</h2>
          <template v-for="membership in memberships" :key="membership.resource.uid">
            <RouterLink
              class="graph-membership"
              :to="{
                path: '/data/graphs/' + encodeURIComponent(membership.resource.name),
                query: { uid: membership.resource.uid },
              }"
            >
              <UiIcon name="graph" />
              <span
                >{{ membership.resource.name
                }}<small
                  >{{ Object.keys(membership.tables).length }}
                  {{ Object.keys(membership.tables).length === 1 ? 'table' : 'tables' }} ·
                  {{ membership.relations.length }}
                  {{ membership.relations.length === 1 ? 'relationship' : 'relationships' }}</small
                ></span
              >
              <UiIcon name="arrow" />
            </RouterLink>
          </template>
          <p v-if="!memberships.length && !graphsLoading && !graphsError" class="muted">
            {{ moreGraphs ? 'No matching graphs loaded.' : 'No graphs use this table.' }}
          </p>
          <Message v-if="graphsError" severity="error">{{ graphsError }}</Message>
          <label class="field graph-context">
            <span>Graph context</span>
            <Select
              v-model="graphContext"
              :options="graphs"
              option-label="name"
              option-value="name"
              size="small"
              placeholder="Select a graph"
              aria-label="Graph context"
              :disabled="graphsLoading || anyDirty"
            />
          </label>
          <Button
            v-if="moreGraphs"
            label="More graphs"
            size="small"
            text
            :disabled="anyDirty"
            @click="loadGraphs(true)"
          />
        </section>
      </aside>
    </div>
  </section>
</template>

<style scoped>
.table-workspace {
  --table-border: var(--color-border);
  --table-muted: var(--color-muted);
  --table-primary: var(--color-primary);
  --table-surface: var(--color-surface, #fff);
  --table-subtle: var(--color-subtle);
  --table-link: #08718d;
  min-width: 0;
}
.dark .table-workspace {
  --table-link: var(--color-accent, #60bfe0);
}
.table-crumbs {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 5px;
  color: var(--table-muted);
  font-size: 12px;
  margin-bottom: 15px;
  overflow-wrap: anywhere;
}
.table-crumbs a,
.table-crumbs button {
  color: inherit;
}
.table-crumbs button {
  background: transparent;
  border: 0;
  padding: 0;
  cursor: pointer;
}
.table-crumbs a:hover,
.table-crumbs button:hover {
  color: var(--table-primary);
  text-decoration: underline;
}
.table-header {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  flex-wrap: wrap;
  gap: 12px;
  margin-bottom: 20px;
}
.table-header p {
  margin: 7px 0 0;
  color: var(--table-muted);
}
.table-title {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 9px 16px;
  overflow-wrap: anywhere;
}
.table-title h1 {
  margin: 0;
}
.table-actions {
  gap: 7px;
}
.table-actions :deep(.p-button) {
  min-height: 35px;
}
.table-action-menu {
  display: grid;
  gap: 4px;
}
.table-action-menu :deep(.p-button) {
  justify-content: flex-start;
}
.table-tabs {
  display: flex;
  align-items: stretch;
  flex-wrap: wrap;
  column-gap: clamp(14px, 2.1vw, 33px);
  border-bottom: 1px solid var(--table-border);
  margin-bottom: 22px;
}
.table-tabs :deep(.p-button) {
  position: relative;
  border-radius: 0;
  padding: 10px 0 13px;
  background: transparent;
  color: var(--table-muted);
  font-size: 13px;
}
/* PrimeVue restores a 1px border on hover and press. Keep both tab states the same size. */
.table-tabs :deep(.p-button[aria-pressed]) {
  border: 0;
}
.table-tabs :deep(.p-button[aria-pressed='true']) {
  color: var(--table-primary);
  font-weight: 700;
}
.table-tabs :deep(.p-button[aria-pressed='true']::after) {
  content: '';
  position: absolute;
  left: 0;
  bottom: -1px;
  width: 100%;
  height: 2px;
  background: var(--table-primary);
}
.table-body {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(220px, 274px);
  gap: 18px;
  align-items: start;
}
.table-body.relationships-open {
  grid-template-columns: minmax(0, 1fr);
}
.relationships-open .table-sidebar {
  grid-row: 1;
}
.relationships-open .detail-card:not(.graph-card),
.relationships-open .graph-membership,
.relationships-open .graph-card > h2,
.relationships-open .graph-card > p {
  display: none;
}
.relationships-open .graph-card {
  padding: 12px 15px;
  align-items: end;
  grid-template-columns: minmax(0, 270px) auto;
  justify-content: start;
}
.relationships-open .graph-card :deep(.p-message) {
  grid-column: 1 / -1;
}
.table-content,
.table-sidebar {
  min-width: 0;
}
.table-sidebar,
.table-schema {
  display: grid;
  gap: 17px;
}
.table-card {
  border: 1px solid var(--table-border);
  border-radius: 8px;
  background: var(--table-surface);
  min-width: 0;
}
.table-card h2 {
  margin: 0;
  font-size: 15px;
  letter-spacing: 0;
}
.columns-header,
.columns-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 13px 19px;
}
.columns-header h2 {
  display: flex;
  gap: 6px;
  align-items: center;
}
.columns-header h2 span {
  padding: 3px 5px;
  border: 1px solid var(--table-border);
  border-radius: 4px;
  color: var(--table-muted);
  font-size: 11px;
  font-weight: 500;
  line-height: 1;
}
.column-search {
  position: relative;
  max-width: min(100%, 181px);
}
.column-search :deep(svg) {
  position: absolute;
  top: 50%;
  transform: translateY(-50%);
  left: 11px;
  pointer-events: none;
  color: var(--table-muted);
}
.column-search :deep(input) {
  width: 100%;
  padding-left: 32px;
}
.schema-grid {
  width: 100%;
  min-width: 570px;
  border-collapse: collapse;
  text-align: left;
  font-size: 12px;
}
.schema-grid thead {
  color: var(--table-muted);
  background: color-mix(in srgb, var(--table-subtle) 45%, var(--table-surface));
  font-size: 11px;
}
.schema-grid th,
.schema-grid td {
  border-top: 1px solid var(--table-border);
  padding: 11px 9px;
}
.schema-grid th:first-child,
.schema-grid td:first-child {
  padding-left: 19px;
}
.schema-grid th:last-child,
.schema-grid td:last-child {
  padding-right: 19px;
}
.schema-grid thead th {
  font-weight: 600;
}
.schema-grid tbody th,
.schema-grid tbody td {
  height: 57px;
  overflow-wrap: anywhere;
}
.schema-grid tbody th {
  font-weight: 500;
}
.column-name {
  display: flex;
  gap: 10px;
  align-items: center;
}
.column-name :deep(svg) {
  color: var(--table-muted);
  flex: none;
  width: 14px;
  height: 14px;
}
.schema-grid td {
  color: var(--table-muted);
}
.schema-grid code,
.detail-card code {
  font-size: 11px;
}
.column-roles {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px;
}
.column-relations {
  display: grid;
  gap: 5px;
}
.column-relations button {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  border: 0;
  padding: 2px 0;
  background: transparent;
  color: var(--table-link);
  cursor: pointer;
  text-align: left;
}
.column-relations button:hover code {
  text-decoration: underline;
}
.column-relations :deep(svg) {
  width: 13px;
  height: 13px;
  flex: none;
}
.columns-footer {
  border-top: 1px solid var(--table-border);
  min-height: 50px;
  color: var(--table-muted);
  font-size: 11px;
  flex-wrap: wrap;
}
.time-note {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 12px 17px;
  background: var(--table-subtle);
  color: var(--table-primary);
  border-radius: 6px;
  font-size: 12px;
}
.time-note :deep(svg) {
  margin-top: 1px;
  flex: none;
}
.time-note p {
  margin: 4px 0 0;
  color: var(--table-muted);
}
.detail-card,
.table-tab-panel {
  padding: 18px 19px;
}
.detail-card dl {
  margin: 18px 0 0;
  display: grid;
  gap: 21px;
}
.detail-card dt,
.detail-card small,
.graph-context > span {
  color: var(--table-muted);
  font-size: 11px;
}
.detail-card dd {
  margin: 6px 0 0;
  font-size: 12px;
  overflow-wrap: anywhere;
}
.detail-card dd a {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 4px;
  color: var(--table-primary);
}
.detail-card dd a ~ span {
  display: block;
  color: var(--table-muted);
}
.detail-card :deep(a svg) {
  flex: none;
  width: 14px;
  height: 14px;
}
.detail-card a:hover {
  text-decoration: underline;
}
.table-generation {
  border-top: 1px solid var(--table-border);
  padding-top: 13px;
}
.table-generation dd {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
}
.graph-card {
  display: grid;
  gap: 12px;
}
.graph-card p {
  margin: 0;
  font-size: 12px;
}
.graph-membership {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  gap: 9px;
  align-items: start;
  color: var(--table-primary);
  font-size: 13px;
  overflow-wrap: anywhere;
}
.graph-membership small {
  display: block;
  margin-top: 3px;
}
.graph-context :deep(.p-select) {
  width: 100%;
  min-width: 0;
}
@media (max-width: 1050px) {
  .table-body {
    grid-template-columns: minmax(0, 1fr);
  }
  .table-sidebar {
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 245px), 1fr));
  }
}
@media (max-width: 520px) {
  .table-header {
    margin-bottom: 13px;
  }
  .columns-header,
  .columns-footer {
    padding-inline: 12px;
  }
}
</style>
