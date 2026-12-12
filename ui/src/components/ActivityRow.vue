<script setup lang="ts">
import { computed, ref, shallowRef, watch, onScopeDispose } from 'vue'
import StatusGlyph from './StatusGlyph.vue'
import Message from 'primevue/message'
import UiIcon from './UiIcon.vue'
import { catalog, options, errorText } from '../api'
import {
  activityGroup,
  activityKindLabel,
  executionState,
  safeExecutionMessage,
  useActivityExpansion,
  workflowActivityKind,
} from '../activity'
import { executionDiagnostic, executionHistory } from '../resource-health'
import type {
  ActivityNode,
  ActivityEdge,
  ActivityReference,
  GetActivityExecutionResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  node: ActivityNode
  nodes: Map<string, ActivityNode>
  outgoing: Map<string, ActivityEdge[]>
  path: string[]
  rowKey: string
  rootKey: string
  viewId: string
  sharedTables: Map<string, string>
  visible: boolean
  refresh: number
  label?: string
  relation?: number
  selected?: ActivityReference
}>()
const emit = defineEmits<{ inspect: [reference: ActivityReference, trigger: HTMLElement] }>()
const expansion = useActivityExpansion()
const expanded = computed({
  get() {
    const bulk = expansion.roots.get(props.rootKey)
    const manual = expansion.rows.get(props.rowKey)
    if (manual && manual.revision === (bulk?.revision || 0)) return manual.open
    if (bulk) return bulk.mode === 'all' || (bulk.mode === 'one' && !props.path.length)
    return !props.path.length && activityGroup(props.node) === 'Active'
  },
  set(open: boolean) {
    expansion.rows.set(props.rowKey, {
      revision: expansion.roots.get(props.rootKey)?.revision || 0,
      open,
    })
  },
})
const executionOpen = ref(false)
const evidenceOpen = ref(false)
const executionBusy = ref(false),
  executionError = ref('')
