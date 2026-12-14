<script setup lang="ts">
import { computed, ref, useId, watch } from 'vue'
import { useRoute, useRouter, type RouteLocationRaw } from 'vue-router'
import Button from 'primevue/button'
import Message from 'primevue/message'
import type {
  Resource,
  TrainingDiagnosticsSummaryResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { field, phase, ready, text } from '../../resources'
import {
  axes,
  coordinate,
  formatDuration,
  humanLabel,
  isTrainingAxis,
  metricGroup,
  milestoneText,
  parseTrainingRange,
  phaseIsTerminal,
  type TrainingAxis,
} from '../../training-diagnostics'
import { useTrainingDiagnostics } from '../../use-training-diagnostics'
import ReportView from '../ReportView.vue'
import UiIcon from '../UiIcon.vue'
import TrainingMetricChart from './TrainingMetricChart.vue'
import TrainingMetricValues from './TrainingMetricValues.vue'
import TrainingProgressSummary from './TrainingProgressSummary.vue'

const props = defineProps<{
  resource: Resource
  kind: 'TrainingRun' | 'Model'
  logsLocation?: RouteLocationRaw
}>()
const axisHeading = useId()
const route = useRoute()
const router = useRouter()
const fromInput = ref('')
const toInput = ref('')
const rangeError = ref('')
const scope = computed(() => ({
  resourceKind: props.kind,
  namespace: props.resource.namespace,
  name: props.resource.name,
  uid: props.resource.uid,
  attemptUid: queryValue('attempt'),
}))
const resourcePhase = computed(() => phase(props.resource))
const producingRun = computed(() =>
  props.kind === 'TrainingRun'
    ? props.resource.uid
    : text(field(props.resource.spec, 'trainingRunRef.uid')),
)
const metricControls = [
  { group: 'validation', param: 'metric', label: 'Validation metric' },
  { group: 'training', param: 'onlineMetric', label: 'Training metric' },
  { group: 'other', param: 'otherMetric', label: 'Additional metric' },
] as const
const axisLabels = { epoch: 'Epoch', step: 'Step', elapsed: 'Time' } as const

function queryValue(key: string) {
  const value = route.query[key]
  return typeof value === 'string' ? value : ''
}
function updateQuery(values: Record<string, string | undefined>, replace = false) {
  const target = { path: route.path, query: { ...route.query, uid: props.resource.uid, ...values } }
  return replace ? router.replace(target) : router.push(target)
}
function requestedAxis(current?: TrainingDiagnosticsSummaryResponse): TrainingAxis {
  const value = queryValue('axis')
  if (isTrainingAxis(value)) return value
  return current?.provenance.validationIntervalSteps ||
    field(props.resource.spec, 'model.validationIntervalSteps')
    ? 'step'
    : 'epoch'
}
function availableAxes(current?: TrainingDiagnosticsSummaryResponse) {
  return current?.axes.filter(isTrainingAxis) ?? []
}
function chartAxis(current?: TrainingDiagnosticsSummaryResponse) {
  const available = availableAxes(current)
  const requested = requestedAxis(current)
  return available.length && !available.includes(requested) ? available[0]! : requested
}
function range(current?: TrainingDiagnosticsSummaryResponse) {
  const selected = chartAxis(current)
  if (selected !== requestedAxis(current)) return {}
  try {
    return parseTrainingRange(queryValue('from'), queryValue('to'), selected)
  } catch {
    return {}
  }
}
function groups(current?: TrainingDiagnosticsSummaryResponse) {
  return metricControls.map((control) => {
    const metrics = (current?.descriptors ?? []).filter(
      (metric) => metricGroup(metric) === control.group,
    )
    const selected =
      metrics.find((metric) => metric.key === queryValue(control.param)) ??
      metrics.find((metric) => metric.key === current?.selection?.metricKey) ??
      metrics[0]
    return { ...control, metrics, selected }
  })
}

const {
  summary,
  series,
  events,
  busy,
  error,
  paused,
  now,
  exporting,
  exportError,
  togglePause,
  refresh,
  exportHistory,
} = useTrainingDiagnostics({
  scope,
  resourcePhase,
  trainingRunUid: producingRun,
  metricQuery: (current) => ({
    axis: chartAxis(current),
    ...range(current),
    metricKeys: current
      ? groups(current).flatMap((group) => (group.selected ? [group.selected.key] : []))
      : metricControls.map((control) => queryValue(control.param)),
  }),
})
watch(
  () => summary.value?.attemptUid,
  (attempt) => {
    if (attempt && !queryValue('attempt')) void updateQuery({ attempt }, true)
  },
)
watch(
  [() => route.query.from, () => route.query.to, () => route.query.axis],
  () => {
    fromInput.value = queryValue('from')
    toInput.value = queryValue('to')
    rangeError.value = ''
    try {
      parseTrainingRange(fromInput.value, toInput.value, requestedAxis(summary.value))
    } catch (cause) {
      rangeError.value = (cause as Error).message
    }
  },
  { immediate: true },
)

const attemptPhase = computed(() => {
  const current = summary.value
  const lifecycle = current?.phase || resourcePhase.value
  const attempt = current?.attempts.find((attempt) => attempt.uid === current.attemptUid)
  if (
    attempt &&
    (attempt.uid !== current?.attempts.at(-1)?.uid ||
      ['Failed', 'Cancelled', 'Evicted'].includes(attempt.phase))
  )
    return attempt.phase || lifecycle
  return lifecycle
})
const terminal = computed(() => phaseIsTerminal(attemptPhase.value))
const succeeded = computed(() => ['Succeeded', 'Completed', 'Ready'].includes(attemptPhase.value))
const historyAvailable = computed(() =>
  ['Live', 'Sealed', 'Partial'].includes(summary.value?.availability ?? ''),
)
const reportedAxes = computed(() => availableAxes(summary.value))
const axis = computed(() => chartAxis(summary.value))
const rangeUnit = computed(() => ({ epoch: 'epoch', step: 'step', elapsed: 'seconds' })[axis.value])
const chartGroups = computed(() => groups(summary.value).filter((group) => group.selected))
const descriptorByKey = computed(
  () => new Map(summary.value?.descriptors.map((metric) => [metric.key, metric])),
)
const selection = computed(() => {
  const selected = summary.value?.selection
  if (!selected) return undefined
  return (
    events.value
      .filter(
        (event) =>
          event.kind.toLowerCase().replace(/[_-]/g, '') === 'checkpointselected' &&
          event.checkpointId === selected.checkpointId,
      )
      .at(-1) ?? selected
  )
})
const selectedLabel = computed(() => (succeeded.value ? 'Selected' : 'Best so far'))
const lastEpoch = computed(() => {
  if (summary.value?.completedEpochs !== undefined) return summary.value.completedEpochs
  return events.value
    .filter(
      (event) =>
        event.kind.toLowerCase() === 'evaluation' &&
        event.evaluationId.startsWith('validation-') &&
        event.epoch !== undefined,
    )
    .at(-1)?.epoch
})
const ageMs = computed(() => {
  const updated = Date.parse(summary.value?.updatedAt || '')
  return Number.isFinite(updated) ? Math.max(0, now.value - updated) : undefined
})
const stale = computed(
  () =>
    ageMs.value !== undefined &&
    ageMs.value > Math.max(20000, 3 * Number(summary.value?.samplingIntervalMs ?? 0n)),
)
const attemptNumber = computed(() => {
  const current = summary.value
  const index = current?.attempts.findIndex((attempt) => attempt.uid === current.attemptUid) ?? -1
  return index < 0 ? undefined : index + 1
})
const liveState = computed(() => {
  if (paused.value) return { label: 'Updates paused. Training continues.', following: false }
  if (!historyAvailable.value || terminal.value) return { label: '', following: false }
  const elapsed =
    ageMs.value === undefined ? '' : ` · updated ${formatDuration(BigInt(ageMs.value))} ago`
  if (error.value) return { label: `Reconnecting${elapsed}`, following: false }
  if (stale.value) return { label: `No recent updates${elapsed}`, following: false }
  return { label: `Live${elapsed}`, following: true }
})
const validationSelection = computed(() => {
  const validation = chartGroups.value.find((group) => group.group === 'validation')
  return validation?.selected?.key === selection.value?.metricKey ? selection.value : undefined
})
const chartDomain = computed(() => {
  const bounds = range(summary.value)
  const positions = (series.value?.series ?? []).flatMap((item) =>
    item.points.map((point) => Number(coordinate(point, axis.value))).filter(Number.isSafeInteger),
  )
  if (validationSelection.value) {
    const position = Number(coordinate(validationSelection.value, axis.value))
    if (
      Number.isSafeInteger(position) &&
      (bounds.from === undefined || position >= Number(bounds.from)) &&
      (bounds.to === undefined || position <= Number(bounds.to))
    )
      positions.push(position)
  }
  const min = bounds.from === undefined ? Math.min(...positions) : Number(bounds.from)
  const max = bounds.to === undefined ? Math.max(...positions) : Number(bounds.to)
  return Number.isFinite(min) && Number.isFinite(max) && max > min ? { min, max } : {}
})
const visibleEvents = computed(() =>
  events.value
    .filter((event) => {
      const metric = descriptorByKey.value.get(event.metricKey)
      return (
        (!metric || metricGroup(metric) !== undefined) &&
        !['metric', 'heartbeat', 'progress'].includes(event.kind.toLowerCase())
      )
    })
    .slice(-8)
    .reverse(),
)
function eventLabel(event: (typeof visibleEvents.value)[number]) {
  const label = milestoneText(event, descriptorByKey.value.get(event.metricKey))
  return succeeded.value ? label : label.replace(/^Checkpoint selected/, 'Best checkpoint so far')
}
const emptyState = computed(() => {
  switch (summary.value?.availability) {
    case 'NotRecorded':
      return terminal.value
        ? 'Learning-curve history was not recorded.'
        : 'Training metrics will appear when fitting starts.'
    case 'Disabled':
      return 'Training diagnostics were disabled for this run.'
    case 'Unsupported':
      return 'This Web API cannot read the recorded diagnostics schema version.'
    case 'Unavailable':
      return 'The recorded history is unavailable. Retry the diagnostics read.'
    case 'Pending':
      return 'Training metrics will appear when fitting starts.'
    default:
      return ''
  }
})
const canReport = computed(
  () =>
    terminal.value &&
    ((succeeded.value && Boolean(summary.value?.finalReportDigest)) ||
      (!error.value &&
        !scope.value.attemptUid &&
        !summary.value?.attemptUid &&
        ready(props.resource))),
)
const reportKey = computed(() => {
  if (!canReport.value) return undefined
  const { resourceKind, namespace, uid, attemptUid } = scope.value
  const current = summary.value
  return [
    resourceKind,
    namespace,
    uid,
    current?.attemptUid || attemptUid,
    current?.finalReportDigest,
  ].join('\n')
})
const readyReportKey = ref<string>()
watch(
  [reportKey, busy],
  ([key, readingHistory]) => {
    // Series and events can occupy both artifact slots. Start the report once
    // they settle, then preserve it through later axis and range reads.
    if (!key || !readingHistory) readyReportKey.value = key
  },
  { immediate: true },
)
const recordedSeries = computed(
  () =>
    series.value?.series.filter((entry) =>
      chartGroups.value.some((group) => group.selected?.key === entry.key),
    ) ?? [],
)
const plottableGroups = computed(() =>
  chartGroups.value.filter((group) =>
    recordedSeries.value
      .find((entry) => entry.key === group.selected?.key)
      ?.points.some(
        (point) =>
          Number.isSafeInteger(Number(coordinate(point, axis.value))) &&
          Number.isFinite(point.value),
      ),
  ),
)
const missingGroups = computed(() =>
  chartGroups.value.filter((group) => !plottableGroups.value.includes(group)),
)
const noPoints = computed(() => {
  if (error.value) return ''
  if (queryValue('from') || queryValue('to')) return 'No recorded values in this range.'
  if (!terminal.value) return 'Waiting for the first recorded observations.'
  if (!succeeded.value) return 'Training ended without recorded values for the selected curves.'
  if (summary.value?.availability === 'Partial' || summary.value?.incomplete)
    return 'No values for the selected curves in the saved history.'
  if (summary.value?.completedEpochs === 0 && reportedAxes.value.length <= 1)
    return 'No learning curve recorded.'
  return 'No recorded values for the selected metrics and axis.'
})
const provenance = computed(() => {
  const current = summary.value?.provenance ?? {}
  const snapshotKind = text(field(props.resource.spec, 'graphSnapshotSource.kind'))
  const snapshotName = text(field(props.resource.spec, 'graphSnapshotSource.name'))
  return [
    {
      label: 'Engine / backend',
      value: [current.engine || current.trainingEngine, current.backend || current.trainingBackend]
        .filter(Boolean)
        .join(' / '),
    },
    {
      label: snapshotKind === 'SnapshotPreparation' ? 'Snapshot preparation' : 'Graph snapshot',
      value: ['SnapshotPreparation', 'GraphSnapshot'].includes(snapshotKind) ? snapshotName : '',
    },
    { label: 'Validation interval in steps', value: current.validationIntervalSteps },
    { label: 'Minimum improvement', value: current.earlyStoppingMinDelta },
    { label: 'Seed', value: current.seed || text(props.resource.spec?.seed) },
    { label: 'Task', value: current.task || text(props.resource.spec?.task) },
    {
      label: 'Sampling interval',
      value: summary.value?.samplingIntervalMs
        ? formatDuration(summary.value.samplingIntervalMs)
        : '',
    },
    {
      label: 'Evaluation',
      value: humanLabel(summary.value?.evaluationMode || text(props.resource.spec?.evaluationMode)),
    },
  ].filter((entry) => entry.value)
})

function applyRange() {
  try {
    parseTrainingRange(fromInput.value, toInput.value, axis.value)
    void updateQuery({
      axis: axis.value,
      from: fromInput.value || undefined,
      to: toInput.value || undefined,
    })
  } catch (cause) {
    rangeError.value = (cause as Error).message
  }
}
function changeAxis(axis: TrainingAxis) {
  void updateQuery({
    axis,
    from: undefined,
    to: undefined,
  })
}
function changeAttempt(event: Event) {
  void updateQuery({
    attempt: (event.target as HTMLSelectElement).value,
    from: undefined,
    to: undefined,
  })
}
</script>

<template>
  <div
    class="diagnostics stack training-diagnostics-page"
    :class="{ 'report-first': terminal && !plottableGroups.length }"
  >
    <div v-if="attemptNumber !== undefined || liveState.label" class="diagnostics-control">
      <span v-if="attemptNumber !== undefined">Attempt {{ attemptNumber }}</span>
      <span v-if="liveState.following" class="training-status-dot" aria-hidden="true" />
      <span v-if="liveState.label">{{ liveState.label }}</span>
    </div>
    <TrainingProgressSummary
      :summary="summary"
      :resource-phase="attemptPhase"
      :completed-epochs="lastEpoch"
      :final-selection="succeeded"
    />
    <label v-if="(summary?.attempts.length ?? 0) > 1" class="diagnostics-control">
      Attempt
      <select aria-label="Attempt" :value="summary?.attemptUid" @change="changeAttempt">
        <option
          v-for="(attempt, index) in summary?.attempts"
          :key="attempt.uid"
          :value="attempt.uid"
        >
          Attempt {{ index + 1 }} · {{ attempt.phase ? `${attempt.phase} · ` : ''
          }}{{ attempt.uid }}
        </option>
      </select>
    </label>
    <Message v-if="error" severity="warn" role="alert">
      {{ error }}<template v-if="series"> Showing the last verified observations.</template>
      <Button label="Retry diagnostics" text size="small" :disabled="busy" @click="refresh(true)" />
    </Message>
    <Message
      v-if="summary?.availability === 'Partial' || summary?.incomplete"
      severity="warn"
      role="status"
    >
      Some observations could not be saved. Only committed history is available.
    </Message>
    <p v-if="busy && !summary" role="status">Opening training diagnostics…</p>
    <section
      v-if="historyAvailable || emptyState"
      class="learning-curves stack"
      aria-label="Learning curves"
    >
      <div class="diagnostics-heading">
        <h2>Learning curves</h2>
        <div v-if="historyAvailable" class="diagnostics-controls">
          <div v-if="reportedAxes.length > 1 || plottableGroups.length" class="axis-control">
            <span :id="axisHeading">X axis</span>
            <div class="axis-options" role="radiogroup" :aria-labelledby="axisHeading">
              <label v-for="choice in axes" :key="choice.value" :title="choice.label">
                <input
                  type="radio"
                  :name="axisHeading"
                  :value="choice.value"
                  :aria-label="choice.label"
                  :checked="axis === choice.value"
                  :disabled="reportedAxes.length <= 1 || !reportedAxes.includes(choice.value)"
                  @change="changeAxis(choice.value)"
                />
                <span>{{ axisLabels[choice.value] }}</span>
              </label>
            </div>
          </div>
          <Button
            v-if="!terminal || paused"
            :label="paused ? 'Resume live updates' : 'Pause updates'"
            severity="secondary"
            outlined
            size="small"
            @click="togglePause"
          >
            <template #icon><UiIcon :name="paused ? 'play' : 'pause'" /></template>
          </Button>
          <Button
            label="JSONL"
            aria-label="Download JSONL"
            severity="secondary"
            outlined
            size="small"
            :loading="exporting"
            @click="exportHistory"
          >
            <template #icon><UiIcon name="download" /></template>
          </Button>
        </div>
      </div>
      <Message v-if="exportError" severity="error" role="alert">{{ exportError }}</Message>
      <div
        v-if="historyAvailable && chartGroups.some((group) => group.metrics.length > 1)"
        class="diagnostics-controls chart-filters"
      >
        <template v-for="group in chartGroups" :key="group.group">
          <label v-if="group.metrics.length > 1" class="diagnostics-control">
            {{ group.label }}
            <select
              :aria-label="group.label"
              :value="group.selected?.key"
              @change="updateQuery({ [group.param]: ($event.target as HTMLSelectElement).value })"
            >
              <option v-for="metric in group.metrics" :key="metric.key" :value="metric.key">
                {{ metric.label || metric.key }}
              </option>
            </select>
          </label>
        </template>
      </div>
      <p v-if="emptyState" class="diagnostics-empty" role="status">
        {{ emptyState }}
        <Button
          v-if="summary?.availability === 'Unavailable'"
          label="Retry diagnostics"
          text
          size="small"
          :disabled="busy"
          @click="refresh(true)"
        />
      </p>
      <p v-else-if="busy && chartGroups.length && !series" role="status">
        Loading recorded observations…
      </p>
      <p v-else-if="!plottableGroups.length && noPoints" role="status" class="diagnostics-empty">
        {{ noPoints }}
      </p>
      <p
        v-else-if="!busy && !error && missingGroups.length"
        role="status"
        class="diagnostics-empty"
      >
        No recorded values for
        {{ missingGroups.map((group) => group.selected?.label || group.selected?.key).join(', ') }}
        on this axis and range.
      </p>
      <div v-if="plottableGroups.length" class="diagnostics-grid">
        <template v-for="group in plottableGroups" :key="group.group">
          <TrainingMetricChart
            v-if="group.selected"
            :metric="group.selected"
            :points="
              recordedSeries.find((entry) => entry.key === group.selected?.key)?.points ?? []
            "
            :gaps="series?.gaps ?? []"
            :axis="axis"
            :axis-min="chartDomain.min"
            :axis-max="chartDomain.max"
            :online="group.group === 'training'"
            :validation="group.group === 'validation'"
            :selection="group.group === 'validation' ? validationSelection : undefined"
            :selection-label="selectedLabel"
          />
        </template>
      </div>
      <div
        v-if="
          historyAvailable &&
          chartGroups.length &&
          (plottableGroups.length || queryValue('from') || queryValue('to'))
        "
        class="chart-tools"
      >
        <details v-if="reportedAxes.length" class="range-control">
          <summary>Chart range</summary>
          <form class="diagnostics-controls" @submit.prevent="applyRange">
            <label class="diagnostics-control">
              From {{ rangeUnit }}
              <input v-model.trim="fromInput" inputmode="numeric" size="6" placeholder="Start" />
            </label>
            <label class="diagnostics-control">
              To {{ rangeUnit }}
              <input v-model.trim="toInput" inputmode="numeric" size="6" placeholder="End" />
            </label>
            <Button type="submit" label="Apply range" size="small" />
            <Button
              label="All history"
              text
              size="small"
              @click="updateQuery({ from: undefined, to: undefined })"
            />
          </form>
        </details>
        <TrainingMetricValues
          v-if="plottableGroups.length"
          :series="recordedSeries"
          :metrics="summary?.descriptors ?? []"
          :reduced="Boolean(series?.downsampled || series?.hasMore)"
        />
      </div>
      <p v-if="rangeError" class="diagnostics-subheading" role="alert">{{ rangeError }}</p>
    </section>
    <ReportView
      v-if="reportKey && readyReportKey === reportKey"
      :key="reportKey"
      :resource="resource"
      :kind="kind"
      :expected-digest="summary?.finalReportDigest"
      :expected-epoch="summary?.selection?.epoch"
      :expected-step="summary?.selection?.optimizerStep"
      :descriptors="summary?.descriptors"
      diagnostics
    />
    <div v-if="visibleEvents.length || provenance.length" class="diagnostics-context">
      <section v-if="visibleEvents.length" aria-label="Recent events">
        <div class="context-heading">
          <h3>Recent events</h3>
          <RouterLink v-if="logsLocation && !terminal" :to="logsLocation">
            All logs <UiIcon name="arrow" />
          </RouterLink>
        </div>
        <ul>
          <li v-for="event in visibleEvents" :key="String(event.sequence)">
            <time>{{ formatDuration(event.elapsedMs) }}</time>
            <span class="event-dot" aria-hidden="true" />
            <span>{{ eventLabel(event) }}</span>
          </li>
        </ul>
      </section>
      <section v-if="provenance.length" aria-label="Run context">
        <h3>Run context</h3>
        <dl>
          <div v-for="entry in provenance" :key="entry.label">
            <dt>{{ entry.label }}</dt>
            <dd>{{ entry.value }}</dd>
          </div>
        </dl>
      </section>
    </div>
  </div>
</template>

<style scoped>
.diagnostics {
  gap: 1rem;
  min-width: 0;
  color: var(--color-text);
}
.training-status-dot {
  width: 0.3rem;
  height: 0.3rem;
  border-radius: 50%;
  background: var(--color-primary);
}
.report-first .learning-curves {
  order: 1;
}
.report-first .diagnostics-context {
  order: 2;
}
.learning-curves {
  gap: 0.65rem;
}
.diagnostics-heading,
.context-heading {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem 1rem;
}
.diagnostics-heading h2 {
  margin: 0;
  font-size: 0.95rem;
}
.diagnostics-controls,
.diagnostics-control {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
  min-width: 0;
}
.diagnostics-control,
.diagnostics-subheading,
.diagnostics-empty {
  color: var(--color-muted);
  font-size: 0.8rem;
}
.diagnostics > .diagnostics-control {
  align-self: flex-start;
}
.diagnostics-subheading {
  margin: 0;
}
.diagnostics :deep(select),
.diagnostics input:not([type='radio']) {
  max-width: 100%;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 0.4rem 0.5rem;
  color: var(--color-text);
  background: var(--color-surface);
}
.diagnostics :deep(select:focus-visible),
.diagnostics input:focus-visible,
.diagnostics :deep(summary:focus-visible) {
  outline: 2px solid var(--color-primary);
  outline-offset: 2px;
}
.axis-control,
.axis-options {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.axis-control {
  color: var(--color-muted);
  font-size: 0.7rem;
}
.axis-options {
  gap: 0.1rem;
  padding: 0.18rem;
  border-radius: 6px;
  border: 1px solid var(--color-border);
  background: var(--color-subtle);
}
.axis-options label {
  position: relative;
}
.axis-options input {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  margin: 0;
  opacity: 0;
  cursor: pointer;
}
.axis-options input:disabled {
  cursor: default;
}
.axis-options span {
  display: block;
  min-width: 2.55rem;
  border-radius: 4px;
  padding: 0.28rem 0.48rem;
  text-align: center;
  pointer-events: none;
}
.axis-options input:checked + span {
  color: var(--color-primary);
  background: var(--color-surface);
  box-shadow: 0 1px 2px rgb(0 0 0 / 8%);
  font-weight: 650;
}
.axis-options input:focus-visible + span {
  outline: 2px solid var(--color-primary);
  outline-offset: -1px;
}
.axis-options input:disabled:not(:checked) + span {
  opacity: 0.55;
}
.chart-filters {
  justify-content: end;
}
.diagnostics-grid,
.diagnostics-context {
  display: grid;
  gap: 1rem;
}
.diagnostics-grid {
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 24rem), 1fr));
}
.diagnostics-context {
  grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr);
}
.diagnostics-context section {
  min-width: 0;
  padding: 1rem 1.1rem;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
}
.diagnostics-context section:only-child {
  grid-column: 1 / -1;
}
.diagnostics-context h3 {
  margin: 0;
  font-size: 0.8rem;
}
.context-heading a {
  display: inline-flex;
  align-items: center;
  gap: 0.2rem;
  color: var(--color-primary);
  font-size: 0.72rem;
}
.context-heading a:hover {
  text-decoration: underline;
}
.context-heading a svg {
  width: 0.85rem;
  height: 0.85rem;
}
.diagnostics-context ul {
  padding: 0;
  margin: 0.65rem 0 0;
  list-style: none;
}
.diagnostics-context li {
  display: grid;
  grid-template-columns: 3.15rem auto minmax(0, 1fr);
  align-items: baseline;
  gap: 0.4rem;
  margin-block: 0.45rem;
  font-size: 0.75rem;
  overflow-wrap: anywhere;
}
.diagnostics-context :is(time, dt) {
  color: var(--color-muted);
}
.diagnostics-context time {
  font-variant-numeric: tabular-nums;
}
.event-dot {
  width: 0.3rem;
  height: 0.3rem;
  border-radius: 50%;
  background: var(--color-primary);
}
.diagnostics-context dl {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 8rem), 1fr));
  gap: 0.75rem 1rem;
  margin: 0.65rem 0 0;
  font-size: 0.75rem;
}
.diagnostics-context dd {
  margin: 0.2rem 0 0;
  overflow-wrap: anywhere;
}
.diagnostics-empty {
  margin: 0;
  padding: 1rem;
  border: 1px dashed var(--color-border);
  border-radius: 8px;
}
.chart-tools {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem 1rem;
  color: var(--color-muted);
  font-size: 0.75rem;
}
.chart-tools :deep(details[open]) {
  flex-basis: 100%;
  min-width: 0;
}
.range-control summary {
  cursor: pointer;
}
.range-control form {
  margin-top: 0.5rem;
}
.diagnostics :deep(.preview-table :is(th, td)) {
  border-color: var(--color-border);
}
.diagnostics :deep(.preview-table th) {
  background: var(--color-subtle);
  color: var(--color-text);
}
@media (max-width: 720px) {
  .diagnostics-context {
    grid-template-columns: minmax(0, 1fr);
  }
  .chart-filters {
    justify-content: start;
  }
}
</style>
