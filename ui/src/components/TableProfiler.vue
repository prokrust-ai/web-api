<script setup lang="ts">
import { computed, onScopeDispose, ref, useId } from 'vue'
import type { JsonObject, JsonValue } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import Checkbox from 'primevue/checkbox'
import InputText from 'primevue/inputtext'
import Select from 'primevue/select'
import Message from 'primevue/message'
import FieldTree from './FieldTree.vue'
import FieldHelp from './FieldHelp.vue'
import { parseByteLimit } from '../byte-size'
import { errorText, options, profileRpc, providerCatalog, workspaceDraftScope } from '../api'
import { base64, decodeJson, jsonBytes, unbase64 } from '../connectors'
import { array, object, ready, text } from '../resources'

const props = defineProps<{ table: Resource; eventRangeOnly?: boolean }>()
const choices = [
  { label: 'Metadata', code: 'PROFILE_MODE_METADATA' },
  { label: 'Sample', code: 'PROFILE_MODE_SAMPLE' },
  { label: 'Full scan', code: 'PROFILE_MODE_FULL_SCAN' },
]
type Mode = (typeof choices)[number]['code']
const mode = ref<Mode>(choices[0]!.code)
const sizeId = useId()
const sourceByteHelp = computed(() => {
  const connection = object(object(props.table.spec?.source).connectionRef)
  const bigQuery =
    connection.kind === 'BigQueryConnection' &&
    text(connection.apiVersion).split('/')[0] === 'google.sources.prokrust.ai'
  const billing = bigQuery ? ' BigQuery tracks billable bytes separately.' : ''
  return `Maximum data the connector can read for this scan.${billing} Enter bytes or a size such as 1 GB or 64 MiB.`
})
const sourceBytes = ref('4 MiB')
const stagedBytes = ref('64 MiB')
const maxRows = ref('1000')
const maxPartitions = ref('4')
const previewRows = ref(props.eventRangeOnly ? '0' : '50')
const settingsOpen = ref(false)
const consent = ref(false)
const deadline = ref('300')
const id = ref('')
const expiry = ref('')
const message = ref('')
const busy = ref(false)
const pending = ref<Record<string, unknown>>()
const state = ref('')
const profile = ref<JsonObject>()
const accounting = ref<JsonObject>()
const failure = ref<JsonObject>()
const preview = ref<{ columns: { name: string; type: string }[]; rows: JsonValue[][] }>()
const lifetime = new AbortController()
let timer: ReturnType<typeof setTimeout> | undefined
let revision = 0
const phases = ['Queued', 'Planning', 'Reading', 'Aggregating']
const phaseIndex = computed(() => phases.findIndex((phase) => phase.toUpperCase() === state.value))
const active = computed(() => phaseIndex.value >= 0 || state.value === 'CANCEL_REQUESTED')
const metadata = computed(() => mode.value === 'PROFILE_MODE_METADATA')
const sampling = computed(() => mode.value === 'PROFILE_MODE_SAMPLE')
const full = computed(() => mode.value === 'PROFILE_MODE_FULL_SCAN')
const definitionMismatch = computed(
  () =>
    !!profile.value?.definitionDigest &&
    ready(props.table) &&
    typeof props.table.status?.semanticDigest === 'string' &&
    profile.value.definitionDigest !== props.table.status.semanticDigest,
)
const retained = computed(() => profile.value && object(profile.value.metadata))
const eventTime = computed(() => text(props.table.spec?.eventTime))
const eventDates = computed(() => {
  const result = profile.value
  if (!result) return
  const metrics = array(result.metrics).map(object)
  // Both metrics may only target the event-time column of the profiled definition.
  const marker = metrics.find(
    (metric) =>
      metric.kind === 'METRIC_KIND_FUTURE_COUNT' || metric.kind === 'METRIC_KIND_TIME_BUCKETS',
  )
  const sameDefinition =
    result.definitionDigest &&
    ready(props.table) &&
    result.definitionDigest === props.table.status?.semanticDigest
  const column = text(marker?.column) || (sameDefinition ? eventTime.value : '')
  if (!column) return
  const range = metrics.find(
    (metric) => metric.kind === 'METRIC_KIND_MIN_MAX' && metric.column === column,
  )
  if (!range) return { column, reason: 'This profile did not measure the event-time range.' }
  if (range.basis !== 'METRIC_BASIS_EXACT_SCANNED')
    return { column, reason: text(range.unavailableReason) || 'An observed range is unavailable.' }
  const first = text(object(range.minimum).value)
  const last = text(object(range.maximum).value)
  if (!first || !last)
    return { column, reason: 'No event-time values were measured in the inspected rows.' }
  return {
    column,
    first,
    last,
    scope: result.completeSourceCoverage
      ? 'All rows in the pinned source view'
      : result.mode === 'PROFILE_MODE_SAMPLE'
        ? 'Inspected sample rows'
        : 'Inspected rows (partial coverage)',
  }
})
const utcDay = new Intl.DateTimeFormat('en-US', {
  timeZone: 'UTC',
  month: 'short',
  day: 'numeric',
  year: 'numeric',
})
const bounds = computed(() => {
  const range = eventDates.value
  if (!range?.first || !range.last) return []
  return [
    { label: 'Earliest', instant: range.first },
    { label: 'Latest', instant: range.last },
  ].map(({ label, instant }) => ({
    label,
    instant,
    date: utcDay.format(new Date(instant)),
    clock: instant.slice(instant.indexOf('T') + 1).replace(/Z$/, ''),
  }))
})
const limits = ref<JsonObject>()
const units = [
  ['Source bytes', 'sourceBytes', 'maxSourceBytes'],
  ['Staged bytes', 'stagedBytes', 'maxStagedBytes'],
  ['Source rows', 'sourceRows', 'maxSourceRows'],
  ['Source requests', 'sourceRequests', 'maxSourceRequests'],
  ['Billed bytes', 'billedBytes', 'maxBilledBytes'],
] as const
const usage = computed(() => accounting.value || object(profile.value?.accounting))
function displayState(value: string | undefined) {
  return (value || '').replace(/^PROFILE_STATE_/, '')
}
function choose(value: Mode) {
  mode.value = value
  sourceBytes.value =
    value === 'PROFILE_MODE_METADATA' ? '4 MiB' : value === 'PROFILE_MODE_SAMPLE' ? '64 MiB' : ''
  stagedBytes.value = value === 'PROFILE_MODE_FULL_SCAN' ? '' : '64 MiB'
  consent.value = false
  if (props.eventRangeOnly && value === 'PROFILE_MODE_FULL_SCAN') settingsOpen.value = true
}
function integer(value: string, title: string, maximum: bigint, min = 1n) {
  if (!/^(0|[1-9][0-9]{0,19})$/.test(value) || BigInt(value) < min || BigInt(value) > maximum)
    throw new Error(title + ' is outside its permitted range.')
  return value
}
function storedKey() {
  const scope = workspaceDraftScope()
  return scope ? `prokrust.tableProfile.v1.${scope}.${props.table.uid}` : ''
}
function remember() {
  const key = storedKey()
  if (!key) return
  try {
    sessionStorage.setItem(key, id.value)
  } catch {
    /* profile can still be opened by UID */
  }
}
function status(body: {
  state?: string
  profile?: JsonObject
  accounting?: JsonObject
  failure?: JsonObject
  previewJson?: string
}) {
  state.value = displayState(body.state)
  profile.value = body.profile
  accounting.value = body.accounting
  failure.value = body.failure
  preview.value = body.previewJson ? decodeJson(unbase64(body.previewJson)) : undefined
}
async function refresh(poll = false) {
  if (!id.value || (!poll && busy.value)) return
  clearTimeout(timer)
  const handle = id.value
  const current = ++revision
  if (!poll) busy.value = true
  message.value = ''
  try {
    const body = await profileRpc<Parameters<typeof status>[0]>(
      'GetTableProfile',
      { workspace: props.table.namespace, profileUid: handle },
      lifetime.signal,
    )
    if (current !== revision || lifetime.signal.aborted || handle !== id.value) return
    status(body)
    remember()
    if (active.value) timer = setTimeout(() => void refresh(true), 2000)
  } catch (e) {
    if (current === revision && !lifetime.signal.aborted) message.value = errorText(e)
  } finally {
    if (current === revision && !poll) busy.value = false
  }
}
async function start() {
  if (busy.value) return
  busy.value = true
  message.value = ''
  try {
    if (!pending.value) {
      if (full.value && !consent.value)
        throw new Error('Confirm the full scan and its explicit bounds.')
      const source = object(props.table.spec?.source)
      const ref = object(source.connectionRef)
      const selector = object(source.selector)
      if (!ref.apiVersion || !ref.kind || !ref.name || !selector.schemaVersion)
        throw new Error('Table has no installed connector source.')
      const connection = await providerCatalog.getSourceConnection(
        {
          namespace: props.table.namespace,
          type: { apiVersion: text(ref.apiVersion), kind: text(ref.kind) },
          name: text(ref.name),
        },
        options(lifetime.signal),
      )
      const seconds = Number(integer(deadline.value, 'Deadline', 600n))
      const budget = {
        deadline: new Date(Date.now() + seconds * 1000).toISOString(),
        maxSourceBytes: parseByteLimit(sourceBytes.value, 'Source byte limit'),
        maxStagedBytes: metadata.value
          ? '0'
          : parseByteLimit(stagedBytes.value, 'Staged byte limit'),
      }
      const recipe: JsonObject = {}
      for (const key of ['ingestion', 'columns', 'primaryKey', 'eventTime', 'featureTimePolicy']) {
        const value = props.table.spec?.[key]
        if (value !== undefined) recipe[key] = value
      }
      const metrics = metadata.value
        ? []
        : [
            { kind: 'METRIC_KIND_ROW_COUNT' },
            ...(recipe.eventTime
              ? [
                  { kind: 'METRIC_KIND_MIN_MAX', column: recipe.eventTime },
                  { kind: 'METRIC_KIND_FUTURE_COUNT', column: recipe.eventTime },
                ]
              : []),
          ]
      const request = {
        workspace: props.table.namespace,
        mode: mode.value,
        idempotencyKey: `v1:${Math.floor(Date.now() / 1000)}:${crypto.randomUUID()}`,
        definition: {
          connection: { ...ref, namespace: props.table.namespace, uid: connection.uid },
          selector: {
            schemaVersion: selector.schemaVersion,
            canonicalJson: base64(jsonBytes(selector.config)),
          },
          canonicalRecipeJson: base64(jsonBytes(recipe)),
          ...(recipe.eventTime ? { eventTimeColumn: recipe.eventTime } : {}),
          savedTable: {
            apiVersion: 'data.prokrust.ai/v1beta1',
            kind: 'Table',
            namespace: props.table.namespace,
            name: props.table.name,
            uid: props.table.uid,
          },
        },
        metrics,
        budget,
        ...(sampling.value
          ? {
              sample: {
                maxRows: integer(maxRows.value, 'Sample rows', 10000n),
                maxPartitions: Number(integer(maxPartitions.value, 'Sample partitions', 16n)),
              },
              previewRows: Number(integer(previewRows.value, 'Preview rows', 100n, 0n)),
            }
          : {}),
        ...(full.value ? { allowFullScan: true } : {}),
      }
      pending.value = request
      limits.value = budget
    }
    const accepted = await profileRpc<{ profileUid: string; idempotencyExpiresAt: string }>(
      'StartTableProfile',
      pending.value,
      lifetime.signal,
    )
    if (lifetime.signal.aborted) return
    pending.value = undefined
    id.value = accepted.profileUid
    expiry.value = accepted.idempotencyExpiresAt
    profile.value = undefined
    accounting.value = undefined
    failure.value = undefined
    preview.value = undefined
    state.value = 'QUEUED'
    remember()
    busy.value = false
    await refresh()
  } catch (e) {
    if (!lifetime.signal.aborted) message.value = errorText(e)
  } finally {
    busy.value = false
  }
}
async function cancel() {
  if (!id.value || busy.value) return
  busy.value = true
  clearTimeout(timer)
  revision++
  try {
    const response = await profileRpc<{ state: string }>(
      'CancelTableProfile',
      { workspace: props.table.namespace, profileUid: id.value },
      lifetime.signal,
    )
    state.value = displayState(response.state)
  } catch (e) {
    if (!lifetime.signal.aborted) message.value = errorText(e)
  } finally {
    busy.value = false
  }
  if (active.value && !lifetime.signal.aborted) timer = setTimeout(() => void refresh(true), 2000)
}
function open() {
  state.value = ''
  profile.value = undefined
  accounting.value = undefined
  failure.value = undefined
  preview.value = undefined
  limits.value = undefined
  expiry.value = ''
  void refresh()
}
function observed(dimension: string) {
  const counter = object(object(usage.value.observed)[dimension])
  if (!counter.certainty) return 'Unknown'
  return (counter.certainty === 'USAGE_CERTAINTY_LOWER_BOUND' ? '≥' : '') + (counter.value ?? '0')
}
function amount(group: string, dimension: string) {
  return object(usage.value[group])[dimension] ?? '—'
}
function remaining(dimension: string, limit: string) {
  const cap = limits.value?.[limit]
  const charged = object(usage.value.charged)[dimension]
  return typeof cap === 'string' && typeof charged === 'string'
    ? (BigInt(cap) - BigInt(charged)).toString()
    : '—'
}
if (props.eventRangeOnly) choose('PROFILE_MODE_SAMPLE')
try {
  const key = storedKey()
  if (key && !props.eventRangeOnly) id.value = sessionStorage.getItem(key) || ''
} catch {
  /* stored history is optional */
}
if (id.value) void refresh()
onScopeDispose(() => {
  lifetime.abort()
  clearTimeout(timer)
})
</script>

