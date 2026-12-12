<script setup lang="ts">
import StatusGlyph from './StatusGlyph.vue'
import { ref, shallowRef, computed, watch, onScopeDispose } from 'vue'
import Button from 'primevue/button'
import Select from 'primevue/select'
import MultiSelect from 'primevue/multiselect'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import FieldHelp from './FieldHelp.vue'
import ResourceHealth from './ResourceHealth.vue'
import TableDefinitionEditor from './TableDefinitionEditor.vue'
import GraphReview from './GraphReview.vue'
import RelationshipDiagram from './RelationshipDiagram.vue'
import UiIcon from './UiIcon.vue'
import { catalog, options, errorText, session } from '../api'
import { updateDefinition, DefinitionConflict } from '../definition-update'
import { cloneObject, sameObject } from '../object-draft'
import { tableTitle } from '../graph-canvas'
import { frozenDefinition } from '../table-definition'
import {
  columns,
  displayedColumns,
  endpointIssue,
  applyRelationship,
  tableFor,
  draft,
  eligible,
  suggestions,
  uniqueName,
  validate,
  type Endpoint,
  type GraphDraft,
} from '../relationships'
import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  graph?: Resource
  from?: Endpoint
  initialTables?: readonly (Resource | string)[]
  initialRelation?: number
  fullPage?: boolean
}>()
const emit = defineEmits<{
  saved: [resource: Resource]
  dirty: [value: boolean]
  busy: [value: boolean]
  close: []
}>()
const tables = ref<Resource[]>([]),
  loading = ref(false),
  loaded = ref(false),
  error = ref(''),
  saving = ref(false),
  reloading = ref(false),
  name = ref('')
const steps = ['Tables', 'Relationships', 'Review'] as const
type Step = (typeof steps)[number]
const opensOnCanvas =
  props.fullPage && !!props.graph?.spec?.relations && draft(props.graph).relations.length > 0
const step = ref<Step>(opensOnCanvas ? 'Relationships' : 'Tables')
const canvasOpened = ref(false)
const stepIndex = computed(() => steps.indexOf(step.value))
watch(
  step,
  (value) => {
    if (value === 'Relationships') canvasOpened.value = true
  },
  { immediate: true },
)
const state = ref<GraphDraft>(draft()),
  baseline = shallowRef<Resource>(),
  baselineSpec = ref<GraphDraft>(draft()),
  baselineName = ref(''),
  conflict = shallowRef<Resource>()
const source = ref<Endpoint>(),
  destination = ref<string>(),
  editing = ref<number>(),
  manual = ref(false),
  selected = ref<number>(),
  showCompatible = ref(false)
const repair = shallowRef<{ resource: Resource; alias: string; column: string }>(),
  repairDirty = ref(false),
  repairBusy = ref(false)
