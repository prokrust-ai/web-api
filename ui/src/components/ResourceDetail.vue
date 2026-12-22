<script setup lang="ts">
import { useQueryContext } from '../query-context'
import { predictionModelRef } from '../query-history'
import { queryParent } from '../query-lineage'
import { resourceTitle } from '../resource-title'
import ResourceTitleEdit from './ResourceTitleEdit.vue'
import { isActiveTraining } from '../training-logs'
import {
  queryDefinitionLocation,
  queryResourceLocation,
  withComparison,
} from '../query-resource-navigation'
const queryContext = useQueryContext()
import FieldTree from './FieldTree.vue'
import SnapshotProfile from './SnapshotProfile.vue'
import ResourceBudget from './ResourceBudget.vue'
import PodPlacement from './PodPlacement.vue'
import { selection } from '../placement'
import type { JsonObject } from '@bufbuild/protobuf'
import { randomId } from '../random-id'
import { validateBuildResources } from '../forms'
import DeleteResource from './DeleteResource.vue'
import ResourceHealth from './ResourceHealth.vue'
import EndpointRequest from './EndpointRequest.vue'
import { healthSummary } from '../resource-health'
import { ref, computed, watch, onScopeDispose, defineAsyncComponent } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Button from 'primevue/button'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'
import Select from 'primevue/select'
import StatusGlyph from './StatusGlyph.vue'
import Dialog from 'primevue/dialog'
import Message from 'primevue/message'
import ArtifactView from './ArtifactView.vue'
import ReportView from './ReportView.vue'
import ConversionReportView from './ConversionReportView.vue'
import { catalog, resourceApi, options, errorText, type Kind } from '../api'
import { identity, phase, ready, licenseAdmission, field, object, text, json } from '../resources'
import {
  WatchEventType,
  type Resource,
  type LogTarget,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const PerformanceCaptureView = defineAsyncComponent(
  () => import('./diagnostics/PerformanceCaptureView.vue'),
)
const TrainingDiagnosticsView = defineAsyncComponent(
  () => import('./diagnostics/TrainingDiagnosticsView.vue'),
)
const StudyComparison = defineAsyncComponent(() => import('./StudyComparison.vue'))
const TrainingRunLogs = defineAsyncComponent(() => import('./TrainingRunLogs.vue'))
const props = defineProps<{
  resource: Resource
  kind: Kind
  inInspector?: boolean
  compactInspector?: boolean
  resultNavigation?: boolean
  retainedModel?: boolean
}>()
const emit = defineEmits<{ updated: [resource: Resource]; close: [] }>()
const compactResult = computed(
  () => !!(props.resultNavigation && !props.inInspector && queryContext?.compact.value),
)
const router = useRouter()
const route = useRoute()
const showRunLogs = computed(
  () =>
    props.kind === 'TrainingRun' &&
    api.value.targets &&
    isActiveTraining(live.value) &&
    !deletionRequested.value,
)
const detailTabs = computed(() => {
  const details = { value: 'configuration', label: 'Details' }
  if (props.kind === 'PredictionRun')
    return ready(live.value) ? [{ value: 'results', label: 'Results' }, details] : [details]
  if (props.kind === 'InferenceEndpoint') return [details]
  if (props.kind === 'TrainingStudy') return [{ value: 'compare', label: 'Compare' }, details]
  if (props.kind === 'Model')
    return [
      { value: 'evaluation', label: 'Evaluation' },
      details,
      ...(props.retainedModel ? [{ value: 'diagnostics', label: 'Training history' }] : []),
    ]
  return [
    { value: 'diagnostics', label: 'Charts' },
    details,
    ...(showRunLogs.value ? [{ value: 'logs', label: 'Live logs' }] : []),
  ]
})
const detailView = computed(() => {
  if (!props.resultNavigation) return 'configuration'
  const tabs = detailTabs.value
  return (tabs.find((tab) => tab.value === route.query.view) || tabs[0]!).value
})
function detailTab(value: string) {
  return { path: route.path, query: { ...route.query, uid: props.resource.uid, view: value } }
}
const live = ref<Resource>(props.resource),
  error = ref(''),
  watchMessage = ref(''),
  refreshing = ref(false),
  deleted = ref(false),
  deletionRequested = ref(false)
const title = computed(() => resourceTitle(props.kind, live.value, queryContext?.rows.value))
const health = computed(() => healthSummary(live.value))
const detailKind = computed(() => {
  switch (props.kind) {
    case 'TrainingStudy':
      return 'Training study'
    case 'TrainingRun':
      return 'Training run'
    case 'PredictionRun':
      return 'Batch prediction'
    case 'InferenceEndpoint':
      return 'Online endpoint'
    default:
      return props.kind
  }
})
const actionKind = computed(() =>
  props.kind === 'TrainingStudy'
    ? 'study'
    : props.kind === 'TrainingRun'
      ? 'run'
      : detailKind.value.toLowerCase(),
)
const activity = computed(() => ({
  path: '/activity',
  query: {
    inspectKind: props.kind,
    inspectName: live.value.name,
    inspectUid: live.value.uid,
    inspectNamespace: live.value.namespace,
  },
}))
const parentQuery = computed(() => queryParent(props.kind, live.value))
const cancelVisible = ref(false),
  cancelling = ref(false),
  targets = ref<LogTarget[]>([]),
  target = ref<LogTarget>(),
  logText = ref(''),
  logError = ref(''),
  logging = ref(false)
const showLog = ref(false),
  logTrimmed = ref(false)
const detailPhase = computed(() =>
  deleted.value ? 'Deleted' : deletionRequested.value ? 'Deletion requested' : phase(live.value),
)
const phaseSeverity = computed(() => {
  if (detailPhase.value === 'Running') return 'info'
  if (['Failed', 'Evicted', 'Corrupt'].includes(detailPhase.value)) return 'danger'
  if (['Ready', 'Succeeded', 'Completed'].includes(detailPhase.value)) return 'success'
  return 'secondary'
})
let controller = new AbortController(),
  logController = new AbortController()
const visibleStatus = computed(() => {
  if (!live.value.status) return
  const { failure: _failure, failureHistory: _history, ...status } = live.value.status
  return status
})
const api = computed(() => resourceApi[props.kind])
const includedTableSnapshots = computed(() =>
  Object.entries(object(field(live.value.spec, 'data.tableSnapshots'))).sort(([left], [right]) =>
    left.localeCompare(right),
  ),
)
const tableDigestFailure = computed(
  () =>
    props.kind === 'TableSnapshot' &&
    /digest.*(match|chang)|expectedTableDigest/i.test(
      healthSummary(live.value).primary?.message || '',
    ),
)
function inspectReferencedTable() {
  router.push({
    path: `/data/tables/${encodeURIComponent(text(field(live.value.spec, 'data.tableRef.name')))}`,
  })
}
function replacementSnapshot() {
  router.push({
    path: '/data/table-snapshots',
    query: { replacement: live.value.name, uid: live.value.uid },
  })
}
const profileOpen = ref<Record<string, boolean>>({})
const retryVisible = ref(false),
  retryBusy = ref(false),
  retryClean = ref(false),
  retryEvidence = ref('Cleanup evidence has not been checked.'),
  retryChecking = ref(false)
const retryPlacement = ref('')
const retryResources = ref<JsonObject>({
  requests: { cpu: '1', memory: '2Gi' },
  limits: { memory: '2Gi' },
})
let retryRequestId = ''
watch(retryVisible, (open) => {
  if (open) {
    retryRequestId = randomId()
    void inspectRetryCleanup()
    if (props.kind === 'GraphSnapshot')
      retryResources.value = { requests: { cpu: '1', memory: '6Gi' }, limits: { memory: '8Gi' } }
  }
})
async function inspectRetryCleanup() {
  const target = live.value,
    reference = object(target.status?.lastBuildRef)
  retryClean.value = false
  retryChecking.value = true
  try {
    if (!text(reference.name) || !text(reference.uid))
      throw new Error('Previous Build identity is unavailable.')
    const build = await resourceApi.SnapshotBuild.get(
      { namespace: target.namespace, name: text(reference.name) },
      options(controller.signal),
    )
    if (
      controller.signal.aborted ||
      target.uid !== live.value.uid ||
      target.resourceVersion !== live.value.resourceVersion
    )
      return
    const bound =
      build.uid === reference.uid &&
      field(build.spec, 'request.snapshotRef.kind') === props.kind &&
      field(build.spec, 'request.snapshotRef.uid') === target.uid &&
      field(build.spec, 'request.snapshotRef.name') === target.name &&
      Number(field(build.spec, 'request.ordinal')) === Number(reference.ordinal) &&
      Number(target.status?.lastAttemptOrdinal) === Number(reference.ordinal)
    const clean =
      !build.deletionTimestamp &&
      !target.deletionTimestamp &&
      !target.status?.publication &&
      !target.status?.activeBuildRef &&
      text(target.status?.observedGeneration) === String(target.generation) &&
      text(build.status?.observedGeneration) === String(build.generation) &&
      build.status?.phase === 'Failed' &&
      build.status?.cleanup === 'Clean'
    if (bound) retryPlacement.value = text(field(build.spec, 'request.placementTemplateRef.name'))
    retryClean.value = bound && clean
    retryEvidence.value = retryClean.value
      ? 'Exact failed Build has current Clean cleanup evidence. New attempts retain immutable snapshot data.'
      : 'Retry waits for the exact current failed Build, unchanged target identity and verified Clean cleanup.'
  } catch (cause) {
    if (!controller.signal.aborted) retryEvidence.value = errorText(cause)
  } finally {
    if (!controller.signal.aborted) retryChecking.value = false
  }
}
async function retrySnapshotBuild() {
  if (retryBusy.value || !retryClean.value) return
  retryBusy.value = true
  error.value = ''
  try {
    validateBuildResources(retryResources.value)
    const placement = selection(
      props.kind === 'TableSnapshot' ? 'snapshotTable' : 'snapshotGraph',
      retryPlacement.value,
    )
    await catalog.retrySnapshot(
      {
        ...identity(live.value),
        kind: props.kind,
        requestId: retryRequestId,
        resources: retryResources.value,
        ...(placement ? { placementTemplateRef: placement } : {}),
      },
      options(controller.signal),
    )
    retryVisible.value = false
    await refresh()
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    retryBusy.value = false
  }
}
const terminal = computed(() =>
  ['Succeeded', 'Completed', 'Failed', 'Cancelled', 'Evicted', 'Ready', 'Corrupt'].includes(
    phase(live.value),
  ),
)
watch(terminal, (finished) => {
  if (finished && props.resultNavigation && props.kind === 'PredictionRun' && showLog.value) {
    stopLogs()
    showLog.value = false
  }
})
const canCancel = computed(
  () =>
    api.value.cancel &&
    !terminal.value &&
    !deleted.value &&
    !deletionRequested.value &&
    !live.value.deletionTimestamp,
)
function accept(r: Resource) {
  if (r.uid !== props.resource.uid || r.namespace !== props.resource.namespace)
    throw new Error('Resource was replaced. Select its new identity from the list.')
  live.value = r
  queryContext?.updateResource(props.kind, r)
  emit('updated', r)
}
async function refresh() {
  const signal = controller.signal
  refreshing.value = true
  error.value = ''
  try {
    const r = await api.value.get(
      { namespace: live.value.namespace, name: live.value.name },
      options(signal),
    )
    if (!signal.aborted) accept(r)
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    if (!signal.aborted) refreshing.value = false
  }
}
function pause(signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    const done = () => {
      clearTimeout(timer)
      signal.removeEventListener('abort', done)
      resolve()
    }
    const timer = setTimeout(done, 2000)
    signal.addEventListener('abort', done, { once: true })
  })
}
async function follow() {
  const signal = controller.signal,
    method = api.value.watch
  if (!method) return
  while (!signal.aborted) {
    try {
      for await (const event of method(identity(live.value), options(signal))) {
        if (signal.aborted) return
        if (event.type === WatchEventType.DELETED) {
          deleted.value = true
          watchMessage.value = 'This resource was deleted. Refresh the list to select another.'
          return
        }
        if (event.resource) accept(event.resource)
        watchMessage.value = 'Live updates connected'
      }
      if (!signal.aborted) watchMessage.value = 'Reconnecting live updates…'
    } catch (e) {
      if (!signal.aborted) {
        watchMessage.value = `Live updates stopped. ${errorText(e)} Use Refresh for current status.`
        return
      }
    }
    await pause(signal)
  }
}
async function cancel() {
  if (!api.value.cancel || cancelling.value) return
  cancelling.value = true
  error.value = ''
  const signal = controller.signal
  try {
    const r = await api.value.cancel(identity(live.value), options(signal))
    if (!signal.aborted) {
      accept(r)
      cancelVisible.value = false
    }
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    cancelling.value = false
  }
}
async function discoverLogs() {
  if (!api.value.targets || props.kind === 'TrainingRun') return
  showLog.value = true
  logError.value = ''
  const signal = controller.signal
  try {
    const r = await api.value.targets(identity(live.value), options(signal))
    if (!signal.aborted) {
      targets.value = r.targets
      target.value = r.targets[0]
    }
  } catch (e) {
    if (!signal.aborted) logError.value = errorText(e)
  }
}
defineExpose({ discoverLogs })
async function readLogs() {
  if (!target.value || !api.value.logs) return
  logController.abort()
  const current = (logController = new AbortController())
  logging.value = true
  logError.value = ''
  logText.value = ''
  logTrimmed.value = false
  try {
    for await (const line of api.value.logs(
      {
        ...identity(live.value),
        podName: target.value.podName,
        container: target.value.container,
        tailLines: 500n,
        follow: true,
      },
      options(AbortSignal.any([current.signal, controller.signal])),
    )) {
      if (current.signal.aborted || controller.signal.aborted) return
      logText.value += line.line + '\n'
      if (logText.value.length > 200000) {
        logText.value = logText.value.slice(-200000)
        logTrimmed.value = true
      }
    }
  } catch (e) {
    if (!current.signal.aborted && !controller.signal.aborted) logError.value = errorText(e)
  } finally {
    if (current === logController) logging.value = false
  }
}