<template>
  <section class="stack" aria-label="Source profile">
    <div v-if="!eventRangeOnly">
      <h3>Profile source</h3>
      <p class="muted">
        Collect source evidence before creating a snapshot. Profiles pin their own source view.
      </p>
    </div>
    <Message v-if="message" severity="error" role="alert">{{ message }}</Message>
    <div :class="eventRangeOnly ? 'stack' : 'form-grid'">
      <label class="field"
        ><span>Mode</span>
        <Select
          :model-value="mode"
          :options="eventRangeOnly ? choices.slice(1) : choices"
          option-label="label"
          option-value="code"
          aria-label="Profile mode"
          :disabled="busy || !!pending"
          @update:model-value="choose"
        />
      </label>
      <component
        :is="eventRangeOnly ? 'details' : 'div'"
        :class="{ 'profile-field-group': !eventRangeOnly }"
        :open="eventRangeOnly ? settingsOpen : undefined"
        @toggle="settingsOpen = ($event.target as HTMLDetailsElement).open"
      >
        <summary v-if="eventRangeOnly">Scan settings</summary>
        <div :class="eventRangeOnly ? 'form-grid' : 'profile-field-group'">
          <div class="field">
            <span
              ><label :for="sizeId + '-source'">Source byte limit</label>
              <FieldHelp label="Source data read" :text="sourceByteHelp"
            /></span>
            <InputText
              :id="sizeId + '-source'"
              v-model="sourceBytes"
              placeholder="e.g. 1 GB"
              :disabled="busy || !!pending"
            />
          </div>
          <div v-if="!metadata" class="field">
            <span
              ><label :for="sizeId + '-staged'">Staged byte limit</label>
              <FieldHelp
                label="Intermediate data written"
                text="Maximum intermediate data the profiler can write while processing the scan. Enter bytes or a size such as 300 MB or 64 MiB."
            /></span>
            <InputText
              :id="sizeId + '-staged'"
              v-model="stagedBytes"
              placeholder="e.g. 300 MB"
              :disabled="busy || !!pending"
            />
          </div>
          <label class="field"
            ><span>Deadline (seconds)</span>
            <InputText v-model="deadline" inputmode="numeric" :disabled="busy || !!pending" />
          </label>
          <template v-if="sampling">
            <label class="field"
              ><span>Sample rows</span
              ><InputText v-model="maxRows" inputmode="numeric" :disabled="busy || !!pending"
            /></label>
            <label class="field"
              ><span>Sample partitions</span
              ><InputText v-model="maxPartitions" inputmode="numeric" :disabled="busy || !!pending"
            /></label>
            <label v-if="!eventRangeOnly" class="field"
              ><span>Preview rows (0–100)</span
              ><InputText v-model="previewRows" inputmode="numeric" :disabled="busy || !!pending"
            /></label>
          </template>
        </div>
      </component>
    </div>
    <p v-if="metadata && eventTime" class="muted">
      Choose Sample or Full scan to measure the earliest and latest values of
      <code>{{ eventTime }}</code>.
    </p>
    <p v-if="sampling" class="muted">
      Sample reads a deterministic prefix. It may read complete objects within the byte budget and
      can describe only inspected rows.
    </p>
    <label v-if="full" class="actions"
      ><Checkbox v-model="consent" binary :disabled="busy || !!pending" />
      I authorize reading all partitions within the specified limits.
    </label>
    <div class="actions">
      <Button
        :label="pending ? 'Retry same request' : eventRangeOnly ? 'Start scan' : 'Start profile'"
        :loading="busy"
        :disabled="active || (eventRangeOnly && full && !consent)"
        @click="start"
      />
      <Button
        v-if="pending"
        label="Clear pending request"
        text
        :disabled="busy"
        @click="pending = undefined"
      />
      <Button
        v-if="active"
        label="Cancel profile"
        severity="danger"
        outlined
        :disabled="busy || state === 'CANCEL_REQUESTED'"
        @click="cancel"
      />
    </div>
    <div v-if="!eventRangeOnly" class="actions">
      <label class="field"
        ><span>Profile UID</span><InputText v-model.trim="id" :disabled="busy || active"
      /></label>
      <Button label="Open profile" outlined :disabled="busy || !id" @click="open" />
    </div>
    <div v-if="phaseIndex >= 0" class="scan-progress">
      <strong role="status"
        >{{ phases[phaseIndex] }} · Stage {{ phaseIndex + 1 }} of {{ phases.length }}</strong
      >
      <div
        class="scan-track"
        role="progressbar"
        aria-label="Scan stage"
        aria-valuemin="1"
        :aria-valuemax="phases.length"
        :aria-valuenow="phaseIndex + 1"
        :aria-valuetext="phases[phaseIndex]"
      >
        <span
          v-for="(phase, index) in phases"
          :key="phase"
          :class="{ reached: index <= phaseIndex }"
        ></span>
      </div>
    </div>
    <p v-else-if="state && !(eventRangeOnly && state === 'SUCCEEDED' && eventDates)" role="status">
      {{ state.toLowerCase().replaceAll('_', ' ') }}
    </p>
    <small v-if="expiry && !eventRangeOnly" class="muted"
      >Request key valid until {{ expiry }}</small
    >
    <FieldTree v-if="failure" :value="failure" label="Profile failure" />
    <template v-if="!eventRangeOnly && Object.keys(usage).length">
      <h4>Source usage</h4>
      <p class="muted">
        Held reservations are included in charged usage. Source bytes are delivered payload,
        distinct from estimated size or billed bytes.
      </p>
      <div class="table-scroll" role="region" aria-label="Profile source usage" tabindex="0">
        <table class="preview-table">
          <thead>
            <tr>
              <th>Measure</th>
              <th>Observed</th>
              <th>Charged</th>
              <th>Held</th>
              <th>Remaining</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="[label, dimension, limit] in units" :key="dimension">
              <th>{{ label }}</th>
              <td>{{ observed(dimension) }}</td>
              <td>{{ amount('charged', dimension) }}</td>
              <td>{{ amount('heldReservations', dimension) }}</td>
              <td>{{ remaining(dimension, limit) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <p class="muted">
        As of {{ usage.asOf || 'unknown' }} · {{ usage.unsettledAttempts ?? '0' }} unsettled
        attempts
      </p>
    </template>
    <template v-if="profile">
      <h4 v-if="!eventRangeOnly">Retained result</h4>
      <p v-if="!eventRangeOnly">
        Coverage
        {{ profile.completeSourceCoverage ? 'complete for pinned source view' : 'limited' }} ·
        {{ profile.inspectedRows ?? 'unknown' }} inspected rows · reference time
        {{ profile.referenceTime || 'unknown' }}
      </p>
      <p v-if="definitionMismatch" role="status">
        The Table definition or connection changed after profiling.
      </p>
      <p v-else-if="!eventRangeOnly" class="muted">
        Source freshness is unknown. Collected {{ profile.finishedAt || 'at an unknown time' }}.
      </p>
      <section
        v-if="eventDates"
        class="range-result"
        aria-label="Observed event-time range"
        aria-live="polite"
      >
        <header class="range-heading">
          <strong>Observed event-time range</strong>
          <code>{{ eventDates.column }}</code>
        </header>
        <p v-if="eventDates.reason" class="range-scope">{{ eventDates.reason }}</p>
        <template v-else>
          <p class="range-scope">{{ eventDates.scope }}</p>
          <dl class="range-bounds">
            <div v-for="bound in bounds" :key="bound.label">
              <dt>{{ bound.label }} <span>(UTC)</span></dt>
              <dd>
                <time :datetime="bound.instant" :title="bound.instant">
                  <strong>{{ bound.date }}</strong>
                  <span>{{ bound.clock }}</span>
                </time>
              </dd>
            </div>
          </dl>
        </template>
      </section>
      <p v-if="eventRangeOnly && !eventDates" role="status">
        This profile did not return an observed event-time range.
      </p>
      <FieldTree
        v-if="!eventRangeOnly && retained && Object.keys(retained).length"
        :value="retained"
        label="Retained source metadata and estimates"
      />
      <FieldTree
        v-if="!eventRangeOnly && profile.metrics"
        :value="profile.metrics"
        label="Profile metrics and evidence basis"
      />
      <FieldTree
        v-if="!eventRangeOnly && profile.diagnostics"
        :value="profile.diagnostics"
        label="Conversion diagnostics"
      />
      <details v-if="!eventRangeOnly">
        <summary>Pinned source and definition</summary>
        <FieldTree
          :value="{
            sourceView: profile.sourceView,
            definitionDigest: profile.definitionDigest,
            conversionSemanticsDigest: profile.conversionSemanticsDigest,
          }"
          label="Pinned profile inputs"
        />
      </details>
    </template>
    <template v-if="!eventRangeOnly && preview">
      <h4>Converted preview</h4>
      <p v-if="!preview.rows.length">No converted rows in this sample.</p>
      <div v-else class="table-scroll" role="region" aria-label="Converted preview" tabindex="0">
        <table class="preview-table">
          <thead>
            <tr>
              <th v-for="column in preview.columns" :key="column.name">{{ column.name }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(row, index) in preview.rows" :key="index">
              <td v-for="(cell, position) in row" :key="position">
                <span v-if="cell === null" aria-label="Null value">null</span>
                <template v-else>{{ String(cell) }}</template>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>

<style scoped>
.scan-progress {
  display: grid;
  gap: 0.45rem;
}
.scan-track {
  display: flex;
  gap: 0.25rem;
}
.scan-track span {
  flex: 1;
  height: 0.4rem;
  border-radius: 1rem;
  background: var(--color-border);
}
.scan-track .reached {
  background: var(--color-primary);
}
.profile-field-group {
  display: contents;
}
.range-result {
  border: 1px solid var(--color-border);
  border-radius: 10px;
  padding: 1rem;
  background: var(--color-background);
}
.range-heading {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.range-heading code {
  font-size: 0.8rem;
  color: var(--color-primary);
  background: var(--color-subtle);
  border-radius: 0.3rem;
  padding: 0.12rem 0.4rem;
  overflow-wrap: anywhere;
}
.range-result .range-scope {
  margin: 0.25rem 0 0;
  font-size: 0.85rem;
  color: var(--color-muted);
}
.range-bounds {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 12rem), 1fr));
  gap: 1rem;
  margin: 0.8rem 0 0;
  padding-top: 0.8rem;
  border-top: 1px solid var(--color-border);
}
.range-bounds dt,
.range-bounds time span {
  color: var(--color-muted);
  font-size: 0.85rem;
}
.range-bounds dd {
  margin: 0.2rem 0 0;
}
.range-bounds time {
  display: grid;
  gap: 0.15rem;
  font-variant-numeric: tabular-nums;
}
.range-bounds time strong {
  font-size: 1.15rem;
}
</style>
