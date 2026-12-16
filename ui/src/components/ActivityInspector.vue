<script setup lang="ts">
import { healthSummary } from '../resource-health'
import { computed, nextTick, onScopeDispose, ref, shallowRef, useId, watch } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import StatusGlyph from './StatusGlyph.vue'
import TrainingRunLogs from './TrainingRunLogs.vue'
import { isActiveTraining } from '../training-logs'
import ResourceDetail from './ResourceDetail.vue'
import UiIcon from './UiIcon.vue'
import { catalog, errorText, options, resourceApi, type Kind } from '../api'
import {
  activityKindLabel,
  executionState,
  safeExecutionMessage,
  workflowActivityKind,
} from '../activity'
import { useQueryContext } from '../query-context'
import { queryResourceLocation } from '../query-resource-navigation'
import { field, phase, text } from '../resources'
import type {
  ActivityNode,
  ActivityReference,
  GetActivityExecutionResponse,
  Resource,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const props = defineProps<{ reference: ActivityReference; refresh: number; embedded?: boolean }>()
const emit = defineEmits<{ close: [] }>()
const queryContext = useQueryContext()
const titleId = useId()
const panel = ref<HTMLElement>()
const title = ref<HTMLElement>()
const media = window.matchMedia('(max-width: 1000px)')
const narrow = ref(media.matches)
function resize(event: MediaQueryListEvent) {
  narrow.value = event.matches
}
media.addEventListener('change', resize)
const detail = shallowRef<Resource>()
const resourceDetail = ref<InstanceType<typeof ResourceDetail>>()
const resourceDetailsOpen = ref(false)
const showRunLogs = ref(false)
const liveTraining = computed(
  () => props.reference.kind === 'TrainingRun' && detail.value && isActiveTraining(detail.value),
)
watch(liveTraining, (live) => {
  if (!live) showRunLogs.value = false
})
const execution = shallowRef<GetActivityExecutionResponse>()
const executionBusy = ref(false)
const executionError = ref('')
const compact = computed(() => workflowActivityKind(props.reference.kind))
const currentPhase = computed(() => (detail.value ? phase(detail.value) : ''))
const failure = computed(() => detail.value && healthSummary(detail.value).failure)
const queryName = computed(() => text(field(detail.value?.spec, 'queryRef.name')))
const startTime = computed(() => text(detail.value?.status?.startedAt))
const buildAttempt = computed(() => text(field(detail.value?.spec, 'request.ordinal')))
const executionOutcome = computed(() => executionState(execution.value))
const executionSteps = computed(() => {
  const nodes = (execution.value?.nodes || []).filter(
    (node) => node.stage && !executionOutcome.value.historical.has(node.id),
  )
  const attemptParents = new Set(nodes.map((node) => node.progress?.retryParentId))
  const steps = nodes.filter(
    (node) =>
      node.progress?.nodeType === 'Pod' ||
      (node.progress?.nodeType === 'Retry' && !attemptParents.has(node.id)),
  )
  return (steps.length ? steps : nodes).sort(
    (a, b) =>
      (a.startedAt || 'z').localeCompare(b.startedAt || 'z') || a.stage.localeCompare(b.stage),
  )
})
const historicalSteps = computed(() =>
  (execution.value?.nodes || []).filter((node) => executionOutcome.value.historical.has(node.id)),
)
const stateSeverity = computed(() => {
  if (['Ready', 'Succeeded', 'Completed'].includes(currentPhase.value)) return 'success'
  if (['Failed', 'Error', 'Corrupt'].includes(currentPhase.value)) return 'danger'
  if (['NeedsReview', 'Blocked'].includes(currentPhase.value)) return 'warn'
  if (['Pending', 'Queued', 'WaitingForDependencies'].includes(currentPhase.value))
    return 'secondary'
  return 'info'
})
const busy = ref(false)
const error = ref('')
let controller = new AbortController()
let timer: ReturnType<typeof setTimeout> | undefined
const key = () =>
  JSON.stringify([
    props.reference.namespace,
    props.reference.kind,
    props.reference.name,
    props.reference.uid,
  ])

function dateLabel(timestamp: string) {
  const date = new Date(timestamp)
  return Number.isNaN(date.getTime()) ? timestamp : date.toLocaleString()
}
function stepTone(step: ActivityNode) {
  if (['Ready', 'Succeeded', 'Completed'].includes(step.phase)) return 'done'
  if (['Failed', 'Error'].includes(step.phase)) return 'failed'
  if (step.phase === 'Running') return 'active'
  return 'waiting'
}
function stepDuration(step: ActivityNode) {
  const start = Date.parse(step.startedAt)
  const end = step.finishedAt
    ? Date.parse(step.finishedAt)
    : step.phase === 'Running'
      ? Date.now()
      : NaN
  if (!Number.isFinite(start) || !Number.isFinite(end) || end < start) return ''
  const seconds = Math.floor((end - start) / 1000)
  if (seconds < 60) return `${seconds}s`
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`
  return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`
}
async function openLogs() {
  resourceDetailsOpen.value = true
  await nextTick()
  void resourceDetail.value?.discoverLogs()
}

async function loadExecution(reference: ActivityReference, signal: AbortSignal) {
  if (executionBusy.value) return
  executionBusy.value = true
  try {
    const observed = await catalog.getActivityExecution(
      { ownerRef: reference, pageSize: 200 },
      options(signal),
    )
    if (signal.aborted || detail.value?.uid !== reference.uid) return
    execution.value = observed
    executionError.value = ''
  } catch (cause) {
    if (!signal.aborted && detail.value?.uid === reference.uid)
      executionError.value = errorText(cause)
  } finally {
    if (!signal.aborted) executionBusy.value = false
  }
}

async function load() {
  if (busy.value) return
  busy.value = true
  const { kind, name, namespace, uid } = props.reference
  const signal = controller.signal
  try {
    if (!Object.hasOwn(resourceApi, kind))
      throw new Error('This resource kind cannot be inspected here.')
    const result = await resourceApi[kind as Kind].get({ namespace, name }, options(signal))
    if (signal.aborted) return
    if (result.uid !== uid || result.namespace !== namespace || result.name !== name)
      throw new Error(
        'Selected resource was replaced; its earlier identity remains in this activity.',
      )
    detail.value = result
    error.value = ''
    if (compact.value) void loadExecution(props.reference, signal)
  } catch (cause) {
    if (signal.aborted) return
    showRunLogs.value = false
    detail.value = undefined
    execution.value = undefined
    executionError.value = ''
    resourceDetailsOpen.value = false
    error.value = errorText(cause)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
function schedule() {
  const signal = controller.signal
  timer = setTimeout(async () => {
    await load()
    if (!signal.aborted) schedule()
  }, 5000)
}
watch(
  key,
  async () => {
    controller.abort()
    clearTimeout(timer)
    controller = new AbortController()
    showRunLogs.value = false
    detail.value = undefined
    execution.value = undefined
    executionBusy.value = false
    executionError.value = ''
    resourceDetailsOpen.value = false
    error.value = ''
    busy.value = false
    void load()
    schedule()
    await nextTick()
    panel.value?.scrollTo(0, 0)
    title.value?.focus({ preventScroll: true })
  },
  { immediate: true },
)
watch(
  () => props.refresh,
  () => void load(),
)
onScopeDispose(() => {
  controller.abort()
  clearTimeout(timer)
  media.removeEventListener('change', resize)
})
function keyboard(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.stopPropagation()
    emit('close')
    return
  }
  if (!narrow.value || event.key !== 'Tab') return
  const controls = [
    ...(panel.value?.querySelectorAll<HTMLElement>(
      'a[href], button, input, select, textarea, summary, [tabindex]',
    ) || []),
  ].filter(
    (element) => !element.matches(':disabled, [tabindex="-1"]') && element.getClientRects().length,
  )
  const first = controls[0],
    last = controls.at(-1)
  if (
    event.shiftKey &&
    (document.activeElement === first || document.activeElement === title.value)
  ) {
    event.preventDefault()
    last?.focus()
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault()
    first?.focus()
  }
}
</script>
<template>
  <aside
    ref="panel"
    class="activity-inspector"
    :class="{ 'activity-inspector-embedded': embedded }"
    role="dialog"
    :aria-modal="narrow || undefined"
    :aria-labelledby="titleId"
    @keydown="keyboard"
  >
    <header class="inspector-heading">
      <span>{{ activityKindLabel(reference.kind) }}</span>
      <button
        type="button"
        :aria-label="narrow ? 'Back to activity' : 'Close inspection'"
        @click="emit('close')"
      >
        <UiIcon :name="narrow ? 'back' : 'close'" :size="16" />
        <span v-if="narrow">Back to activity</span>
      </button>
    </header>
    <div class="inspector-body">
      <div class="inspector-title">
        <h2 :id="titleId" ref="title" tabindex="-1">{{ reference.name }}</h2>
        <StatusGlyph
          v-if="detail && compact"
          :value="activityKindLabel(currentPhase)"
          :severity="stateSeverity"
        />
      </div>
      <p v-if="busy && !detail && !error" role="status">Loading resource…</p>
      <Message v-if="error" severity="warn" role="alert">{{ error }}</Message>
      <Button v-if="error" label="Retry inspection" text :disabled="busy" @click="load" />
      <template v-if="detail && compact">
        <dl
          v-if="queryName || startTime || (reference.kind === 'SnapshotBuild' && buildAttempt)"
          class="inspector-facts"
        >
          <template v-if="queryName"
            ><dt>Query</dt>
            <dd>{{ queryName }}</dd></template
          >
          <template v-if="startTime"
            ><dt>Started</dt>
            <dd>
              <time :datetime="startTime">{{ dateLabel(startTime) }}</time>
            </dd></template
          >
          <template v-if="reference.kind === 'SnapshotBuild' && buildAttempt"
            ><dt>Attempt</dt>
            <dd>{{ buildAttempt }}</dd></template
          >
        </dl>
        <section v-if="failure" aria-label="Reported failure" class="inspector-notice">
          <strong>{{ failure.code }}</strong><span v-if="failure.stage">
            · {{ failure.stage }}</span
          >
          <p v-if="failure.message">{{ failure.message }}</p>
          <p v-if="failure.suggestedAction">
            <strong>Next step</strong> {{ failure.suggestedAction }}
          </p>
        </section>
        <section class="inspector-execution" aria-label="Execution">
          <h3>Execution</h3>
          <p v-if="executionError" class="inspector-note" role="status">
            {{ executionError }} Execution evidence may be stale.
          </p>
          <p v-else-if="execution?.unavailableReason" class="inspector-note">
            {{ execution.unavailableReason }}. Execution history and published readiness are
            separate.
          </p>
          <p v-else-if="!execution && executionBusy" class="inspector-note" role="status">
            Loading execution…
          </p>
          <p v-else-if="!executionSteps.length" class="inspector-note">
            No execution steps have been reported.
          </p>
          <ol v-if="executionSteps.length" class="inspector-timeline">
            <li v-for="step in executionSteps" :key="step.id">
              <span class="inspector-step-icon" :class="stepTone(step)" aria-hidden="true">
                <UiIcon v-if="stepTone(step) === 'done'" name="check" :size="12" />
                <UiIcon v-else-if="stepTone(step) === 'failed'" name="warning" :size="11" />
              </span>
              <span class="inspector-step-name">
                <strong>{{ step.stage }}</strong>
                <small
                  >{{ activityKindLabel(step.displayState || step.phase || 'Not started')
                  }}<template v-if="step.progress?.attempt !== undefined">
                    · attempt {{ step.progress.attempt }}</template
                  ></small
                >
              </span>
              <span v-if="stepDuration(step)" class="inspector-duration">{{
                stepDuration(step)
              }}</span>
            </li>
          </ol>
          <p v-if="!executionError && executionOutcome.retrying" class="inspector-notice">
            Transient error; retrying automatically
          </p>
          <p
            v-else-if="!executionError && executionOutcome.failure"
            class="inspector-notice"
            role="status"
          >
            Failed at {{ executionOutcome.failure.stage
            }}<template v-if="executionOutcome.failure.progress?.exitCode !== undefined">
              (exit {{ executionOutcome.failure.progress.exitCode }})</template
            >
            <template v-if="safeExecutionMessage(executionOutcome.failure)">
              · {{ safeExecutionMessage(executionOutcome.failure) }}</template
            >
          </p>
          <details v-if="historicalSteps.length" class="inspector-history">
            <summary>Earlier attempts ({{ historicalSteps.length }})</summary>
            <ul>
              <li v-for="step in historicalSteps" :key="step.id">
                <strong>{{ step.stage }}</strong>
                <span v-if="step.progress?.attempt !== undefined">
                  · attempt {{ step.progress.attempt }}</span
                >
                <span v-if="step.progress?.exitCode !== undefined">
                  · exit {{ step.progress.exitCode }}</span
                >
                <div v-if="safeExecutionMessage(step)">{{ safeExecutionMessage(step) }}</div>
              </li>
            </ul>
          </details>
          <p v-if="execution?.nextPageToken" class="inspector-note">
            More execution steps are available in the workflow.
          </p>
        </section>
        <div class="inspector-actions">
          <RouterLink
            v-if="reference.kind === 'TrainingRun'"
            class="inspector-primary"
            :to="queryResourceLocation('TrainingRun', detail, queryContext)"
            ><UiIcon name="arrow" :size="15" /> Open diagnostics</RouterLink
          >
          <Button
            v-if="liveTraining"
            :label="showRunLogs ? 'Close run logs' : 'View run logs'"
            :aria-expanded="showRunLogs"
            severity="secondary"
            outlined
            @click="showRunLogs = !showRunLogs"
          />
          <Button
            v-else-if="reference.kind !== 'TrainingRun'"
            label="View run logs"
            severity="secondary"
            outlined
            @click="openLogs"
          />
          <a
            v-if="execution?.uiUrl"
            :href="execution.uiUrl"
            target="_blank"
            rel="noopener noreferrer"
            ><UiIcon name="arrow" :size="15" /> Open in Argo</a
          >
        </div>
        <TrainingRunLogs v-if="liveTraining && showRunLogs" :resource="detail" />
        <details
          class="inspector-resource-details"
          :open="resourceDetailsOpen"
          @toggle="resourceDetailsOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary>Full resource details</summary>
          <ResourceDetail
            ref="resourceDetail"
            :resource="detail"
            :kind="reference.kind as Kind"
            in-inspector
            compact-inspector
            @updated="detail = $event"
          />
        </details>
      </template>
      <ResourceDetail
        v-else-if="detail"
        :resource="detail"
        :kind="reference.kind as Kind"
        in-inspector
        @updated="detail = $event"
      />
    </div>
  </aside>
</template>
<style scoped>
.activity-inspector {
  position: sticky;
  top: 16px;
  width: 100%;
  min-width: 0;
  max-height: calc(100dvh - 32px);
  overflow: auto;
  overscroll-behavior: contain;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface, #fff);
  color: var(--color-text, #182230);
  overflow-wrap: anywhere;
}
.activity-inspector-embedded {
  position: fixed;
  inset: 0 0 0 auto;
  z-index: 990;
  width: min(38rem, 58vw);
  max-height: none;
  border-radius: 0;
  box-shadow: -12px 0 34px rgb(24 31 44 / 16%);
}
.inspector-heading {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 46px;
  padding: 9px 16px;
  border-bottom: 1px solid var(--color-border);
  font-size: 13px;
  font-weight: 700;
}
.inspector-heading button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  min-width: 28px;
  min-height: 26px;
  padding: 4px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--color-muted);
  font: inherit;
  cursor: pointer;
}
.inspector-heading button:hover {
  background: var(--color-subtle);
}
.inspector-body {
  display: grid;
  gap: 12px;
  padding: 16px;
  min-width: 0;
}
.inspector-body h2 {
  margin: 0;
  font-size: 16px;
  line-height: 1.35;
}
.inspector-body h3 {
  margin: 0 0 8px;
  font-size: 13px;
}
.inspector-title {
  display: flex;
  align-items: center;
  gap: 6px;
  overflow-wrap: anywhere;
}
.inspector-facts {
  display: grid;
  grid-template-columns: minmax(60px, 30%) minmax(0, 1fr);
  gap: 8px 6px;
  margin: 5px 0;
  font-size: 12px;
}
.inspector-facts dt,
.inspector-note,
.inspector-duration,
.inspector-step-name small {
  color: var(--color-muted);
  font-size: 12px;
}
.inspector-facts dd {
  margin: 0;
}
.inspector-execution,
.inspector-resource-details {
  padding-top: 12px;
  border-top: 1px solid var(--color-border);
  min-width: 0;
}
.inspector-note {
  margin: 0 0 8px;
}
.inspector-timeline {
  display: grid;
  gap: 0;
  max-height: 340px;
  overflow: auto;
  margin: 0;
  padding: 0;
  list-style: none;
}
.inspector-timeline li {
  display: grid;
  grid-template-columns: 17px minmax(0, 1fr) auto;
  align-items: start;
  gap: 8px;
  min-height: 34px;
  padding: 5px 0;
  position: relative;
  font-size: 12px;
}
.inspector-timeline li:not(:last-child)::before {
  content: '';
  position: absolute;
  inset: 19px auto -7px 7px;
  border-left: 1px solid var(--color-border);
}
.inspector-step-icon {
  position: relative;
  display: grid;
  place-items: center;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  color: var(--color-muted);
  background: var(--color-subtle);
}
.inspector-step-icon.done {
  color: var(--color-primary);
}
.inspector-step-icon.active {
  color: var(--color-info);
  background: var(--color-info-soft);
}
.inspector-step-icon.active::after {
  content: '';
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}
.inspector-step-icon.failed {
  color: var(--color-danger);
  background: var(--color-danger-soft);
}
.inspector-step-name {
  display: grid;
  gap: 1px;
}
.inspector-step-name strong {
  font-weight: 600;
}
.inspector-notice,
.inspector-history {
  margin: 8px 0 0;
  color: var(--color-muted);
  font-size: 12px;
}
.inspector-notice {
  padding: 9px;
  border-radius: 4px;
  background: var(--color-subtle);
}
.inspector-history summary,
.inspector-resource-details summary {
  cursor: pointer;
}
.inspector-actions {
  display: grid;
  gap: 8px;
  text-align: center;
  font-size: 13px;
}
.inspector-actions :is(a, button) {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  min-height: 35px;
}
.inspector-actions .inspector-primary {
  border-radius: 6px;
  background: var(--color-primary-fill);
  color: var(--color-primary-contrast);
  font-weight: 700;
  text-decoration: none;
}
.inspector-actions .inspector-primary:hover {
  background: var(--p-primary-600, #536b0b);
}
.inspector-resource-details > summary {
  margin-bottom: 8px;
  color: var(--color-muted);
  font-size: 12px;
}
.inspector-body :deep(.panel) {
  min-width: 0;
  padding: 12px 0;
  border: 0;
  border-radius: 0;
  background: transparent;
  box-shadow: none;
}
.inspector-body :deep(.facts) {
  grid-template-columns: minmax(72px, 30%) minmax(0, 1fr);
}
.inspector-body :deep(.p-select) {
  max-width: 100%;
}
@media (max-width: 1000px) {
  .activity-inspector {
    position: fixed;
    inset: 0;
    z-index: 990;
    width: 100%;
    max-height: none;
    border: 0;
    border-radius: 0;
  }
}
</style>