const relatedModel = computed(() => {
  const run = live.value
  const prediction = props.kind === 'PredictionRun' || props.kind === 'InferenceEndpoint'
  if (props.kind !== 'TrainingRun' && !prediction) return
  const ref = prediction
    ? predictionModelRef(run)
    : {
        name: text(field(run.status, 'outputs.model.name')),
        uid: text(field(run.status, 'outputs.model.uid')),
      }
  if (!ref) return
  const { name, uid } = ref
  if (!name || !uid) return
  const model = queryContext?.rows.value.Model?.find(
    (item) => item.name === name && item.uid === uid,
  )
  // An explicit scoring query can differ from the model's training query.
  const target = queryResourceLocation(
    'Model',
    { name, uid },
    model || !prediction ? queryContext : undefined,
  )
  return {
    name,
    title:
      model && props.kind !== 'InferenceEndpoint'
        ? resourceTitle('Model', model, queryContext?.rows.value)
        : name,
    link: prediction ? target : withComparison(target, route),
  }
})
watch(
  () => props.resource,
  (resource) => {
    if (resource.uid === live.value.uid && resource.namespace === live.value.namespace)
      live.value = resource
  },
)
watch(
  [() => props.resource.uid, () => props.kind],
  () => {
    controller.abort()
    logController.abort()
    controller = new AbortController()
    live.value = props.resource
    deleted.value = false
    error.value = ''
    watchMessage.value = ''
    showLog.value = false
    targets.value = []
    logText.value = ''
    void refresh()
    void follow()
  },
  { immediate: true },
)
onScopeDispose(() => {
  controller.abort()
  logController.abort()
})
function stopLogs() {
  logController.abort()
  logging.value = false
}
</script>
<template>
  <div class="stack" :class="{ 'training-resource-detail': resultNavigation }">
    <section class="resource-detail-panel" :class="{ panel: !resultNavigation }">
      <template v-if="resultNavigation">
        <Teleport v-if="compactResult" to="#query-result-title">
          <h2 :title="live.name" aria-current="page">{{ title }}</h2>
        </Teleport>
        <Teleport to="#query-result-actions" :disabled="!compactResult">
          <div class="training-heading" :class="{ 'compact-heading': compactResult }">
            <div class="training-heading-content">
              <div class="training-name">
                <template v-if="compactResult">
                  <small>{{ detailKind }} · {{ detailPhase }}</small>
                  <strong>{{ title }}</strong>
                </template>
                <h2 v-else-if="!inInspector" :title="live.name">{{ title }}</h2>
                <ResourceTitleEdit
                  v-if="!inInspector"
                  :show-label="compactResult"
                  :kind="kind"
                  :resource="live"
                  :disabled="deleted || deletionRequested"
                  @updated="accept"
                />
                <StatusGlyph v-if="!compactResult" :value="detailPhase" :severity="phaseSeverity" />
              </div>
              <p v-if="!compactResult || (relatedModel && !deleted)" class="training-heading-meta">
                <span v-if="!compactResult">{{ detailKind }}</span>
                <RouterLink
                  v-if="relatedModel && !deleted"
                  class="related-model"
                  :title="relatedModel.name"
                  :to="relatedModel.link"
                  >{{ kind === 'InferenceEndpoint' ? 'View model' : 'Model' }} ·
                  {{ relatedModel.title }} <UiIcon v-if="!compactResult" name="arrow"
                /></RouterLink>
              </p>
            </div>
            <div class="training-heading-actions">
              <RouterLink
                v-if="queryContext && kind !== 'Model' && !deleted"
                class="inspect-activity"
                :to="activity"
                aria-label="Open activity"
                ><UiIcon v-if="!compactResult" name="activity" /> Activity</RouterLink
              >
              <Button
                v-if="canCancel"
                :label="kind === 'TrainingStudy' ? 'Cancel study' : 'Cancel run'"
                severity="danger"
                text
                size="small"
                @click="cancelVisible = true"
              />
              <details class="training-actions-menu" :open="compactResult || undefined">
                <summary v-show="!compactResult" :aria-label="'More ' + actionKind + ' actions'">
                  <UiIcon name="more" />
                </summary>
                <div class="training-actions-popover">
                  <RefreshButton
                    label="Refresh details"
                    show-label
                    :loading="refreshing"
                    @click="refresh"
                  />
                  <DeleteResource
                    :kind="kind"
                    :resource="live"
                    :disabled="deleted || deletionRequested"
                    @requested="deletionRequested = true"
                  />
                  <Button
                    v-if="!inInspector"
                    label="Close details"
                    severity="secondary"
                    text
                    @click="emit('close')"
                  />
                </div>
              </details>
            </div>
          </div>
        </Teleport>
      </template>
      <div v-else class="detail-heading">
        <div class="detail-name">
          <span class="eyebrow">{{ kind }}</span>
          <template v-if="!inInspector && !(queryContext && kind === 'PredictionQuery')">
            <h2 :title="live.name">{{ title }}</h2>
            <ResourceTitleEdit
              :kind="kind"
              :resource="live"
              :disabled="deleted || deletionRequested"
              @updated="accept"
            />
          </template>
          <StatusGlyph
            :value="detailPhase"
            :severity="licenseAdmission(live) ? 'warn' : phaseSeverity"
          />
        </div>
        <div class="actions">
          <DeleteResource
            :kind="kind"
            :resource="live"
            :disabled="deleted || deletionRequested"
            @requested="deletionRequested = true"
          />
          <RefreshButton
            label="Refresh details"
            :show-label="!!queryContext || kind === 'PredictionRun' || kind === 'InferenceEndpoint'"
            text
            :loading="refreshing"
            @click="refresh"
          /><Button
            v-if="!inInspector"
            aria-label="Close details"
            label="×"
            severity="secondary"
            text
            @click="emit('close')"
          />
        </div>
      </div>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message><Message
        v-if="(deletionRequested || live.deletionTimestamp) && !deleted"
        severity="warn"
      >
        <template
          v-if="
            kind === 'PredictionQuery' && live.annotations['ml.prokrust.ai/query-cascade-progress']
          "
        >
          {{ live.annotations['ml.prokrust.ai/query-cascade-progress'] }}
        </template>
        <template v-else>
          Deletion requested. The record remains until controller-owned finalizers complete. Stored
          artifacts follow retention policy.
        </template>
      </Message>
      <p
        v-if="parentQuery && !deleted && !queryContext && (kind !== 'Model' || inInspector)"
        class="muted"
      >
        {{ kind === 'PredictionRun' ? 'Scoring query' : 'Training query' }}
        <RouterLink :to="queryDefinitionLocation(parentQuery)">
          {{ parentQuery.name }}
        </RouterLink>
      </p>
      <Message v-if="!deleted && licenseAdmission(live)" severity="warn" role="status">
        <strong>{{ licenseAdmission(live)!.label }}.</strong>
        {{ licenseAdmission(live)!.message }}
        Existing admitted jobs and inference continue when renewal is unavailable.
      </Message>
      <RouterLink
        v-if="inInspector && !compactInspector && !deleted && kind === 'TrainingRun'"
        :to="queryResourceLocation('TrainingRun', live, queryContext)"
      >
        Open training diagnostics →
      </RouterLink>
      <RouterLink
        v-if="inInspector && !deleted && kind === 'TrainingStudy'"
        :to="queryResourceLocation('TrainingStudy', live, queryContext)"
      >
        Open study comparison →
      </RouterLink>
      <p v-if="!resultNavigation && relatedModel && !deleted" class="muted">
        <RouterLink v-if="kind === 'InferenceEndpoint'" :to="relatedModel.link"
          >View model · {{ relatedModel.name }}</RouterLink
        >
        <template v-else>
          Model
          <RouterLink :to="relatedModel.link" :title="relatedModel.name">{{
            relatedModel.title
          }}</RouterLink>
        </template>
      </p>
      <nav
        v-if="resultNavigation && detailTabs.length > 1 && !deleted"
        class="query-tabs training-detail-tabs"
        :aria-label="detailKind + ' detail navigation'"
      >
        <RouterLink
          v-for="tab in detailTabs"
          :key="tab.value"
          :to="detailTab(tab.value)"
          :class="{ 'training-tab-active': detailView === tab.value }"
          :aria-current="detailView === tab.value ? 'page' : undefined"
          aria-current-value="false"
          >{{ tab.label }}</RouterLink
        >
      </nav>
      <Message
        v-if="
          resultNavigation &&
          !deleted &&
          detailView !== 'configuration' &&
          (health.failure || phaseSeverity === 'danger')
        "
        severity="error"
      >
        <strong>{{ health.primary?.reason || detailPhase }}</strong> {{ health.primary?.message }}
        {{ health.failure?.suggestedAction }}
        <RouterLink :to="detailTab('configuration')">View details</RouterLink>
      </Message>
      <Message v-else-if="!deleted && detailView === 'evaluation' && !ready(live)" severity="info"
        >Evaluation will appear when the model is ready.</Message
      >
      <p
        v-if="watchMessage && (deleted || detailView === 'configuration')"
        class="muted resource-watch"
        role="status"
      >
        {{ watchMessage }}
      </p>
      <EndpointRequest
        v-if="
          kind === 'InferenceEndpoint' && !deleted && !deletionRequested && !live.deletionTimestamp
        "
        :endpoint="live"
      />
      <div
        v-if="!deleted && detailView === 'configuration'"
        class="resource-detail-panel"
        :class="{ panel: resultNavigation }"
      >
        <ResourceHealth :resource="live" />
        <div v-if="tableDigestFailure" class="actions">
          <Button
            label="Inspect referenced Table"
            severity="secondary"
            @click="inspectReferencedTable"
          /><Button label="Create replacement from current Table" @click="replacementSnapshot" />
        </div>
        <div v-if="kind === 'TableSnapshot' || kind === 'GraphSnapshot'" class="actions">
          <RouterLink
            :to="{
              path: `/data/${kind === 'TableSnapshot' ? 'tables' : 'graphs'}/${encodeURIComponent(text(field(live.spec, kind === 'TableSnapshot' ? 'data.tableRef.name' : 'data.graphRef.name')))}`,
            }"
            >Open {{ kind === 'TableSnapshot' ? 'Table' : 'Graph' }} definition</RouterLink
          >
        </div>
        <Button
          v-if="
            !live.deletionTimestamp &&
            ['TableSnapshot', 'GraphSnapshot'].includes(kind) &&
            !live.status?.publication &&
            ['Failed', 'Blocked', 'Pending'].includes(phase(live))
          "
          label="Review another build…"
          outlined
          @click="retryVisible = true"
        />
        <Dialog
          v-model:visible="retryVisible"
          modal
          header="Retry snapshot build"
          class="review-workspace"
        >
          <p>
            Create a new attempt for the same immutable snapshot. Published table inputs and the
            committed source resolution remain pinned. If source inputs were not fully pinned or
            their retention expired, a new snapshot may be required.
          </p>
          <PodPlacement
            v-model="retryPlacement"
            :role="kind === 'TableSnapshot' ? 'snapshotTable' : 'snapshotGraph'"
            :disabled="retryBusy"
          />
          <ResourceBudget
            v-model="retryResources"
            label="Retry build resources"
            :disabled="retryBusy"
          />
          <Message :severity="retryClean ? 'info' : 'warn'">{{ retryEvidence }}</Message>
          <RefreshButton
            label="Refresh cleanup evidence"
            outlined
            :loading="retryChecking"
            @click="inspectRetryCleanup"
          />
          <Message v-if="error" severity="error">{{ error }}</Message>
          <template #footer
            ><Button
              label="Start build"
              :loading="retryBusy"
              :disabled="!retryClean || retryChecking"
              @click="retrySnapshotBuild"
          /></template>
        </Dialog>
        <section
          v-if="kind === 'GraphSnapshot'"
          class="detail-section"
          aria-label="Included table snapshots"
        >
          <h3>Included table snapshots</h3>
          <ul>
            <li v-for="[alias, reference] in includedTableSnapshots" :key="alias">
              {{ alias }} ·
              <RouterLink
                :to="{
                  path: `/data/table-snapshots/${encodeURIComponent(text(field(reference, 'name')))}`,
                  query: { uid: text(field(reference, 'uid')) || undefined },
                }"
                >{{ field(reference, 'name') }}</RouterLink
              >
              <details @toggle="profileOpen[alias] = ($event.target as HTMLDetailsElement).open">
                <summary>Observed dates for {{ alias }}</summary>
                <SnapshotProfile
                  v-if="profileOpen[alias]"
                  :namespace="live.namespace"
                  :name="text(field(reference, 'name'))"
                  :uid="text(field(reference, 'uid'))"
                  :expected-manifest="text(field(reference, 'artifactDigest'))"
                />
              </details>
            </li>
          </ul>
          <p>Open an included table snapshot to inspect its exact coverage and source pins.</p>
        </section>
        <SnapshotProfile
          v-if="kind === 'TableSnapshot' && ready(live)"
          :namespace="live.namespace"
          :name="live.name"
          :uid="live.uid"
        />
        <section
          v-if="field(live.spec, 'data.coverage')"
          class="detail-section"
          aria-label="Snapshot coverage"
        >
          <h3>Coverage (UTC)</h3>
          <FieldTree :value="field(live.spec, 'data.coverage')" />
        </section>
        <section
          v-if="live.status?.artifact || live.status?.artifacts"
          class="detail-section"
          aria-label="Published artifacts"
        >
          <h3>Published artifacts</h3>
          <FieldTree :value="live.status.artifact || live.status.artifacts" />
        </section>
        <dl class="facts resource-identity">
          <dt>Resource name</dt>
          <dd class="code">{{ live.name }}</dd>
          <dt>Namespace</dt>
          <dd>{{ live.namespace }}</dd>
          <dt>Identity</dt>
          <dd class="code">{{ live.uid }}</dd>
          <dt>Generation</dt>
          <dd>
            {{ live.generation.toString() }} · observed
            {{ text(live.status?.observedGeneration) || 'pending' }}
          </dd>
        </dl>
        <div
          v-if="kind === 'TableSnapshot' && live.status?.progress"
          class="status-line"
          role="status"
        >
          <span
            >Conversion · {{ field(live.status, 'progress.completedUnits') ?? 0 }} /
            {{ field(live.status, 'progress.plannedUnits') ?? 'pending' }} units complete</span
          >
          <span v-if="field(live.status, 'progress.activeUnits') !== undefined">
            · {{ field(live.status, 'progress.activeUnits') }} active ·
            {{ field(live.status, 'progress.pendingUnits') ?? 0 }} pending</span
          >
        </div>
        <Message
          v-if="
            kind === 'TableSnapshot' &&
            Number(field(live.status, 'progress.waitingForCapacityPods')) > 0
          "
          severity="info"
          role="status"
        >
          Waiting for compute capacity:
          {{ field(live.status, 'progress.waitingForCapacityPods') }} conversion Pods cannot yet be
          scheduled.
        </Message>
        <div class="actions">
          <Button
            v-if="
              api.targets &&
              kind !== 'TrainingRun' &&
              !compactInspector &&
              (!resultNavigation || (kind === 'PredictionRun' && !terminal))
            "
            label="View run logs"
            severity="secondary"
            @click="discoverLogs"
          /><Button
            v-if="!resultNavigation && canCancel"
            label="Cancel work…"
            severity="danger"
            outlined
            @click="cancelVisible = true"
          />
        </div>
        <details class="resource-specification">
          <summary>Resource specification and status</summary>
          <h4>Configuration</h4>
          <FieldTree :value="live.spec" label="Resource configuration fields" />
          <h4>Status</h4>
          <FieldTree :value="visibleStatus" label="Resource status fields" />
        </details>
      </div>
    </section>
    <StudyComparison v-if="!deleted && detailView === 'compare'" :study="live" />
    <TrainingRunLogs v-if="!deleted && detailView === 'logs'" :resource="live" />
    <TrainingDiagnosticsView
      v-if="
        !deleted && detailView === 'diagnostics' && (kind === 'TrainingRun' || kind === 'Model')
      "
      :key="live.uid"
      :resource="live"
      :kind="kind"
      :logs-location="showRunLogs ? detailTab('logs') : undefined"
    />
    <PerformanceCaptureView
      v-if="
        !deleted &&
        detailView === 'configuration' &&
        [
          'SnapshotBuild',
          'TrainingRun',
          'PredictionRun',
          'InferenceEndpoint',
          'BallistaCluster',
        ].includes(kind)
      "
      :key="`performance-${live.uid}`"
      :kind="kind"
      :name="live.name"
      :uid="live.uid"
    />
    <section v-if="showLog && !deleted && detailView === 'configuration'" class="panel">
      <div class="actions between">
        <h3>Live Pod logs</h3>
        <Button v-if="logging" label="Stop logs" severity="secondary" @click="stopLogs" />
      </div>
      <p class="muted">Logs remain available only while their Pod exists.</p>
      <div class="actions">
        <Select
          v-model="target"
          :options="targets"
          :option-label="(t: LogTarget) => t.podName + ' / ' + t.container"
          placeholder="No live log targets"
          aria-label="Log target"
          :disabled="logging"
        /><Button label="Stream logs" :disabled="!target || logging" @click="readLogs" />
      </div>
      <Message v-if="logError" severity="error">{{ logError }}</Message>
      <p v-if="logTrimmed" class="muted">Showing the most recent 200,000 characters.</p>
      <pre class="log">{{ logText || 'Select a container to read its logs.' }}</pre>
    </section>
    <ArtifactView
      v-if="
        !deleted &&
        ready(live) &&
        (kind === 'TableSnapshot' || kind === 'PredictionRun') &&
        (!resultNavigation || detailView === 'results')
      "
      :key="live.uid"
      :resource="live"
      :kind="kind"
    /><ReportView
      v-if="
        !deleted &&
        ready(live) &&
        (detailView === 'evaluation' || (!resultNavigation && !inInspector)) &&
        (kind === 'Model' || kind === 'TrainingRun')
      "
      :key="live.uid"
      :resource="live"
      :kind="kind"
    /><ConversionReportView
      v-if="
        !deleted &&
        kind === 'TableSnapshot' &&
        (ready(live) ||
          field(live.status, 'failure.details.mediaType') ===
            'application/vnd.prokrust.conversion-failure-index.v1+json')
      "
      :key="live.uid + '-conversion'"
      :resource="live"
    /><Dialog
      v-model:visible="cancelVisible"
      modal
      header="Cancel running work?"
      :style="{ width: '460px' }"
      ><p>
        Request cancellation of {{ kind }} <strong>{{ live.name }}</strong>. Published results
        remain immutable.
      </p>
      <Message v-if="error" severity="error">{{ error }}</Message><template #footer
        ><Button
          label="Keep running"
          severity="secondary"
          :disabled="cancelling"
          @click="cancelVisible = false" /><Button
          label="Confirm cancellation"
          severity="danger"
          :loading="cancelling"
          @click="cancel" /></template
    ></Dialog>
  </div>