const controller = new AbortController()
const dirty = computed(
  () =>
    !sameObject(state.value, baselineSpec.value) ||
    name.value !== baselineName.value ||
    repairDirty.value,
)
const busy = computed(() => saving.value || repairBusy.value || reloading.value)
const issues = computed(() => validate(state.value, tables.value))
const hints = computed(() => suggestions(state.value, tables.value))
const selectedRelation = computed(() =>
  selected.value === undefined ? undefined : state.value.relations[selected.value],
)
const endpoints = computed(() => {
  const relation = selectedRelation.value
  if (!relation) return []
  return (
    [
      { label: 'Source', endpoint: relation.source },
      { label: 'Destination', endpoint: relation.destination },
    ] as const
  ).map(({ label, endpoint }) => {
    const table = tableFor(state.value, tables.value, endpoint.table)
    return {
      label,
      endpoint,
      column: columns(table).find((column) => column.name === endpoint.column),
      primary: table?.spec?.primaryKey === endpoint.column,
    }
  })
})
const compatible = computed(() => {
  const relation = selectedRelation.value
  if (!relation) return false
  return eligible(state.value, tables.value, relation.source).some(
    (target) =>
      target.table === relation.destination.table && target.column === relation.destination.column,
  )
})
const missingDestinations = [
  { label: 'Fail snapshot', value: 'Error' },
  { label: 'Continue with warning', value: 'Warning' },
]
function relationshipLabel(value: { source: Endpoint; destination: Endpoint }) {
  return `${value.source.table}.${value.source.column} → ${value.destination.table}.${value.destination.column}`
}
const managed = computed(() => {
  const g = props.graph
  return !!(
    g?.annotations['argocd.argoproj.io/tracking-id'] ||
    g?.annotations['meta.helm.sh/release-name'] ||
    g?.labels['argocd.argoproj.io/instance'] ||
    g?.labels['app.kubernetes.io/managed-by'] === 'Helm'
  )
})
watch(dirty, (v) => emit('dirty', v), { immediate: true })
watch(busy, (v) => emit('busy', v), { flush: 'sync' })
const picked = computed({
  get: () => [...new Set(Object.values(state.value.tables).map((r) => r.tableRef.name))],
  set: (names: string[]) => {
    for (const [alias, reference] of Object.entries(state.value.tables))
      if (!names.includes(reference.tableRef.name)) {
        delete state.value.tables[alias]
        state.value.relations = state.value.relations.filter(
          (r) => r.source.table !== alias && r.destination.table !== alias,
        )
      }
    for (const name of names)
      if (!Object.values(state.value.tables).some((r) => r.tableRef.name === name)) {
        const table = tables.value.find((t) => t.name === name),
          alias = uniqueName(tableTitle(table) || name, Object.keys(state.value.tables), 63)
        state.value.tables = { ...state.value.tables, [alias]: { tableRef: { name } } }
      }
    selected.value = undefined
    manual.value = false
  },
})
const tableOptions = computed(() =>
  tables.value.map((t) => ({ label: tableTitle(t) || t.name, name: t.name, resourceName: t.name })),
)
const aliases = computed(() =>
  Object.keys(state.value.tables).map((alias) => ({ label: alias, value: alias })),
)
const sourceTable = computed({
  get: () => source.value?.table || '',
  set: (table: string) => {
    source.value = { table, column: '' }
  },
})
const sourceColumn = computed({
  get: () => source.value?.column || '',
  set: (column: string) => {
    if (source.value) source.value = { ...source.value, column }
  },
})
const sourceColumns = computed(() =>
  displayedColumns(state.value, tables.value, sourceTable.value, showCompatible.value).map((c) => ({
    label: `${c.name} · ${c.physicalType} · ${c.semanticType}${c.semanticType !== 'Id' ? ' · Requires Id role' : ''}`,
    value: c.name,
  })),
)
const sourceIssue = computed(() =>
  source.value
    ? endpointIssue(state.value, tables.value, source.value)
    : 'Choose a source table and column.',
)
const targets = computed(() =>
  source.value
    ? eligible(state.value, tables.value, source.value).map((e) => ({
        label: e.column,
        endpoint: e,
        value: JSON.stringify(e),
      }))
    : [],
)
const destinationTable = computed({
  get: () => (destination.value ? (JSON.parse(destination.value) as Endpoint).table : ''),
  set: (table: string) => {
    destination.value = targets.value.find((t) => t.endpoint.table === table)?.value
  },
})
const destinationTables = computed(() =>
  aliases.value.map((a) => ({
    ...a,
    disabled: !targets.value.some((t) => t.endpoint.table === a.value),
  })),
)
const destinationColumns = computed(() =>
  targets.value.filter((t) => t.endpoint.table === destinationTable.value),
)
watch(
  source,
  () => {
    destination.value = targets.value.length === 1 ? targets.value[0]!.value : undefined
  },
  { flush: 'sync' },
)
function reset() {
  baseline.value = props.graph ? frozenDefinition(props.graph) : undefined
  state.value = draft(props.graph)
  baselineSpec.value = cloneObject(state.value)
  name.value = props.graph?.name || ''
  baselineName.value = name.value
  if (!props.graph) {
    const initial = props.initialTables || []
    tables.value = initial.filter((t): t is Resource => typeof t !== 'string')
    picked.value = initial.map((t) => (typeof t === 'string' ? t : t.name))
  }
  error.value = ''
  conflict.value = undefined
  selected.value =
    props.initialRelation ?? (opensOnCanvas && state.value.relations.length ? 0 : undefined)
  manual.value = false
  source.value = undefined
  destination.value = undefined
}
watch(
  () => [props.graph?.uid, props.graph?.resourceVersion],
  () => {
    if (dirty.value) {
      error.value =
        'Graph changed while editing. Draft retained; discard explicitly before reloading.'
      return
    }
    reset()
  },
  { immediate: true },
)
watch(
  () => props.from,
  (from) => {
    if (!from) return
    let alias = Object.keys(state.value.tables).find(
      (a) => state.value.tables[a]?.tableRef.name === from.table,
    )
    if (!alias) {
      alias = uniqueName(from.table, Object.keys(state.value.tables), 63)
      state.value.tables = { ...state.value.tables, [alias]: { tableRef: { name: from.table } } }
    }
    start({ table: alias, column: from.column })
    step.value = 'Relationships'
  },
  { immediate: true },
)
watch(
  () => props.initialRelation,
  (index) => {
    if (index === undefined || !state.value.relations[index]) return
    step.value = 'Relationships'
    selectRelation(index)
  },
  { immediate: true },
)
async function load() {
  loading.value = true
  error.value = ''
  try {
    const all: Resource[] = [],
      seen = new Set<string>()
    let token = ''
    do {
      const result = await catalog.listTables(
        { namespace: session.namespace, pageSize: 500, pageToken: token },
        options(controller.signal),
      )
      if (controller.signal.aborted) return
      all.push(...result.resources)
      token = result.nextPageToken
      if (token && (seen.has(token) || all.length > 10000))
        throw new Error('Table listing limit reached. Narrow the namespace.')
      seen.add(token)
    } while (token)
    tables.value = all
    loaded.value = true
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    if (!controller.signal.aborted) loading.value = false
  }
}
function start(from?: Endpoint, index?: number) {
  if (busy.value || repair.value) return
  if (from && index === undefined) {
    const existing = state.value.relations.findIndex(
      (r) => r.source.table === from.table && r.source.column === from.column,
    )
    if (existing >= 0) index = existing
  }
  step.value = 'Relationships'
  manual.value = true
  editing.value = index
  selected.value = index
  source.value = from ? { ...from } : undefined
  destination.value =
    index === undefined
      ? targets.value.length === 1
        ? targets.value[0]!.value
        : undefined
      : JSON.stringify(state.value.relations[index]!.destination)
}
function selectRelation(index: number) {
  if (busy.value || repair.value) return
  selected.value = index
  manual.value = false
  editing.value = undefined
}
function connect(from: Endpoint, to: Endpoint, index?: number) {
  if (busy.value || repair.value) return false
  const problems = applyRelationship(state.value, tables.value, from, to, index)
  error.value = problems.join(' ')
  if (!problems.length) {
    selected.value = index === undefined ? state.value.relations.length - 1 : index
    manual.value = false
    editing.value = undefined
  }
  return !problems.length
}
function add() {
  if (source.value && destination.value)
    connect(source.value, JSON.parse(destination.value) as Endpoint, editing.value)
}
function remove(index: number) {
  if (busy.value) return
  state.value.relations.splice(index, 1)
  selected.value = undefined
  manual.value = false
}
function openRepair(alias: string, column: string) {
  const resource = tableFor(state.value, tables.value, alias)
  if (!resource || busy.value) return
  repair.value = { resource, alias, column }
  repairDirty.value = false
  step.value = 'Relationships'
}
function closeRepair() {
  if (repairBusy.value) return
  if (
    repairDirty.value &&
    !window.confirm('Discard this Table role change? Your Graph draft will be retained.')
  )
    return
  repair.value = undefined
  repairDirty.value = false
}
function tableSaved(table: Resource) {
  const pending = repair.value
  if (!pending || table.uid !== pending.resource.uid) {
    error.value =
      'Table identity changed. Graph draft retained; reload the table list before continuing.'
    return
  }
  tables.value = tables.value.map((t) => (t.name === table.name ? table : t))
  repair.value = undefined
  repairDirty.value = false
  start({ table: pending.alias, column: pending.column })
}
function go(next: Step) {
  if (busy.value || repair.value) return
  if (next === 'Review' && (issues.value.length || !name.value)) {
    error.value = issues.value.join(' ') || 'Enter a Graph name before review.'
    return
  }
  error.value = ''
  step.value = next
}
async function reload() {
  if (!props.graph || dirty.value || busy.value) return
  reloading.value = true
  try {
    const result = await catalog.getGraph(
      { namespace: props.graph.namespace, name: props.graph.name },
      options(controller.signal),
    )
    if (result.uid !== props.graph.uid)
      throw new Error('Graph was replaced. Select its new identity from the list.')
    if (!controller.signal.aborted) emit('saved', result)
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    reloading.value = false
  }
}
async function save() {
  if (busy.value || repair.value || managed.value) return
  error.value = ''
  conflict.value = undefined
  if (issues.value.length) {
    error.value = issues.value.join(' ')
    return
  }
  if (
    !props.graph &&
    (!/^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/.test(name.value) || name.value.length > 63)
  ) {
    error.value = 'Enter a valid Kubernetes Graph name.'
    return
  }
  const spec = cloneObject(state.value) as unknown as JsonObject
  saving.value = true
  try {
    const result = baseline.value
      ? await updateDefinition('Graph', baseline.value, spec, controller.signal)
      : await catalog.createGraph(
          { namespace: session.namespace, name: name.value, spec },
          options(controller.signal),
        )
    if (!controller.signal.aborted) {
      baselineSpec.value = cloneObject(state.value)
      baselineName.value = name.value
      baseline.value = frozenDefinition(result)
      emit('saved', result)
    }
  } catch (e) {
    if (!controller.signal.aborted) {
      error.value = errorText(e)
      if (e instanceof DefinitionConflict) conflict.value = e.latest
    }
  } finally {
    if (!controller.signal.aborted) saving.value = false
  }
}
void load()
onScopeDispose(() => controller.abort())
</script>
<template>
  <section
    class="graph-workspace"
    :class="{ 'full-page': fullPage }"
    aria-label="Graph relationship editor"
    :aria-busy="busy || loading"
  >
    <nav v-if="fullPage" class="graph-crumbs" aria-label="Breadcrumb">
      <RouterLink to="/data">Data</RouterLink>
      <span aria-hidden="true">/</span>
      <button type="button" aria-label="← Back to graphs" :disabled="busy" @click="emit('close')">
        Graphs
      </button>
      <span aria-hidden="true">/</span>
      <span aria-current="page">{{ graph?.name || 'Create graph' }}</span>
    </nav>
    <header class="workspace-header">
      <div>
        <div class="graph-title">
          <component :is="fullPage ? 'h1' : 'h2'">{{ graph?.name || 'Create graph' }}</component>
          <StatusGlyph
            :value="dirty ? 'Unsaved draft' : graph ? 'Saved graph' : 'New graph draft'"
          />
        </div>
        <p v-if="fullPage" class="muted">Connect your tables into a training graph.</p>
      </div>
      <div class="actions workspace-actions">
        <slot name="actions" />
        <Button
          v-if="graph"
          aria-label="Reload graph"
          title="Reload graph"
          size="small"
          text
          :loading="reloading"
          :disabled="dirty || busy"
          @click="reload"
          ><template #icon><UiIcon name="refresh" /></template
        ></Button>
        <Button
          v-if="dirty"
          label="Discard draft"
          size="small"
          text
          :disabled="!dirty || busy || !!repair"
          @click="reset"
        />
        <Button
          v-if="step !== 'Review'"
          label="Review graph"
          size="small"
          :disabled="loading || busy || !!repair || !!issues.length || !name"
          @click="go('Review')"
          ><template #icon><UiIcon name="arrow" /></template
        ></Button>
      </div>
    </header>
    <div class="workspace-progress">
      <nav class="workspace-steps" aria-label="Graph editing steps">
        <template v-for="(item, index) in steps" :key="item">
          <UiIcon v-if="index > 0" name="chevron" class="step-divider" />
          <button
            type="button"
            :aria-current="step === item ? 'step' : undefined"
            :class="{ completed: index < stepIndex }"
            :disabled="busy || !!repair"
            @click="go(item)"
          >
            <span aria-hidden="true"
              ><UiIcon v-if="index < stepIndex" name="check" /><template v-else>{{
                index + 1
              }}</template></span
            >
            {{ item }}
          </button>
        </template>
      </nav>
      <p class="workspace-counts">
        {{ Object.keys(state.tables).length }}
        {{ Object.keys(state.tables).length === 1 ? 'table' : 'tables' }} ·
        {{ state.relations.length }}
        {{ state.relations.length === 1 ? 'relationship' : 'relationships' }}
      </p>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message><Message
      v-if="managed"
      severity="info"
      >This Graph is managed by GitOps or Helm. Update its owning configuration; direct save is
      disabled.</Message
    >
    <div v-show="step === 'Tables'" class="tables-step">
      <label v-if="!graph" class="field"
        ><span
          >Graph name<FieldHelp
            label="Graph name"
            text="A unique Kubernetes name for this Graph definition. No data work starts until a snapshot is built." /></span
        ><InputText v-model="name" aria-label="Graph name" :disabled="busy" placeholder="commerce"
      /></label>
      <label class="field"
        ><span
          >Tables in this graph<FieldHelp
            label="Tables in this graph"
            text="Choose saved Table definitions. Existing aliases stay unchanged. Removing a Table removes its draft relationships." /></span
        ><MultiSelect
          v-model="picked"
          :options="tableOptions"
          option-label="label"
          option-value="name"
          filter
          display="chip"
          aria-label="Tables in this graph"
          :disabled="loading || busy"
          placeholder="Choose tables"
      /></label>
      <p v-if="loading" role="status">Loading table schemas…</p>
      <div class="chosen-tables">
        <article v-for="(reference, alias) in state.tables" :key="alias">
          <strong>{{ alias }}</strong><span>{{ reference.tableRef.name }}</span
          ><small
            >{{ columns(tableFor(state, tables, String(alias))).length }} columns · stored alias
            retained</small
          >
        </article>
      </div>
      <p class="muted">
        Tables define column roles. Relationships connect a source Id column to a compatible primary
        key; no roles or links change automatically.
      </p>
      <Button
        label="Continue to relationships"
        :disabled="loading || busy || !Object.keys(state.tables).length"
        @click="go('Relationships')"
      />
    </div>
    <div v-show="step === 'Relationships'" class="relationships-step">
      <div class="canvas-and-inspector">
        <div class="canvas-column">
          <RelationshipDiagram
            v-if="canvasOpened && loaded && Object.keys(state.tables).length"
            :name="name"
            :draft="state"
            :tables="tables"
            :disabled="busy || !!repair"
            :selected="selected"
            :interacting="manual || !!repair"
            @select="selectRelation"
            @link="(table, column) => start({ table, column })"
            @connect="(from, to) => connect(from, to)"
            @repair="openRepair"
          />
          <div v-else class="canvas-empty">
            {{ loading ? 'Loading table schemas…' : 'Choose tables to begin.' }}
          </div>
          <div class="relationship-summary">
            <div class="summary-heading">
              <h3>
                Relationships <span>{{ state.relations.length }}</span>
              </h3>
              <Button
                label="Add relationship"
                size="small"
                text
                :disabled="busy || !!repair || !Object.keys(state.tables).length"
                @click="start()"
                ><template #icon><UiIcon name="plus" /></template
              ></Button>
            </div>
            <p v-if="!state.relations.length" class="empty-links muted">
              No links yet. Add a relationship manually or review a suggestion.
            </p>
            <ul v-else class="relationship-list" aria-label="Graph relationships">
              <li
                v-for="(relation, index) in state.relations"
                :key="index"
                :aria-label="relationshipLabel(relation)"
              >
                <button
                  type="button"
                  :aria-pressed="selected === index"
                  :disabled="busy || !!repair"
                  @click="selectRelation(index)"
                >
                  <UiIcon name="link" class="row-link-icon" />
                  <code>{{ relation.source.table }}.{{ relation.source.column }}</code>
                  <UiIcon name="arrow" class="row-direction" />
                  <code>{{ relation.destination.table }}.{{ relation.destination.column }}</code>
                  <small>{{
                    relation.missingDestination === 'Error'
                      ? 'Fail snapshot'
                      : 'Continue with warning'
                  }}</small>
                  <UiIcon name="chevron" class="row-chevron" />
                </button>
              </li>
            </ul>
          </div>
        </div>
        <aside class="relationship-inspector" aria-label="Relationship inspector">
          <template v-if="repair"
            ><h3>Use {{ repair.column }} as Id</h3>
            <p class="muted">
              Graph draft and Table positions stay in place. This explicitly saves the Table
              definition.
            </p>
            <TableDefinitionEditor
              :resource="repair.resource"
              :make-id-column="repair.column"
              :focus-column="repair.column"
              @saved="tableSaved"
              @dirty="repairDirty = $event"
              @busy="repairBusy = $event"
              @cancel="closeRepair"
          /></template>
          <template v-else-if="manual"
            ><div class="inspector-heading">
              <h3>{{ editing === undefined ? 'Add relationship' : 'Edit endpoints' }}</h3>
              <Button label="Cancel link" text size="small" @click="manual = false" />
            </div>
            <div class="manual-form" aria-label="Relationship form">
              <label class="field"
                ><span>Source table</span
                ><Select
                  v-model="sourceTable"
                  :options="aliases"
                  option-label="label"
                  option-value="value"
                  aria-label="Source table"
                  :disabled="busy"
              /></label>
              <label class="field"
                ><span
                  >Source column<FieldHelp
                    label="Source column"
                    text="A source needs semantic Id role and the same physical type as the destination primary key. A primary key can also be a source for a manual or self relationship." /></span
                ><Select
                  v-model="sourceColumn"
                  :options="sourceColumns"
                  option-label="label"
                  option-value="value"
                  aria-label="Source column"
                  :disabled="busy || !sourceTable"
                  filter
              /></label>
              <label class="field"
                ><span>Destination table</span
                ><Select
                  v-model="destinationTable"
                  :options="destinationTables"
                  option-label="label"
                  option-value="value"
                  option-disabled="disabled"
                  aria-label="Destination table"
                  :disabled="busy || !!sourceIssue"
              /></label>
              <label class="field"
                ><span>Destination primary key</span
                ><Select
                  v-model="destination"
                  :options="destinationColumns"
                  option-label="label"
                  option-value="value"
                  aria-label="Destination primary key"
                  :disabled="busy || !destinationTable"
              /></label>
              <label class="compatible-toggle"
                ><input v-model="showCompatible" type="checkbox" :disabled="busy" />Show compatible
                columns<FieldHelp
                  label="Show compatible columns"
                  text="Reveal names such as SKU or email with physical types matching a selected primary key. Semantic Id role is still required; Table changes stay explicit."
              /></label>
              <p v-if="sourceIssue" class="eligibility-note" role="status">{{ sourceIssue }}</p>
              <Button
                v-if="
                  source?.column &&
                  columns(tableFor(state, tables, source.table)).find(
                    (c) => c.name === source?.column,
                  )?.semanticType !== 'Id'
                "
                label="Make selected column Id"
                :disabled="busy"
                @click="openRepair(source!.table, source!.column)"
              />
              <Button
                :label="editing === undefined ? 'Add link' : 'Apply link changes'"
                :disabled="busy || !destination || !!sourceIssue"
                @click="add"
              /></div
          ></template>
          <template v-else-if="selectedRelation"
            ><div class="inspector-heading selected-heading">
              <h3>Relationship</h3>
              <UiIcon name="link" />
            </div>
            <label class="field"
              ><span
                >Relationship name<FieldHelp
                  label="Relationship name"
                  text="A unique directed name. The generated reverse name must not collide with another relationship." /></span
              ><InputText
                v-model="selectedRelation.name"
                aria-label="Relationship name"
                :disabled="busy"
              />
            </label>
            <div class="endpoint-summary">
              <div
                v-for="entry in endpoints"
                :key="entry.label"
                class="endpoint"
                :class="entry.label.toLowerCase()"
              >
                <span>{{ entry.label }}</span>
                <code>{{ entry.endpoint.table }}.{{ entry.endpoint.column }}</code>
                <small v-if="entry.column">
                  {{ entry.column.physicalType }} · {{ entry.column.semanticType
                  }}<template v-if="entry.primary"> · Primary key</template>
                </small>
              </div>
              <p v-if="compatible" class="compatibility">
                <UiIcon name="check" />Compatible column types
              </p>
              <Button
                label="Edit endpoints"
                text
                size="small"
                :disabled="busy"
                @click="start(selectedRelation.source, selected)"
              />
            </div>
            <div class="relationship-policy">
              <label class="field"
                ><span
                  >Missing destination<FieldHelp
                    label="If destination is missing"
                    text="Error rejects unmatched keys when a GraphSnapshot is built. Warning permits them with a warning." /></span
                ><Select
                  v-model="selectedRelation.missingDestination"
                  :options="missingDestinations"
                  option-label="label"
                  option-value="value"
                  aria-label="Unmatched keys"
                  :disabled="busy"
                />
              </label>
              <p class="muted">
                {{
                  selectedRelation.missingDestination === 'Error'
                    ? 'Stop snapshot preparation when a source key has no matching destination.'
                    : 'Allow missing matches and report them as warnings in the snapshot.'
                }}
              </p>
            </div>
            <p class="muted small-note">
              Relationship edits stay in your draft until you save the graph.
            </p>
            <Button
              label="Remove relationship"
              size="small"
              text
              severity="danger"
              :disabled="busy"
              @click="remove(selected!)"
          /></template>
          <template v-else
            ><h3>Relationship inspector</h3>
            <p class="muted">
              Select a line or list item to inspect it. Drag a source arrow to a compatible PK
              target, or use the manual form.
            </p>
            <Button
              label="Add relationship"
              :disabled="busy || !Object.keys(state.tables).length"
              @click="start()"
            />
            <p class="muted small-note">
              Manual links may use primary keys or the same Table. Physical types must match and
              both columns must be Id.
            </p></template
          >
        </aside>
      </div>
      <details v-if="hints.length" class="suggestions">
        <summary>Suggested links · {{ hints.length }}</summary>
        <p class="muted">
          Suggestions use concrete foreign-key names; accepting one changes this draft only.
        </p>
        <div v-for="hint in hints" :key="JSON.stringify(hint.source)" class="suggestion">
          <span
            >{{ hint.source.table }}.{{ hint.source.column }} → {{ hint.destination.table }}.{{
              hint.destination.column
            }}<small>{{
              hint.requiresIdRole
                ? 'Requires Id role. Change the Table explicitly before linking.'
                : hint.reason
            }}</small></span
          ><Button
            v-if="hint.requiresIdRole"
            label="Make Id"
            size="small"
            :disabled="busy || !!repair"
            @click="openRepair(hint.source.table, hint.source.column)"
          /><Button
            v-else
            label="Add suggested link"
            size="small"
            :disabled="busy || !!repair"
            @click="connect(hint.source, hint.destination)"
          />
        </div>
      </details>
    </div>
    <div v-show="step === 'Review'" class="review-step">
      <div class="review-header">
        <div>
          <h3>Review {{ name }}</h3>
          <p class="muted">
            {{ Object.keys(state.tables).length }} tables ·
            {{ state.relations.length }} relationships. Saving updates the definition; it does not
            create a GraphSnapshot.
          </p>
        </div>
        <Button
          :label="graph ? 'Save graph' : 'Create graph'"
          :loading="saving"
          :disabled="busy || managed || !!issues.length || !!repair || (!!graph && !dirty)"
          @click="save"
        />
      </div>
      <GraphReview :before="graph ? baselineSpec : undefined" :after="state" />
      <details v-if="conflict">
        <summary>Latest saved Graph comparison</summary>
        <GraphReview
          :before="draft(baseline)"
          :after="draft(conflict)"
          label="Saved Graph changes"
        />
      </details>
      <Button label="Back to relationships" text :disabled="busy" @click="go('Relationships')" />
    </div>
    <Message v-if="!loading && issues.length" severity="warn"
      ><ul>
        <li v-for="issue in issues" :key="issue">{{ issue }}</li>
      </ul></Message
    >
    <details v-if="graph" class="graph-status">
      <summary>Status details</summary>
      <ResourceHealth :resource="graph" />
    </details>
  </section>