const execution = shallowRef<GetActivityExecutionResponse>()
const controller = new AbortController()
const children = computed(() => {
  const path = new Set([...props.path, props.node.id])
  return (props.outgoing.get(props.node.id) || [])
    .filter((edge) => !path.has(edge.to) && props.nodes.has(edge.to))
    .map((edge) => ({ edge, node: props.nodes.get(edge.to)! }))
})
const sharedChildren = computed(() =>
  props.node.resourceRef?.kind === 'GraphSnapshot'
    ? children.value.filter((child) => props.sharedTables.has(child.node.id))
    : [],
)
const visibleChildren = computed(() =>
  children.value.filter((child) => !sharedChildren.value.includes(child)),
)
function childKey(edge: ActivityEdge) {
  return `${encodeURIComponent(edge.to)}-${encodeURIComponent(edge.label)}-${edge.kind}`
}
function jumpToDependency(id: string) {
  const canonical = props.sharedTables.get(id)
  if (canonical) document.getElementById(canonical)?.focus()
}
const isSelected = computed(() => {
  const actual = props.node.resourceRef
  const current = props.selected
  return (
    !!actual &&
    !!current &&
    actual.uid === current.uid &&
    actual.kind === current.kind &&
    actual.name === current.name &&
    actual.namespace === current.namespace
  )
})
function inspect(event: MouseEvent) {
  if (props.node.resourceRef && event.currentTarget instanceof HTMLElement)
    inspectChild(props.node.resourceRef, event.currentTarget)
}
function inspectChild(reference: ActivityReference, trigger: HTMLElement) {
  expanded.value = true
  emit('inspect', reference, trigger)
}
function toggleEvidence() {
  evidenceOpen.value = !(expanded.value && evidenceOpen.value)
  if (evidenceOpen.value) expanded.value = true
}
const age = computed(() => {
  void props.refresh
  const timestamp = Date.parse(props.node.createdAt || props.node.startedAt)
  if (!Number.isFinite(timestamp)) return ''
  const seconds = Math.max(0, Math.floor((Date.now() - timestamp) / 1000))
  return seconds < 60
    ? `${seconds}s`
    : seconds < 3600
      ? `${Math.floor(seconds / 60)}m`
      : seconds < 86400
        ? `${Math.floor(seconds / 3600)}h`
        : `${Math.floor(seconds / 86400)}d`
})
const title = computed(() =>
  props.label && !['$graph', 'activeBuildRef', 'lastBuildRef', 'build'].includes(props.label)
    ? props.label.replace(/^candidate-(\d+)\/seed-(.+)$/, 'Candidate $1 · seed $2')
    : props.node.displayName ||
      (props.label === '$graph' ? 'Graph materialization' : '') ||
      props.node.resourceRef?.name ||
      'Planned step',
)
const relationship = computed(() =>
  props.relation === 3
    ? 'Shared dependency · reused existing snapshot'
    : props.relation === 2
      ? 'Dependency'
      : props.relation === 1
        ? 'Owned child'
        : '',
)
const kind = computed(() => props.node.resourceRef?.kind || '')
const icon = computed(() => {
  if (props.node.unavailableReason) return 'warning'
  if (kind.value.startsWith('Graph')) return 'graph'
  if (kind.value.startsWith('Table')) return 'data'
  if (kind.value === 'SnapshotPreparation') return 'cube'
  return kind.value ? 'query' : 'clock'
})
const state = computed(
  () => props.node.unavailableReason || props.node.displayState || props.node.phase || 'Pending',
)
const severity = computed(() =>
  props.node.unavailableReason || ['Failed', 'Corrupt', 'Error'].includes(state.value)
    ? 'danger'
    : ['Ready', 'Succeeded', 'Completed'].includes(state.value)
      ? 'success'
      : ['NeedsReview', 'Blocked', 'Cancelled', 'Deleting'].includes(state.value)
        ? 'warn'
        : ['Pending', 'Queued', 'WaitingForDependencies', 'Waiting for dependencies'].includes(
              state.value,
            )
          ? 'secondary'
          : 'info',
)
const executable = computed(() => workflowActivityKind(kind.value) && !props.node.unavailableReason)
const diagnostic = computed(() => executionDiagnostic(props.node.progress?.failure))
const showReasonCode = computed(
  () =>
    props.node.reasonCode &&
    props.node.reasonCode !== props.node.message &&
    (activityGroup(props.node) === 'Needs attention' ||
      Number(props.node.progress?.tablesFailed) > 0),
)
const history = computed(() => executionHistory(props.node.progress?.failureHistory))
const outcome = computed(() => executionState(executionError.value ? undefined : execution.value))
const retrying = computed(() => activityGroup(props.node) === 'Active' && outcome.value.retrying)
const failedStage = computed(() =>
  !diagnostic.value && activityGroup(props.node) !== 'Finished' ? outcome.value.failure : undefined,
)
const recovered = computed(() =>
  ['Ready', 'Succeeded', 'Completed'].includes(props.node.displayState || props.node.phase) &&
  !diagnostic.value
    ? Math.max(outcome.value.recovered, history.value.length)
    : outcome.value.recovered,
)
async function loadExecution() {
  if (!props.visible || !executable.value || !props.node.resourceRef || executionBusy.value) return
  executionBusy.value = true
  try {
    const result = await catalog.getActivityExecution(
      { ownerRef: props.node.resourceRef, pageSize: 200 },
      options(controller.signal),
    )
    if (!controller.signal.aborted) {
      execution.value = result
      executionError.value = ''
    }
  } catch (cause) {
    if (!controller.signal.aborted) executionError.value = errorText(cause)
  } finally {
    if (!controller.signal.aborted) executionBusy.value = false
  }
}
watch(
  () => [props.refresh, props.visible],
  () => void loadExecution(),
  { immediate: true },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <details
    class="activity-resource"
    :data-activity-id="node.id"
    :class="{ selected: isSelected }"
    :open="expanded"
  >
    <summary
      :id="
        path.length === 1
          ? `${viewId}-${encodeURIComponent(node.id)}-${encodeURIComponent(label || '')}-${relation}`
          : undefined
      "
      class="activity-row"
      :style="{ '--activity-depth': Math.min(path.length, 8) }"
      :class="{ 'activity-branch': path.length }"
      @click.prevent="expanded = !expanded"
    >
      <span class="activity-row-resource">
        <span class="activity-row-icons" aria-hidden="true">
          <UiIcon
            v-if="children.length || !path.length"
            class="activity-disclosure"
            name="down"
            :size="12"
          />
          <UiIcon :name="icon" :size="16" class="activity-kind-icon" />
        </span>
        <span class="activity-context">
          <button
            v-if="node.resourceRef && !node.unavailableReason"
            type="button"
            class="activity-name"
            :title="
              kind === 'SnapshotPreparation' ? 'Review or recover preparation' : 'Inspect resource'
            "
            :aria-pressed="kind !== 'SnapshotPreparation' ? isSelected : undefined"
            @click.stop="inspect"
          >
            {{ title }}
          </button>
          <strong v-else>{{ title }}</strong>
          <span class="activity-meta"
            >{{ kind ? activityKindLabel(kind) : 'Planned step'
            }}<span v-if="node.stage"> · {{ node.stage }}</span>
            <StatusGlyph v-if="relation === 3" value="Reused input" />
          </span>
          <span v-if="diagnostic" class="activity-failure">
            {{ diagnostic.stage ? diagnostic.stage + ' · ' : '' }}{{ diagnostic.code }}
            <span v-if="diagnostic.message"> · {{ diagnostic.message }}</span>
          </span>
          <span v-else-if="node.message || showReasonCode" class="activity-reason"
            ><strong v-if="showReasonCode">{{ node.reasonCode }} </strong>{{ node.message }}</span
          >
          <span v-if="retrying" class="activity-retrying"
            >Transient error; retrying automatically</span
          >
          <span v-if="failedStage" class="activity-failure">
            Execution failed at {{ failedStage.stage
            }}<span v-if="failedStage.progress?.exitCode !== undefined">
              (exit {{ failedStage.progress.exitCode }})</span
            ><span v-if="safeExecutionMessage(failedStage)">
              · {{ safeExecutionMessage(failedStage) }}</span
            >
          </span>
          <span v-if="recovered" class="activity-meta">
            Recovered after {{ recovered }} {{ recovered === 1 ? 'retry' : 'retries' }}
          </span>
        </span>
      </span>
      <StatusGlyph class="activity-state" :value="activityKindLabel(state)" :severity="severity" />
      <time
        v-if="age"
        class="activity-time"
        :datetime="node.createdAt || node.startedAt"
        :title="node.createdAt || node.startedAt"
        :aria-label="`Created ${node.createdAt || node.startedAt}; ${age} ago`"
        >{{ age }}</time
      >
      <button
        type="button"
        class="activity-evidence-button"
        aria-label="Execution and resource evidence"
        title="Execution and resource evidence"
        :aria-expanded="expanded && evidenceOpen"
        @click.stop="toggleEvidence"
      >
        <UiIcon name="more" :size="15" />
      </button>
    </summary>
    <div class="activity-content">
      <div v-show="evidenceOpen" class="activity-evidence">
        <details class="activity-diagnostics">
          <summary>Resource details and diagnostics</summary>
          <p v-if="relationship">{{ relationship }}</p>
          <p v-if="node.resourceRef">{{ node.resourceRef.kind }}/{{ node.resourceRef.name }}</p>
          <p v-if="node.reasonCode && node.reasonCode !== diagnostic?.code">
            {{ node.reasonCode }}
          </p>
          <p v-if="diagnostic?.suggestedAction">
            <strong>Next step</strong> {{ diagnostic.suggestedAction }}
          </p>
          <p v-if="diagnostic?.relatedResource">
            Related resource · {{ diagnostic.relatedResource }}
          </p>
          <p v-if="node.startedAt">
            Started {{ node.startedAt }} ·
            {{ node.finishedAt ? `Finished ${node.finishedAt}` : 'Not finished' }}
          </p>
          <p v-if="node.published">Publication verified.</p>
          <p v-if="diagnostic?.code === 'ExecutionDiagnosticUnavailable'">
            Retry classification unavailable.
          </p>
          <p v-else-if="typeof node.progress?.reportedRetryable === 'boolean'">
            Reported retryable cause · {{ node.progress.reportedRetryable ? 'yes' : 'no' }}
          </p>
          <details v-if="history.length">
            <summary>Attempt history ({{ history.length }})</summary>
            <ul>
              <li v-for="(item, index) in history" :key="index">
                <strong>{{ item.code }}</strong> {{ item.stage }} · {{ item.message }}
              </li>
            </ul>
          </details>
        </details>
        <details
          v-if="executable"
          class="activity-execution"
          :open="executionOpen"
          @toggle="executionOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary>
            Argo workflow
            <StatusGlyph
              v-if="execution?.phase"
              :value="execution.phase"
              :severity="['Failed', 'Error'].includes(execution.phase) ? 'danger' : 'secondary'"
            />
          </summary>
          <Message v-if="executionError" severity="warn"
            >{{ executionError }} Execution evidence may be stale.</Message
          >
          <Message v-else-if="execution?.unavailableReason" severity="info"
            >{{ execution.unavailableReason }}. Execution history and published readiness are
            separate.</Message
          >
          <p v-if="execution?.workflowRef">{{ execution.workflowRef.name }}</p>
          <a
            v-if="execution?.uiUrl"
            :href="execution.uiUrl"
            target="_blank"
            rel="noopener noreferrer"
            >Open in Argo ↗</a
          >
          <div v-for="step in execution?.nodes || []" :key="step.id" class="execution-step">
            <strong>{{ step.stage }}</strong><span>{{
              step.displayState || step.phase || 'Not started'
            }}</span>
            <span v-if="step.progress?.attempt !== undefined"
              >attempt {{ step.progress.attempt }}</span
            >
            <span v-if="step.progress?.exitCode !== undefined"
              >exit {{ step.progress.exitCode }}</span
            >
            <span v-if="step.progress?.nodeType === 'Retry'"
              >{{ step.progress.attemptChildren }} recorded attempt nodes</span
            >
            <span v-if="outcome.historical.has(step.id)" class="muted">Earlier attempt</span>
            <p v-if="safeExecutionMessage(step)">{{ safeExecutionMessage(step) }}</p>
          </div>
          <p v-if="execution?.nextPageToken" class="muted">
            More execution steps are available in the workflow.
          </p>
        </details>
      </div>
      <details v-if="sharedChildren.length" class="activity-diagnostics activity-shared">
        <summary>
          {{ sharedChildren.length }} shared table
          {{ sharedChildren.length === 1 ? 'input' : 'inputs' }} · listed under preparation
        </summary>
        <ul>
          <li v-for="child in sharedChildren" :key="childKey(child.edge)">
            <button class="resource-name" @click="jumpToDependency(child.node.id)">
              {{ child.edge.label }} · {{ child.node.resourceRef?.name }}
            </button>
          </li>
        </ul>
      </details>
      <div v-if="visibleChildren.length" class="activity-children">
        <ActivityRow
          v-for="child in visibleChildren"
          :key="childKey(child.edge)"
          :node="child.node"
          :nodes="nodes"
          :outgoing="outgoing"
          :path="[...path, node.id]"
          :row-key="rowKey + '/' + childKey(child.edge)"
          :root-key="rootKey"
          :view-id="viewId"
          :shared-tables="sharedTables"
          :refresh="refresh"
          :visible="visible && expanded"
          :selected="selected"
          :label="child.edge.label"
          :relation="child.edge.kind"
          @inspect="inspectChild"
        />
      </div>
    </div>
  </details>
</template>
<style scoped>
.activity-resource {
  --activity-depth-step: 24px;
  --activity-connector: color-mix(in srgb, var(--color-primary) 18%, var(--color-surface, #fff));
}
.activity-row {
  position: relative;
  display: grid;
  grid-template-columns:
    minmax(0, 1fr) var(--activity-state-width, 60px) var(--activity-age-width, 56px)
    var(--activity-actions-width, 25px);
  align-items: center;
  min-height: 64px;
  padding: 10px var(--activity-row-padding, 16px);
  border-top: 1px solid var(--color-border);
  cursor: pointer;
  list-style: none;
}
.activity-row::-webkit-details-marker {
  display: none;
}
.activity-row:hover {
  background: color-mix(in srgb, var(--color-subtle) 50%, var(--color-surface, #fff));
}
.activity-resource.selected > .activity-row {
  background: color-mix(in srgb, var(--color-subtle) 76%, var(--color-surface, #fff));
  box-shadow: inset 3px 0 var(--color-primary);
}
.activity-row-resource {
  position: relative;
  min-width: 0;
  display: grid;
  grid-template-columns: 37px minmax(0, 1fr);
  gap: 8px;
  align-items: start;
  padding-inline-start: min(calc(var(--activity-depth) * var(--activity-depth-step)), 28%);
  padding-inline-end: 6px;
}
.activity-row-icons {
  display: grid;
  grid-template-columns: 13px 16px;
  align-items: center;
  gap: 7px;
  padding-top: 2px;
  color: var(--color-primary);
}
.activity-row-icons .activity-kind-icon {
  grid-column: 2;
}
.activity-disclosure {
  transform: rotate(-90deg);
}
.activity-resource[open] > .activity-row .activity-disclosure {
  transform: none;
}
.activity-branch {
  min-height: 53px;
}
.activity-branch::before {
  content: '';
  position: absolute;
  inset-block: -1px 0;
  left: calc(
    var(--activity-row-padding, 16px) +
      min(calc((var(--activity-depth) - 1) * var(--activity-depth-step) + 10px), 20%)
  );
  border-left: 1px solid var(--activity-connector);
  pointer-events: none;
}
.activity-branch::after {
  content: '';
  position: absolute;
  top: 50%;
  left: calc(
    var(--activity-row-padding, 16px) +
      min(calc((var(--activity-depth) - 1) * var(--activity-depth-step) + 10px), 20%)
  );
  width: 10px;
  border-top: 1px solid var(--activity-connector);
  pointer-events: none;
}
.activity-context {
  min-width: 0;
  display: grid;
  gap: 2px;
  overflow-wrap: anywhere;
  text-align: start;
  font-size: 13px;
  line-height: 1.35;
}
.activity-name,
.activity-evidence-button {
  border: 0;
  color: inherit;
  background: none;
  cursor: pointer;
}
.activity-name {
  display: block;
  justify-self: start;
  max-width: 100%;
  margin: 0;
  padding: 0;
  font: inherit;
  font-weight: 700;
  text-align: left;
  overflow-wrap: anywhere;
}
.activity-name:hover {
  color: var(--color-primary);
  text-decoration: underline;
  text-underline-offset: 3px;
}
.activity-evidence-button {
  display: inline-grid;
  place-items: center;
  grid-column: 4;
  width: 100%;
  min-height: 27px;
  padding: 0;
  border-radius: 4px;
  color: var(--color-muted);
}
.activity-evidence-button:hover,
.activity-evidence-button[aria-expanded='true'] {
  background: var(--color-subtle);
  color: var(--color-primary);
}
.activity-meta,
.activity-time,
.activity-reason {
  font-size: 12px;
  color: var(--color-muted);
}
.activity-time {
  grid-column: 3;
  padding-inline-start: 1px;
}
.activity-retrying {
  font-size: 12px;
  color: var(--color-warning);
}
.activity-failure {
  font-size: 12px;
  color: var(--color-danger);
}
.activity-state {
  grid-column: 2;
  justify-self: center;
}
.activity-evidence,
.activity-shared {
  margin: 0;
  padding: 8px 16px 8px 40px;
  border-top: 1px solid var(--color-border);
  background: var(--color-background);
}
.activity-diagnostics {
  font-size: 12px;
  color: var(--color-muted);
}
.activity-diagnostics summary,
.activity-execution summary {
  cursor: pointer;
}
.activity-execution {
  margin-top: 8px;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 8px 10px;
  background: var(--color-surface, #fff);
  font-size: 12px;
}
.activity-execution > summary {
  display: flex;
  align-items: center;
  gap: 8px;
}
.activity-execution > summary::before {
  content: '▸';
}
.activity-execution[open] > summary::before {
  content: '▾';
}
.execution-step {
  display: flex;
  gap: 10px;
  flex-wrap: wrap;
  border-top: 1px solid var(--color-border);
  padding: 7px 0;
}
.execution-step p {
  flex-basis: 100%;
  margin: 0;
  overflow-wrap: anywhere;
}
@media (max-width: 640px) {
  .activity-resource {
    --activity-depth-step: 13px;
  }
  .activity-row {
    grid-template-columns: minmax(0, 1fr) minmax(52px, 25%) var(--activity-age-width, 38px) var(
        --activity-actions-width,
        22px
      );
    min-height: 58px;
  }
  .activity-row-resource {
    grid-template-columns: 29px minmax(0, 1fr);
    gap: 4px;
  }
  .activity-row-icons {
    grid-template-columns: 11px 14px;
    gap: 3px;
  }
  .activity-branch::before,
  .activity-branch::after {
    display: none;
  }
  .activity-evidence,
  .activity-shared {
    padding-inline: 12px;
  }
}
</style>