</template>

<style scoped>
.resource-detail-panel {
  display: flex;
  flex-direction: column;
  gap: 1rem;
}
.detail-heading {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  flex-wrap: wrap;
  gap: 1rem;
  padding-bottom: 1rem;
  border-bottom: 1px solid var(--color-border);
}
.detail-name {
  min-width: 0;
}
.detail-name .eyebrow {
  margin-bottom: 0.35rem;
  font-size: 0.65rem;
  letter-spacing: 0.1em;
}
.detail-name h2 {
  margin-bottom: 0.55rem;
  overflow-wrap: anywhere;
}
.detail-section {
  padding: 1rem;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  min-width: 0;
}
.detail-section h3 {
  font-size: 0.9rem;
}
.detail-section ul {
  display: grid;
  gap: 0.7rem;
  padding-left: 1.2rem;
  overflow-wrap: anywhere;
}
.resource-identity {
  font-size: 0.8rem;
  background: var(--color-background);
  padding: 1rem;
  margin: 0;
  border-radius: 8px;
}
.resource-specification {
  border-top: 1px solid var(--color-border);
  padding-top: 0.3rem;
}
.training-resource-detail {
  gap: 1rem;
}
.training-resource-detail .resource-watch {
  margin: 0;
  font-size: 0.8rem;
}
.training-heading,
.training-name,
.training-heading-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.4rem 0.85rem;
}
.training-heading {
  justify-content: space-between;
}
.training-heading + .training-detail-tabs {
  margin-top: -0.65rem;
}
.training-heading-actions {
  margin-inline-start: auto;
}
.training-heading-content {
  min-width: 0;
}
.training-name {
  flex-wrap: nowrap;
  column-gap: 0.4rem;
}
.training-name h2 {
  min-width: 0;
  margin: 0;
  font-size: 1.25rem;
  overflow-wrap: anywhere;
}
.inspect-activity {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  font-size: 0.875rem;
  color: var(--color-muted);
  text-decoration: none;
}
.related-model {
  overflow-wrap: anywhere;
  font-weight: 550;
}
.training-heading-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.3rem 0.8rem;
  color: var(--color-muted);
  font-size: 0.82rem;
  margin: 0.25rem 0 0;
}
.training-actions-menu {
  position: relative;
}
.training-actions-menu summary {
  display: grid;
  width: 2.2rem;
  height: 2.2rem;
  place-items: center;
  list-style: none;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  background: var(--color-surface);
  color: var(--color-muted);
  cursor: pointer;
}
.training-actions-menu summary::-webkit-details-marker {
  display: none;
}
.training-actions-menu summary:hover,
.training-actions-menu[open] summary {
  color: var(--color-primary);
  background: var(--color-subtle);
}
.training-actions-popover {
  position: absolute;
  top: calc(100% + 0.35rem);
  right: 0;
  z-index: 4;
  display: grid;
  gap: 0.2rem;
  min-width: max-content;
  padding: 0.35rem;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  background: var(--color-surface);
  box-shadow: 0 8px 24px rgb(0 0 0 / 12%);
}
.training-actions-popover :deep(.p-button) {
  justify-content: flex-start;
}
.training-detail-tabs {
  gap: clamp(1rem, 3vw, 1.85rem);
  margin-bottom: 0;
  border-color: var(--color-border);
}
.training-detail-tabs a {
  padding-inline: 0;
  color: var(--color-muted);
  font-size: 0.8rem;
  font-weight: 600;
}
.training-detail-tabs a.router-link-active:not(.training-tab-active) {
  color: var(--color-muted);
  border-bottom-color: transparent;
}
.training-detail-tabs a.training-tab-active {
  color: var(--color-primary);
  border-bottom-color: currentColor;
}
.compact-heading,
.compact-heading .training-actions-popover {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  justify-items: start;
  gap: 0.4rem;
  overflow-wrap: anywhere;
}
.compact-heading .training-heading-content,
.compact-heading .training-name,
.compact-heading .training-heading-actions {
  display: contents;
}
.compact-heading .training-name small,
.compact-heading .training-name strong,
.compact-heading .training-heading-meta {
  grid-column: 1 / -1;
  order: -1;
}
.compact-heading small {
  color: var(--color-muted);
}
.compact-heading .inspect-activity {
  font-size: 0.9rem;
  font-weight: 600;
  color: var(--color-primary);
}
.inspect-activity:is(:hover, :focus-visible) {
  color: var(--color-rust-text);
  outline-color: currentColor;
}
.compact-heading .training-actions-menu {
  grid-column: 1 / -1;
  width: 100%;
}
.compact-heading .training-actions-popover {
  position: static;
  min-width: 0;
  border: none;
  box-shadow: none;
  padding: 0;
}
@media (max-width: 700px) {
  .training-heading-content {
    display: contents;
  }
  .training-name {
    width: 100%;
  }
  .training-heading-meta {
    flex: 1 1 11rem;
    margin: 0;
  }
  .training-actions-menu summary {
    width: 40px;
    height: 40px;
  }
  .inspect-activity {
    min-height: 40px;
  }
}
</style>