</template>
<style scoped>
.graph-workspace {
  --graph-border: var(--color-border);
  --graph-muted: var(--color-muted);
  --graph-primary: var(--color-primary);
  --graph-surface: var(--color-surface, #fff);
  --graph-subtle: var(--color-subtle);
  --graph-accent: var(--color-accent, #16a4d3);
  --graph-link-text: #08718d;
  --graph-alert-text: #a04426;
  min-width: 0;
  display: grid;
  gap: 16px;
}
.dark .graph-workspace {
  --graph-link-text: var(--graph-accent);
  --graph-alert-text: var(--color-rust, #ef8f67);
}
.graph-crumbs {
  display: flex;
  gap: 5px;
  flex-wrap: wrap;
  align-items: baseline;
  color: var(--graph-muted);
  font-size: 12px;
  overflow-wrap: anywhere;
}
.graph-crumbs button,
.graph-crumbs a {
  color: inherit;
}
.graph-crumbs button,
.workspace-steps button {
  background: transparent;
  padding: 0;
  border: 0;
  cursor: pointer;
}
.graph-crumbs button:hover,
.graph-crumbs a:hover {
  color: var(--graph-primary);
  text-decoration: underline;
}
.workspace-header {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
  flex-wrap: wrap;
}
.workspace-header p {
  margin: 7px 0 0;
}
.workspace-actions {
  gap: 7px;
}
.workspace-actions :deep(.p-button) {
  min-height: 35px;
}
.graph-title {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  overflow-wrap: anywhere;
}
.graph-title h1,
.graph-title h2 {
  margin: 0;
}
.workspace-progress,
.workspace-steps {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
}
.workspace-progress {
  justify-content: space-between;
  gap: 5px 12px;
}
.workspace-steps {
  gap: clamp(5px, 1.5vw, 19px);
}
.full-page .workspace-progress {
  margin-top: 7px;
}
.workspace-steps button {
  display: flex;
  gap: 7px;
  align-items: center;
  color: var(--graph-muted);
  font-size: 12px;
  min-height: 31px;
}
.workspace-steps button span {
  display: inline-grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border-radius: 50%;
  background: var(--graph-surface);
  color: var(--graph-muted);
  font-size: 11px;
}
.workspace-steps button.completed,
.workspace-steps button[aria-current='step'] {
  color: var(--graph-primary);
  font-weight: 700;
}
.workspace-steps button.completed span {
  background: var(--graph-subtle);
  color: var(--graph-primary);
}
.workspace-steps button[aria-current='step'] span {
  background: var(--color-primary-fill);
  color: var(--color-primary-contrast);
}
.step-divider,
.workspace-counts {
  color: var(--graph-muted);
  font-size: 11px;
}
.workspace-counts {
  margin: 0;
}
.tables-step {
  max-width: 850px;
  display: grid;
  gap: 16px;
  background: var(--graph-surface);
  border: 1px solid var(--graph-border);
  border-radius: 8px;
  padding: 18px;
}
.chosen-tables {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 230px), 1fr));
  gap: 10px;
}
.chosen-tables article {
  display: grid;
  gap: 5px;
  border: 1px solid var(--graph-border);
  padding: 13px;
  border-radius: 7px;
  overflow-wrap: anywhere;
  background: var(--graph-subtle);
}
.chosen-tables span,
.chosen-tables small {
  font-size: 11px;
  color: var(--graph-muted);
}
.relationships-step {
  display: grid;
  gap: 15px;
}
.canvas-and-inspector {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(238px, 278px);
  gap: 17px;
  align-items: stretch;
}
.canvas-column {
  min-width: 0;
  display: grid;
  align-content: start;
  gap: 17px;
}
.canvas-empty {
  min-height: 390px;
  display: grid;
  place-items: center;
  background: var(--graph-subtle);
  border: 1px dashed var(--graph-border);
  border-radius: 8px;
  color: var(--graph-muted);
}
.relationship-inspector {
  min-width: 0;
  align-content: start;
  border: 1px solid var(--graph-border);
  border-radius: 8px;
  background: var(--graph-surface);
  padding: 16px 17px;
  display: grid;
  gap: 16px;
  max-height: 800px;
  overflow: auto;
}
.relationship-inspector h3 {
  font-size: 14px;
  margin: 0;
}
.relationship-inspector p {
  margin: 0;
  line-height: 1.55;
  font-size: 12px;
}
.relationship-inspector :deep(.p-inputtext),
.relationship-inspector :deep(.p-select) {
  min-width: 0;
  width: 100%;
  background: color-mix(in srgb, var(--graph-subtle) 45%, var(--graph-surface));
  font-size: 12px;
}
.relationship-inspector :deep(.p-select-label) {
  text-overflow: ellipsis;
  overflow: hidden;
}
.inspector-heading,
.summary-heading {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
}
.selected-heading {
  margin: -16px -17px 0;
  padding: 15px 17px;
  border-bottom: 1px solid var(--graph-border);
}
.selected-heading svg {
  color: var(--graph-muted);
}
.manual-form,
.relationship-policy,
.endpoint-summary {
  display: grid;
  gap: 12px;
}
.compatible-toggle {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
}
.eligibility-note {
  background: color-mix(in srgb, var(--color-rust, #d34516) 11%, var(--graph-surface));
  border-radius: 5px;
  padding: 9px;
  color: var(--graph-alert-text);
}
.endpoint {
  border-left: 2px solid var(--graph-primary);
  padding-left: 10px;
  display: grid;
  gap: 4px;
  overflow-wrap: anywhere;
}
.endpoint.source {
  border-left-color: var(--graph-accent);
}
.endpoint span,
.endpoint small {
  font-size: 11px;
  color: var(--graph-muted);
}
.endpoint span {
  text-transform: uppercase;
}
.endpoint code {
  font-size: 12px;
}
.endpoint-summary :deep(.p-button),
.relationship-inspector > :deep(.p-button-danger) {
  justify-self: start;
}
.compatibility {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  background: var(--graph-subtle);
  border-radius: 5px;
  color: var(--graph-primary);
}
.relationship-policy,
.small-note {
  padding-top: 14px;
  border-top: 1px solid var(--graph-border);
}
.relationship-summary {
  border: 1px solid var(--graph-border);
  border-radius: 8px;
  background: var(--graph-surface);
  min-width: 0;
}
.summary-heading {
  padding: 7px 12px 7px 16px;
}
.summary-heading h3 {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  margin: 0;
}
.summary-heading h3 span {
  padding: 3px 5px;
  border: 1px solid var(--graph-border);
  border-radius: 4px;
  color: var(--graph-muted);
  font-size: 11px;
  font-weight: 500;
  line-height: 1;
}
.empty-links {
  padding: 0 16px 12px;
  margin: 0;
  font-size: 12px;
}
.relationship-list {
  display: grid;
  list-style: none;
  margin: 0;
  padding: 0;
}
.relationship-list li {
  min-width: 0;
  border-top: 1px solid var(--graph-border);
}
.relationship-list button {
  display: grid;
  grid-template-columns: auto minmax(0, max-content) auto minmax(0, 1fr) auto auto;
  align-items: center;
  text-align: left;
  gap: 11px;
  width: 100%;
  min-height: 39px;
  padding: 8px 16px;
  border: 0;
  background: transparent;
  color: var(--color-text, #182131);
  cursor: pointer;
  min-width: 0;
  overflow-wrap: anywhere;
}
.relationship-list button:hover {
  background: var(--graph-subtle);
}
.relationship-list button[aria-pressed='true'] {
  background: color-mix(in srgb, var(--graph-accent) 7%, var(--graph-surface));
}
.relationship-list button[aria-pressed='true'] .row-link-icon {
  color: var(--graph-link-text);
}
.relationship-list li:last-child button {
  border-radius: 0 0 7px 7px;
}
.relationship-list code,
.relationship-list small {
  font-size: 11px;
}
.relationship-list small,
.relationship-list svg {
  color: var(--graph-muted);
}
.suggestions {
  font-size: 12px;
}
.suggestions summary {
  cursor: pointer;
  font-weight: 600;
  color: var(--graph-primary);
}
.suggestion {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  padding: 10px 0;
  border-bottom: 1px solid var(--graph-border);
}
.suggestion span {
  overflow-wrap: anywhere;
}
.suggestion small {
  display: block;
  color: var(--graph-muted);
  font-size: 11px;
}
.review-step {
  display: grid;
  gap: 18px;
  max-width: 1050px;
}
.review-header {
  display: flex;
  gap: 12px;
  justify-content: space-between;
  flex-wrap: wrap;
}
.review-header h3 {
  margin-bottom: 6px;
}
.graph-status {
  font-size: 12px;
}
.graph-status summary {
  cursor: pointer;
}
.field {
  min-width: 0;
}
.field > span {
  color: var(--graph-muted);
  font-size: 12px;
}
button:focus-visible {
  outline: 2px solid var(--graph-primary);
  outline-offset: -2px;
}
button:disabled {
  cursor: default;
}
@media (max-width: 1050px) {
  .canvas-and-inspector {
    grid-template-columns: minmax(0, 1fr);
  }
  .relationship-inspector {
    max-height: none;
  }
}
@media (max-width: 600px) {
  .review-header {
    display: grid;
  }
  .chosen-tables {
    grid-template-columns: 1fr;
  }
  .relationship-list button {
    grid-template-columns: auto minmax(0, 1fr) auto minmax(0, 1fr);
    gap: 5px 8px;
    padding-inline: 11px;
  }
  .relationship-list small {
    grid-column: 2 / -2;
  }
  .row-chevron {
    grid-column: -2 / -1;
    justify-self: end;
  }
}
</style>
