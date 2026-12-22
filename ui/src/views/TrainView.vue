<script setup lang="ts">
import StudyConstraints from '../components/StudyConstraints.vue'
import { constraintSettings, temporalObjectives, type ConstraintInput } from '../study-constraints'
import ExpertStrengths from '../components/ExpertStrengths.vue'
import { anchorSource } from '../observation-inputs'
import PodPlacement from '../components/PodPlacement.vue'
import { placementFields, usePlacementPolicy } from '../placement'
import { useQueryContext } from '../query-context'
import { protectContextDraft } from '../context-drafts'
import { fieldHelp } from '../field-help'
import FieldHelp from '../components/FieldHelp.vue'

import { ref, reactive, computed, watch, onScopeDispose } from 'vue'
import { useRoute, useRouter, onBeforeRouteLeave, onBeforeRouteUpdate } from 'vue-router'
import { queryResourceLocation, queryListLocation } from '../query-resource-navigation'
import type { JsonObject } from '@bufbuild/protobuf'
import { sourceIntent, validateInputSources, type SourceKind } from '../source-selection'
import InputSourcePicker from '../components/InputSourcePicker.vue'
import {
  readTrainingDraft,
  writeTrainingDraft,
  selectionPin,
  matchesSelectionPin,
} from '../training-draft'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import InputNumber from 'primevue/inputnumber'
import ResourceBudget from '../components/ResourceBudget.vue'
import UtcDateTime from '../components/UtcDateTime.vue'
import SnapshotPreparation from '../components/SnapshotPreparation.vue'
import Dialog from 'primevue/dialog'
import Select from 'primevue/select'
import Message from 'primevue/message'
import ResourcePicker from '../components/ResourcePicker.vue'
import {
  forecastOverrides,
  objectiveLabel,
  supportsRanking,
  validationSettings,
  objectivesForRun,
  linkTrainingSettings,
  expertSettings,
  expertScales,
  mixtureProfile,
  hasStrengths,
  restrictedPopulation,
  samplesPriorLinks,
  type NegativeSampling,
  objectivesForTask,
} from '../training-options'
import { queryHistory, trialStudy } from '../query-history'
import { resourceTitle } from '../resource-title'
import QueryHistoryItems from '../components/QueryHistoryItems.vue'
import ResourceList from '../components/ResourceList.vue'
import QueryCreateButton from '../components/QueryCreateButton.vue'
import ResourceDetail from '../components/ResourceDetail.vue'
import ReviewCreate from '../components/ReviewCreate.vue'
import { session, resourceApi, options, errorText, workspaceDraftScope } from '../api'
import { field, object, ready, text } from '../resources'
import {
  validName,
  defaultResourceBudget,
  validateLicensedResources,
  integers,
  seeds,
  timestamp,
} from '../forms'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute(),
  router = useRouter()
const context = useQueryContext()
let controller = new AbortController()
onScopeDispose(() => controller.abort())
const mode = ref<'TrainingStudy' | 'TrainingRun'>('TrainingStudy'),
  formVisible = ref(route.query.create === '1'),
  selected = ref<Resource>(),
  selectedKind = ref<'TrainingStudy' | 'TrainingRun'>('TrainingStudy')
const query = ref<Resource | undefined>(context?.query.value),
  snapshot = ref<Resource>(),
  review = ref(false),
  spec = ref<JsonObject>({}),
  error = ref(''),
  revision = ref(0)
const f = reactive({
  name: '',
  query: context?.query.value?.name || session.query,
  snapshot: context ? '' : session.snapshot,
  snapshotKind: 'GraphSnapshot' as SourceKind,
  objective: 'ValidationMae',
  constraints: [] as ConstraintInput[],
  checkpoint: 'Automatic',
  validationInterval: '',
  minDelta: '',
  reportRanking: false,
  forecastLength: '',
  lagTimesteps: '',
  yearOverYear: 'Default',
  seeds: '42, 43',
  hiddenDimensions: '32, 64',
  concurrent: 1,
  hidden: 32,
  fanout: '16, 4',
  strategy: 'Last',
  dropout: 0,
  learningRate: 0.001,
  batchSize: 256,
  epochs: 50,
  patience: 5,
  workers: 1,
  train: 70,
  validation: 15,
  test: 15,
  start: '',
  end: '',
  step: '30d',
  anchorMode: 'Schedule',
  eventTable: '',
  entityRelation: '',
  independentTemporal: false,
  independentFamily: 'IndependentTemporalV1',
  historicalLinks: false,
  excludeSeen: false,
  negativeSampling: 'Uniform' as NegativeSampling,
  pairHistory: false,
  useExperts: false,
  compareHistory: true,
  expertProfiles: [mixtureProfile()],
  pairwise: false,
  hardPoolSize: '8',
  trainerPlacement: '',
  materializationPlacement: '',
  resources: defaultResourceBudget(),
})
const { policy } = usePlacementPolicy()
const cudaTrainer = computed(() => Object.hasOwn(object(f.resources.limits), 'nvidia.com/gpu'))
const draftNamespace = session.namespace
const draftScope = workspaceDraftScope() + (context ? `.query.${context.query.value!.uid}` : '')
const restoredDraft = readTrainingDraft(draftNamespace, undefined, draftScope),
  draftNotice = ref(''),
  draftStorageError = ref(false)
let queryRestore = !!restoredDraft?.form.query,
  snapshotRestore = !!restoredDraft?.form.snapshot
const restoredQueryPin = restoredDraft?.queryPin,
  restoredSnapshotPin = restoredDraft?.snapshotPin
if (restoredDraft) {
  for (const [key, value] of Object.entries(restoredDraft.form)) {
    const target = f as Record<string, unknown>
    if (Object.hasOwn(target, key) && typeof value === typeof target[key]) target[key] = value
  }
  mode.value = restoredDraft.mode
  draftNotice.value =
    'Training draft restored. Saved resource identities are re-fetched and checked before use.'
}
function validateRestoredQuery(resource: Resource | undefined) {
  if (!queryRestore || !resource) return
  queryRestore = false
  if (resource.name !== restoredDraft?.form.query) return
  if (!matchesSelectionPin(resource, restoredQueryPin, 'query')) {
    draftNotice.value =
      'Saved query identity or definition changed. Training settings are retained; select and review the current query and snapshot.'
    snapshotRestore = false
    f.query = context?.query.value?.name || ''
    query.value = context?.query.value
    f.snapshot = ''
    snapshot.value = undefined
  }
}
function validateRestoredSnapshot(resource: Resource | undefined) {
  if (!snapshotRestore || !resource) return
  snapshotRestore = false
  if (resource.name !== restoredDraft?.form.snapshot) return
  if (!matchesSelectionPin(resource, restoredSnapshotPin, 'snapshot')) {
    draftNotice.value =
      'Saved graph snapshot was replaced or its definition changed. Training settings are retained; choose the intended current snapshot.'
    f.snapshot = ''
    snapshot.value = undefined
  }
}
let draftPersistenceActive = true
function pauseDraftPersistence() {
  draftPersistenceActive = false
}
function persistDraft() {
  if (!draftPersistenceActive) return
  const queryPin = queryRestore
    ? restoredQueryPin
    : query.value
      ? selectionPin(query.value, 'query')
      : undefined
  const snapshotPin = snapshotRestore
    ? restoredSnapshotPin
    : snapshot.value
      ? selectionPin(snapshot.value, 'snapshot')
      : undefined
  draftStorageError.value = !writeTrainingDraft(
    draftNamespace,
    {
      form: { ...f },
      mode: mode.value,
      queryPin,
      snapshotPin,
    },
    undefined,
    draftScope,
  )
}
window.addEventListener('prokrust-workspace-drafts-cleared', pauseDraftPersistence)
window.addEventListener('pagehide', persistDraft)
onScopeDispose(() => {
  persistDraft()
  window.removeEventListener('prokrust-workspace-drafts-cleared', pauseDraftPersistence)
  window.removeEventListener('pagehide', persistDraft)
})
watch([f, mode, query, snapshot], persistDraft, { deep: true })
watch(snapshot, validateRestoredSnapshot)
const preparationVisible = ref(false)
function usePrepared(resource: Resource) {
  f.snapshotKind = 'SnapshotPreparation'
  snapshot.value = resource
  f.snapshot = resource.name
  preparationVisible.value = false
}
watch(query, () => validateRestoredQuery(query.value), { immediate: true })
watch(formVisible, (visible) => {
  if (visible && controller.signal.aborted) {
    controller = new AbortController()
  }
})
const temporal = computed(() => query.value?.status?.mode === 'Temporal')
const task = computed(() => text(query.value?.status?.task))
const historicalStudy = computed(
  () =>
    mode.value === 'TrainingStudy' &&
    temporal.value &&
    task.value === 'TemporalLinkPrediction' &&
    f.historicalLinks,
)
const temporalObjective = computed(() => temporalObjectives.some((m) => m.key === f.objective))
const checkpoints = computed(() => objectivesForRun(task.value))
const objectives = computed(() =>
  mode.value === 'TrainingStudy'
    ? objectivesForTask(task.value, historicalStudy.value)
    : checkpoints.value,
)
const checkpoint = computed(() => {
  if (mode.value === 'TrainingStudy' && f.checkpoint !== 'Automatic') return f.checkpoint
  if (temporalObjective.value || f.independentTemporal) return 'ValidationNdcgAtK'
  return checkpoints.value.includes(f.objective) ? f.objective : 'ValidationLoss'
})
const rankingSelection = computed(() =>
  ['ValidationNdcgAtK', 'ValidationRecallAtK'].includes(checkpoint.value),
)
const objectiveChoices = (values: string[]) =>
  values.map((value) => ({ value, label: objectiveLabel(value) }))
const mixtureEnabled = computed(() => f.useExperts && f.expertProfiles.some(hasStrengths))
const restricted = computed(() => f.expertProfiles.some(restrictedPopulation))
function enableMixture() {
  f.expertProfiles = f.expertProfiles.map((profile) => ({
    ...mixtureProfile(),
    ...profile,
    ...(f.excludeSeen ? { repeat: 0 } : {}),
  }))
  f.excludeSeen = false
  f.useExperts = true
}
function selectIndependentFamily() {
  if (!f.independentTemporal) return
  f.historicalLinks = true
  f.negativeSampling = 'Uniform'
  f.pairHistory = false
  f.pairwise = false
  f.objective = 'ValidationNdcgAtK'
  f.checkpoint = 'Automatic'
  f.validationInterval = ''
  f.minDelta = ''
  f.compareHistory = false
  enableMixture()
}
const negativeChoices = computed(() => [
  {
    value: 'Uniform',
    label: mixtureEnabled.value
      ? 'Automatic for temporal experts'
      : 'Uniform among unseen candidates',
  },
  ...(!f.excludeSeen && !mixtureEnabled.value
    ? [{ value: 'MixedHard', label: 'Mix in hard negatives' }]
    : []),
  ...(f.historicalLinks
    ? [
        { value: 'UniformEligible', label: 'Uniform among all eligible candidates' },
        ...(!f.excludeSeen && !mixtureEnabled.value
          ? [{ value: 'Stratified', label: 'Balance prior and unseen candidates' }]
          : []),
      ]
    : []),
])
watch(
  [
    () => f.historicalLinks,
    () => f.negativeSampling,
    () => f.pairHistory,
    () => f.excludeSeen,
    () => f.useExperts,
    mixtureEnabled,
  ],
  () => {
    if (!f.historicalLinks) {
      if (samplesPriorLinks(f.negativeSampling)) f.negativeSampling = 'Uniform'
      f.excludeSeen = false
      f.useExperts = false
    }
    if (f.excludeSeen || mixtureEnabled.value) {
      if (f.negativeSampling === 'Stratified') f.negativeSampling = 'UniformEligible'
      if (f.negativeSampling === 'MixedHard') f.negativeSampling = 'Uniform'
    }
    if (!samplesPriorLinks(f.negativeSampling)) f.pairHistory = false
    if (!f.useExperts && !f.excludeSeen && !f.expertProfiles.some(hasStrengths))
      f.expertProfiles = f.expertProfiles.map((profile) => ({ ...mixtureProfile(), ...profile }))
    if (f.useExperts && !mixtureEnabled.value && !f.pairHistory) enableMixture()
  },
  { immediate: true },
)
watch(
  [task, mode, historicalStudy],
  ([current]) => {
    if (!current) return
    if (
      current === 'TemporalLinkPrediction' &&
      f.independentTemporal &&
      mode.value === 'TrainingRun'
    )
      f.objective = 'ValidationNdcgAtK'
    else if (!objectives.value.includes(f.objective))
      f.objective =
        temporalObjective.value && supportsRanking(current)
          ? 'ValidationNdcgAtK'
          : current === 'Regression' && objectives.value.includes('ValidationMae')
            ? 'ValidationMae'
            : 'ValidationLoss'
    if (!checkpoints.value.includes(f.checkpoint)) f.checkpoint = 'Automatic'
    if (!supportsRanking(current)) f.reportRanking = false
    if (current !== 'TemporalLinkPrediction') {
      f.independentTemporal = false
      f.historicalLinks = false
      f.negativeSampling = 'Uniform'
      f.pairHistory = false
      f.pairwise = false
    }
  },
  { immediate: true },
)
async function openRouteRun() {
  controller.abort()
  const current = (controller = new AbortController())
  const uid = route.query.uid
  const name = route.params.resourceName || route.query.run
  const kind = route.params.runType === 'study' ? 'TrainingStudy' : 'TrainingRun'
  selected.value = undefined
  error.value = ''
  review.value = false
  formVisible.value = route.query.create === '1'
  if (typeof name !== 'string') return
  formVisible.value = false
  try {
    const r = await resourceApi[kind].get(
      { namespace: session.namespace, name },
      options(current.signal),
    )
    if (current.signal.aborted) return
    if (uid && r.uid !== uid)
      throw new Error(
        'This training resource was replaced. Select its current identity from the list.',
      )
    if (context) {
      await context.refresh()
      if (current.signal.aborted) return
      if (!context.rows.value[kind]?.some((row) => row.uid === r.uid))
        throw new Error('This training resource is not associated with the selected query.')
    }
    selected.value = r
    selectedKind.value = kind
    if (!route.params.resourceName || !uid) {
      const location = queryResourceLocation(kind, r, context)
      void router.replace({
        ...location,
        query: { ...route.query, run: undefined, ...location.query },
      })
    }
  } catch (e) {
    if (!current.signal.aborted) error.value = errorText(e)
  }
}
watch(
  [() => route.path, () => route.query.run, () => route.query.uid, () => route.query.create],
  openRouteRun,
  { immediate: true },
)
const runDetail = computed(() => Boolean(route.params.resourceName || route.query.run))
const trainingItems = computed(() => queryHistory(context?.rows.value || {})[0].items)
const comparison = computed(() => {
  const run = selected.value
  if (selectedKind.value !== 'TrainingRun' || !run) return
  const { study, studyUid, studyMetric, studyAxis } = route.query
  const parent = trialStudy(run, context?.rows.value.TrainingStudy || [])
  const ref =
    parent ||
    (!context &&
      typeof study === 'string' &&
      typeof studyUid === 'string' && { name: study, uid: studyUid })
  if (!ref || !ref.uid || !ref.name) return
  const target = queryResourceLocation('TrainingStudy', ref, context)
  const restore = ref.name === study && ref.uid === studyUid
  return {
    label: parent ? resourceTitle('TrainingStudy', parent, context?.rows.value) : ref.name,
    location: {
      ...target,
      query: {
        ...target.query,
        ...(restore && typeof studyMetric === 'string' ? { metric: studyMetric } : {}),
        ...(restore && typeof studyAxis === 'string' ? { axis: studyAxis } : {}),
      },
    },
  }
})
function select(r: Resource, k: 'TrainingRun' | 'TrainingStudy') {
  void router.push(queryResourceLocation(k, r, context))
}
function createTraining() {
  void router.push(queryListLocation('runs', context, { create: '1' }))
}
function close() {
  void router.push(queryListLocation('runs', context))
}
function saved(r: Resource) {
  review.value = false
  revision.value++
  void router.replace(queryResourceLocation(mode.value, r, context))
}
async function validateBeforeCreate(reviewed: JsonObject) {
  if (context) {
    const currentQuery = await resourceApi.PredictionQuery.get(
      { namespace: session.namespace, name: f.query },
      options(controller.signal),
    )
    if (
      currentQuery.uid !== context.query.value?.uid ||
      currentQuery.generation !== context.query.value?.generation
    )
      throw new Error('Query changed. Reopen its definition and review training again.')
  }
  await validateInputSources(reviewed, controller.signal)
}
function studyGrid(profileCount: number, seedCount: number) {
  if (f.independentTemporal) return { dimensions: [], trials: seedCount * profileCount }
  const dimensions = [...new Set(integers(f.hiddenDimensions, 'Hidden dimensions', 1, 4096))]
  const trials = new Set([f.hidden, ...dimensions]).size * seedCount * profileCount
  return { dimensions, trials }
}
const trialPreview = computed(() => {
  if (mode.value !== 'TrainingStudy' || !f.useExperts) return
  try {
    const count = expertSettings(task.value, true, f).count
    return studyGrid(count, seeds(f.seeds).length).trials
  } catch {
    // Incomplete inputs are validated on review.
    return undefined
  }
})
function build() {
  try {
    validName(f.name)
    validName(f.query)
    validName(f.snapshot)
    if (
      [f.train, f.validation, f.test].some((v) => v <= 0) ||
      f.train + f.validation + f.test !== 100
    )
      throw new Error('Train, validation, and test percentages must be positive and total 100.')
    const fanout = integers(f.fanout, 'Fanout', 1, 100000)
    if (fanout.length < 1 || fanout.length > 3)
      throw new Error('Use one, two, or three fanout entries (one per layer).')
    const seedList = seeds(f.seeds)
    if (task.value && !objectives.value.includes(f.objective))
      throw new Error('Selection objective is incompatible with the selected query task.')
    const validation = validationSettings(
      task.value,
      checkpoint.value,
      f.validationInterval,
      f.minDelta,
      f.reportRanking,
    )
    const experts = expertSettings(task.value, mode.value === 'TrainingStudy', f)
    if (f.independentTemporal) {
      const gpu = 'nvidia.com/gpu'
      if (cudaTrainer.value || Object.hasOwn(object(f.resources.requests), gpu)) {
        if (f.independentFamily !== 'IndependentTemporalV2')
          throw new Error('Remove the GPU from the training budget to fit V1 experts on CPU.')
        if (!policy.value.cudaTrainerAvailable)
          throw new Error('GPU training requires a CUDA trainer image in the workspace policy.')
        if (
          object(f.resources.requests)[gpu] !== '1' ||
          object(f.resources.limits)[gpu] !== '1' ||
          f.workers !== 1
        )
          throw new Error(
            'V2 GPU training requires one NVIDIA GPU in both requests and limits and one CPU worker.',
          )
        if (experts.template?.discovery === 0 || experts.grid.some((p) => p.discovery === 0))
          throw new Error('Keep Discovery above zero in every GPU training trial.')
      }
      if (
        task.value !== 'TemporalLinkPrediction' ||
        !temporal.value ||
        !f.historicalLinks ||
        !experts.template ||
        !hasStrengths(experts.template) ||
        experts.grid.some((p) => !hasStrengths(p)) ||
        f.pairwise ||
        f.validationInterval ||
        checkpoint.value !== 'ValidationNdcgAtK'
      )
        throw new Error(
          'Independent experts require historical temporal links, explicit strengths and whole-fit NDCG@K validation.',
        )
    }
    const template: JsonObject = {
      queryRef: { name: f.query },
      graphSnapshotSource: sourceIntent(f.snapshotKind, f.snapshot, snapshot.value),
      split: {
        type: temporal.value ? 'TemporalRatio' : 'HashRatio',
        train: f.train / 100,
        validation: f.validation / 100,
        test: f.test / 100,
      },
      model: {
        family: f.independentTemporal ? f.independentFamily : 'HeteroCountTimeV2',
        hiddenDimension: f.hidden,
        layers: fanout.length,
        fanout,
        temporalStrategy: f.strategy,
        ...(temporal.value && task.value === 'TemporalLinkPrediction' && f.historicalLinks
          ? { relationVisibility: { targetRelation: 'HistoricalOnly' } }
          : {}),
        ...linkTrainingSettings(task.value, f, checkpoint.value, experts.template),
        ...validation,
        dropout: f.dropout,
        learningRate: f.learningRate,
        batchSize: f.batchSize,
        maxEpochs: f.epochs,
        earlyStoppingPatience: f.patience,
      },
      cpuWorkers: f.workers,
      ...placementFields('trainer', f.trainerPlacement, 'placementTemplateRef', cudaTrainer.value),
      ...placementFields(
        'materialization',
        f.materializationPlacement,
        'materializationPlacementTemplateRef',
      ),
      resources: validateLicensedResources(f.resources),
    }
    const forecast = forecastOverrides(task.value, f.forecastLength, f.lagTimesteps, f.yearOverYear)
    if (forecast) template.forecast = forecast
    if (temporal.value) {
      timestamp(f.start, 'Anchor start')
      timestamp(f.end, 'Anchor end')
      if (Date.parse(f.start) >= Date.parse(f.end))
        throw new Error('Anchor start must precede anchor end.')
      template.anchors = { start: f.start, end: f.end, ...anchorSource(f) }
    }
    if (mode.value === 'TrainingStudy') {
      const { dimensions, trials } = studyGrid(experts.count, seedList.length)
      if (trials > 16 || f.concurrent < 1 || f.concurrent > trials)
        throw new Error(
          'A study supports at most 16 total trials; concurrency must be between 1 and the trial count.',
        )
      spec.value = {
        template,
        objective: f.objective,
        ...(historicalStudy.value ? constraintSettings(f.constraints) : {}),
        seeds: seedList,
        grid: {
          ...(dimensions.length ? { hiddenDimensions: dimensions } : {}),
          ...(experts.grid.length ? { expertPlans: experts.grid } : {}),
        },
        maxTrials: trials,
        maxConcurrentTrials: f.concurrent,
      }
    } else {
      if (seedList.length !== 1) throw new Error('A single training run needs exactly one seed.')
      spec.value = { ...template, seed: seedList[0]!, evaluationMode: 'Full' }
    }
    session.query = f.query
    session.snapshot = f.snapshot
    error.value = ''
    review.value = true
  } catch (e) {
    error.value = (e as Error).message
  }
}
const hasDraft = () => formVisible.value && (draftStorageError.value || review.value)
protectContextDraft(hasDraft)
const confirmLeave = () =>
  !hasDraft() || window.confirm('Leave training? Unsaved changes will be lost.')
onBeforeRouteLeave(confirmLeave)
onBeforeRouteUpdate((to) => {
  // The query parent owns cross-query draft confirmation.
  if (
    context &&
    (to.params.queryName !== route.params.queryName || to.query.queryUid !== route.query.queryUid)
  )
    return true
  return confirmLeave()
})
</script>
<template>
  <QueryCreateButton
    v-if="context && !formVisible"
    label="New training"
    :disabled="!ready(context.query.value)"
    @click="createTraining"
  />
  <div v-if="!runDetail" class="page-heading">
    <div>
      <h1 v-if="!context">Train, compare, understand</h1>
      <h2 v-else>{{ formVisible ? 'New training' : 'Training' }}</h2>
    </div>
    <Button v-if="!context && !formVisible" label="New training" @click="createTraining" />
  </div>
  <Message v-if="error && !formVisible" severity="error">{{ error }}</Message>
  <Teleport v-if="comparison" to="#query-result-actions" :disabled="!context?.compact.value">
    <RouterLink class="back-link" :to="comparison.location"
      >{{ context?.compact.value ? '' : '← ' }}All trials in {{ comparison.label }}</RouterLink
    >
  </Teleport>
  <RouterLink
    v-else-if="runDetail && !context"
    :to="queryListLocation('runs', context)"
    class="back-link"
    >← Runs</RouterLink
  >
  <p v-if="runDetail && !error && !selected" role="status">Opening training…</p>
  <div :class="formVisible && !context ? 'two-col' : 'stack'">
    <div v-if="formVisible || selected" class="stack">
      <form v-if="formVisible" class="panel stack" @submit.prevent="build">
        <Message v-if="draftNotice" severity="info">{{ draftNotice }}</Message><Message
          v-if="draftStorageError"
          severity="warn"
          >This browser cannot save the training draft for reload. Current inputs remain available
          in this view.</Message
        >
        <div class="section-tabs">
          <Button
            label="Validation study"
            :outlined="mode !== 'TrainingStudy'"
            :aria-pressed="mode === 'TrainingStudy'"
            @click="
              () => {
                mode = 'TrainingStudy'
                f.seeds = '42, 43'
              }
            "
          /><Button
            label="Single run"
            :outlined="mode !== 'TrainingRun'"
            :aria-pressed="mode === 'TrainingRun'"
            @click="
              () => {
                mode = 'TrainingRun'
                f.seeds = '42'
              }
            "
          />
        </div>
        <div class="field">
          <label for="training-name"
            ><span
              >{{ mode === 'TrainingStudy' ? 'Study' : 'Run' }} name<FieldHelp
                :label="mode === 'TrainingStudy' ? 'Study name' : 'Run name'"
                :text="
                  fieldHelp(mode === 'TrainingStudy' ? 'Study name' : 'Run name')
                " /></span></label
          ><InputText
            :aria-label="mode === 'TrainingStudy' ? 'Study name' : 'Run name'"
            id="training-name"
            v-model="f.name"
            placeholder="revenue-search"
            required
          />
        </div>
        <div v-if="context" class="field">
          <span class="muted">Query</span
          ><strong>{{
            context.query.value && resourceTitle('PredictionQuery', context.query.value)
          }}</strong>
        </div>
        <ResourcePicker
          v-else
          id="training-query"
          v-model="f.query"
          kind="PredictionQuery"
          label="Query"
          @selected="query = $event"
        />
        <InputSourcePicker
          id="training-snapshot"
          v-model="f.snapshot"
          v-model:kind="f.snapshotKind"
          :kinds="['GraphSnapshot', 'SnapshotPreparation']"
          label="Training graph input"
          @selected="snapshot = $event"
        />
        <Button label="Prepare training data" @click="preparationVisible = true" />
        <div class="form-grid">
          <div class="field">
            <label for="objective"
              ><span
                >Selection objective<FieldHelp
                  :label="'Selection objective'"
                  :text="fieldHelp('Selection objective')" /></span></label
            ><Select
              input-id="objective"
              aria-label="Selection objective"
              v-model="f.objective"
              :disabled="f.independentTemporal && mode !== 'TrainingStudy'"
              :options="objectiveChoices(objectives)"
              option-label="label"
              option-value="value"
            />
            <small v-if="supportsRanking(task)" class="muted"
              >K comes from the query’s TOP value. NDCG rewards earlier hits. Recall measures how
              many relevant items appear.</small
            >
            <small
              v-if="mode === 'TrainingStudy' && task === 'TemporalLinkPrediction'"
              class="muted"
            >
              <template v-if="historicalStudy">
                Repeat targets have a link at the cutoff. Discovery targets have none. Recall
                measures hits among relevant targets, precision among recommendations, and share
                measures the fraction of recommendations in each group. Repeat, discovery and
                personal frequency comparisons require RANK TOP K with no filter inside the target
                aggregate.
                <template v-if="temporalObjective"
                  >Automatic checkpoint selection uses NDCG@K.</template
                >
              </template>
              <template v-else
                >Include historical links below to compare repeat and discovery metrics and set
                study constraints.</template
              >
            </small>
          </div>
          <div class="field">
            <label for="seeds"
              ><span
                >{{ mode === 'TrainingStudy' ? 'Matched seeds' : 'Seed'
                }}<FieldHelp
                  :label="mode === 'TrainingStudy' ? 'Matched seeds' : 'Seed'"
                  :text="
                    fieldHelp(mode === 'TrainingStudy' ? 'Matched seeds' : 'Seed')
                  " /></span></label
            ><InputText
              :aria-label="mode === 'TrainingStudy' ? 'Matched seeds' : 'Seed'"
              id="seeds"
              v-model="f.seeds"
              required
            />
          </div>
          <template v-if="mode === 'TrainingStudy'"
            ><div v-if="!f.independentTemporal" class="field">
              <label for="dimensions"
                ><span
                  >Candidate hidden dimensions<FieldHelp
                    :label="'Candidate hidden dimensions'"
                    :text="fieldHelp('Candidate hidden dimensions')" /></span></label
              ><InputText
                :aria-label="'Candidate hidden dimensions'"
                id="dimensions"
                v-model="f.hiddenDimensions"
                required
              />
            </div>
            <div class="field">
              <label for="concurrent"
                ><span
                  >Concurrent trials<FieldHelp
                    :label="'Concurrent trials'"
                    :text="fieldHelp('Concurrent trials')" /></span></label
              ><InputNumber
                :aria-label="'Concurrent trials'"
                input-id="concurrent"
                v-model="f.concurrent"
                :min="1"
                :max="16"
                :use-grouping="false"
              /></div
          ></template>
        </div>
        <section v-if="task === 'Forecast'" class="stack">
          <h3>Forecast settings</h3>
          <p class="muted">Leave a setting at its default to use the query and engine defaults.</p>
          <div class="form-grid">
            <div class="field">
              <label for="forecast-length">Forecast length (optional)</label>
              <InputText
                id="forecast-length"
                v-model="f.forecastLength"
                inputmode="numeric"
                placeholder="Query default"
              />
            </div>
            <div class="field">
              <label for="lag-timesteps">Lag timesteps (optional)</label>
              <InputText
                id="lag-timesteps"
                v-model="f.lagTimesteps"
                inputmode="numeric"
                placeholder="Query default"
              />
            </div>
            <div class="field">
              <label for="year-over-year">Year-over-year inputs</label>
              <Select
                input-id="year-over-year"
                aria-label="Year-over-year inputs"
                v-model="f.yearOverYear"
                :options="['Default', 'Enabled', 'Disabled']"
              />
            </div>
          </div>
        </section>
        <Message severity="info">{{
          mode === 'TrainingStudy'
            ? 'Candidates use matched seeds and validation scores. Test data stays withheld; the winner is not deployed automatically.'
            : 'A single run evaluates train, validation, and held-out test splits.'
        }}</Message>
        <h3>Data split (%)</h3>
        <div class="form-grid">
          <div v-for="split in ['train', 'validation', 'test'] as const" :key="split" class="field">
            <label :for="'split-' + split"
              ><span>{{ split }}<FieldHelp :label="split" :text="fieldHelp(split)" /></span></label
            ><InputNumber
              :aria-label="split"
              :input-id="'split-' + split"
              v-model="f[split]"
              :min="1"
              :max="98"
            />
          </div>
        </div>
        <div v-if="temporal" class="form-grid">
          <div class="field">
            <label for="anchor-start"
              ><span
                >Anchor start (UTC)<FieldHelp
                  :label="'Anchor start (UTC)'"
                  :text="fieldHelp('Anchor start (UTC)')" /></span></label
            ><UtcDateTime id="anchor-start" v-model="f.start" label="Anchor start (UTC)" required />
          </div>
          <div class="field">
            <label for="anchor-end"
              ><span
                >Anchor end (UTC)<FieldHelp
                  :label="'Anchor end (UTC)'"
                  :text="fieldHelp('Anchor end (UTC)')" /></span></label
            ><UtcDateTime id="anchor-end" v-model="f.end" label="Anchor end (UTC)" required />
          </div>
          <div class="field">
            <label for="anchor-source">Anchor source</label>
            <Select
              input-id="anchor-source"
              aria-label="Anchor source"
              v-model="f.anchorMode"
              :options="['Schedule', 'Event']"
            />
          </div>
          <div v-if="f.anchorMode === 'Schedule'" class="field">
            <label for="anchor-step"
              ><span
                >Anchor step<FieldHelp
                  :label="'Anchor step'"
                  :text="fieldHelp('Anchor step')" /></span></label
            ><InputText
              :aria-label="'Anchor step'"
              id="anchor-step"
              v-model="f.step"
              placeholder="30d"
              required
            />
          </div>
          <template v-else>
            <div class="field">
              <label for="anchor-table">Event table alias</label>
              <InputText
                id="anchor-table"
                v-model="f.eventTable"
                placeholder="orders"
                required
                maxlength="63"
              />
              <small class="muted"
                >Use the graph alias for the table that records each event time.</small
              >
            </div>
            <div class="field">
              <label for="anchor-relation">Entity relation</label>
              <InputText
                id="anchor-relation"
                v-model="f.entityRelation"
                placeholder="orders-user_id-users"
                required
                maxlength="63"
              />
              <small class="muted"
                >Choose the forward relation from this table to the query entity. Equal times for
                one entity produce one observation.</small
              >
            </div>
          </template>
          <div v-if="task === 'TemporalLinkPrediction'" class="field wide">
            <label for="independent-temporal">
              <input
                id="independent-temporal"
                type="checkbox"
                v-model="f.independentTemporal"
                @change="selectIndependentFamily"
              />
              Fit independent temporal experts
            </label>
            <small class="muted">
              Fit repeat, discovery and seasonality from historical links. Both versions evaluate
              NDCG@K after fitting.
            </small>
            <template v-if="f.independentTemporal">
              <label for="independent-family">Discovery model</label>
              <Select
                input-id="independent-family"
                aria-label="Discovery model"
                v-model="f.independentFamily"
                :options="[
                  { value: 'IndependentTemporalV1', label: 'IndependentTemporalV1 · Dense' },
                  { value: 'IndependentTemporalV2', label: 'IndependentTemporalV2 · Factorized' },
                ]"
                option-label="label"
                option-value="value"
              />
              <small v-if="f.independentFamily === 'IndependentTemporalV2'" class="muted">
                V2 scores every eligible destination on CPU by default. Use the training graph
                snapshot for predictions.
                <template v-if="policy.cudaTrainerAvailable">
                  To train on CUDA, add one NVIDIA GPU, use one CPU worker and keep Discovery above
                  zero.
                </template>
                <template v-else
                  >GPU training requires a CUDA trainer image in the workspace policy.</template
                >
              </small>
              <small v-else class="muted">
                V1 uses a dense destination matrix. Memory grows with the square of the number of
                destinations.
              </small>
            </template>
            <label for="historical-links"
              ><input
                id="historical-links"
                v-model="f.historicalLinks"
                :disabled="f.independentTemporal"
                type="checkbox"
              />
              Include historical links on the target relation
            </label>
            <small class="muted"
              >Use only links known by the observation time. Requires a strictly future target
              window. Leave off to mask the entire relation.</small
            >
          </div>
          <StudyConstraints v-if="historicalStudy" v-model="f.constraints" />
        </div>
        <details>
          <summary>Model settings and compute budget</summary>
          <div class="form-grid">
            <div v-if="!f.independentTemporal" class="field">
              <label for="fanout"
                ><span
                  >Fanout per layer<FieldHelp
                    :label="'Fanout per layer'"
                    :text="fieldHelp('Fanout per layer')" /></span></label
              ><InputText :aria-label="'Fanout per layer'" id="fanout" v-model="f.fanout" />
            </div>
            <div v-if="!f.independentTemporal" class="field">
              <label for="strategy"
                ><span
                  >Temporal sampling<FieldHelp
                    :label="'Temporal sampling'"
                    :text="fieldHelp('Temporal sampling')" /></span></label
              ><Select
                input-id="strategy"
                aria-label="Temporal sampling"
                v-model="f.strategy"
                :options="['Last', 'Uniform']"
              />
            </div>
            <template v-if="task === 'TemporalLinkPrediction'">
              <div class="field">
                <label for="pairwise">
                  <input
                    id="pairwise"
                    v-model="f.pairwise"
                    :disabled="f.independentTemporal"
                    type="checkbox"
                  />
                  Add pairwise ranking loss
                </label>
                <small class="muted"
                  >Compare positive and negative candidates alongside binary cross-entropy. Select
                  NDCG@K or Recall@K for checkpoints.</small
                >
              </div>
              <div class="field">
                <label for="negative-sampling">Negative sampling</label>
                <Select
                  input-id="negative-sampling"
                  aria-label="Negative sampling"
                  v-model="f.negativeSampling"
                  :disabled="f.independentTemporal"
                  :options="negativeChoices"
                  option-label="label"
                  option-value="value"
                />
                <small v-if="f.negativeSampling === 'MixedHard'" class="muted">
                  After warmup, use the previous checkpoint to select about half the negatives on
                  rows with positive links. Empty rows keep uniform sampling.
                </small>
                <small v-else-if="!f.historicalLinks" class="muted">
                  Include historical links above to sample candidates that previously linked to this
                  entity.
                </small>
                <small v-else-if="samplesPriorLinks(f.negativeSampling)" class="muted">
                  Use a fully observed future window where links can recur. Candidates in that
                  window are never negatives.
                </small>
              </div>
              <div v-if="samplesPriorLinks(f.negativeSampling)" class="field">
                <label for="pair-history">
                  <input id="pair-history" v-model="f.pairHistory" type="checkbox" />
                  Use pair frequency and recency
                </label>
                <small class="muted"
                  >Learn from how often and how recently each pair was linked by the observation
                  time.</small
                >
              </div>
              <div v-if="f.historicalLinks" class="field">
                <label v-if="!f.excludeSeen">
                  <input v-model="f.useExperts" :disabled="f.independentTemporal" type="checkbox" />
                  Use temporal link experts
                </label>
                <small v-if="f.excludeSeen || (f.useExperts && !mixtureEnabled)" class="muted">
                  This draft uses the earlier
                  {{ f.excludeSeen ? 'first-time links filter' : 'pair expert model' }}. Keep the
                  current settings or switch to the three-expert model.
                  <Button type="button" label="Switch to three experts" @click="enableMixture" />
                </small>
                <small v-else class="muted"
                  >Learn from repeat links, first-time links and recurring patterns in time.</small
                >
              </div>
              <section
                v-if="f.historicalLinks && f.useExperts"
                class="stack"
                style="grid-column: 1 / -1"
              >
                <h3>Temporal link experts</h3>
                <p v-if="mixtureEnabled" class="muted">
                  Repeat and Discovery adjust the odds between groups. Equal positive values keep
                  the learned balance. Zero excludes that group from training, evaluation and
                  prediction. Keep at least one group enabled and use the same eligible groups in
                  every study profile.
                </p>
                <label v-if="mode === 'TrainingStudy' && !restricted && !f.independentTemporal">
                  <input v-model="f.compareHistory" type="checkbox" /> Include a trial without
                  experts for each model and seed
                </label>
                <small v-else-if="mode === 'TrainingStudy' && f.independentTemporal" class="muted">
                  The first expert profile is the baseline. Add profiles to compare strengths.
                </small>
                <small v-else-if="mode === 'TrainingStudy'" class="muted"
                  >The first profile is the baseline because a trial without experts would rank
                  different links.</small
                >
                <fieldset
                  v-for="(profile, index) in mode === 'TrainingStudy'
                    ? f.expertProfiles
                    : f.expertProfiles.slice(0, 1)"
                  :key="index"
                  class="stack"
                >
                  <legend>Expert profile {{ index + 1 }}</legend>
                  <ExpertStrengths
                    v-if="hasStrengths(profile)"
                    :values="profile"
                    @change="Object.assign(profile, $event)"
                  />
                  <details v-if="!f.independentTemporal" :open="!hasStrengths(profile)">
                    <summary>Advanced feature scales</summary>
                    <p class="muted">
                      These integer scales adjust learned features. A value of 1000 leaves a feature
                      unchanged. Setting a weight to zero leaves the shared graph score and
                      eligibility intact. Recency scale is relative to the query horizon.
                    </p>
                    <div class="form-grid">
                      <div v-for="(label, key) in expertScales" :key="key" class="field">
                        <label :for="`expert-${index}-${key}`">{{ label }}</label>
                        <InputNumber
                          v-model="profile[key]"
                          :input-id="`expert-${index}-${key}`"
                          :aria-label="label"
                          :min="key === 'recencyScale' ? 1 : 0"
                          :max="4000"
                          :use-grouping="false"
                        />
                      </div>
                    </div>
                  </details>
                  <Button
                    v-if="mode === 'TrainingStudy' && f.expertProfiles.length > 1"
                    type="button"
                    severity="secondary"
                    size="small"
                    label="Remove profile"
                    @click="f.expertProfiles.splice(index, 1)"
                  />
                </fieldset>
                <Button
                  v-if="mode === 'TrainingStudy'"
                  type="button"
                  severity="secondary"
                  label="Add expert profile"
                  :disabled="f.expertProfiles.length >= 16"
                  @click="f.expertProfiles.push({ ...f.expertProfiles[0]! })"
                />
                <p v-if="trialPreview !== undefined" aria-live="polite">
                  {{ trialPreview }} of 16 trials across distinct
                  {{ f.independentTemporal ? 'profiles and seeds' : 'profiles, widths and seeds' }}.
                  <strong v-if="trialPreview > 16"
                    >Reduce the grid or seed count before review.</strong
                  >
                </p>
              </section>
              <div v-if="f.negativeSampling === 'MixedHard'" class="field">
                <label for="hard-pool">Hard negative pool size</label>
                <InputText id="hard-pool" v-model="f.hardPoolSize" inputmode="numeric" />
                <small class="muted"
                  >Score 2 to 32 candidates for each hard negative. Larger pools cost more.</small
                >
              </div>
            </template>
            <div
              v-for="(label, key) in {
                hidden: 'Hidden dimension',
                dropout: 'Dropout',
                learningRate: 'Learning rate',
                batchSize: 'Batch size',
                epochs: 'Maximum epochs',
                patience: 'Early stopping patience',
                workers: 'CPU workers',
              }"
              :key="key"
              v-show="!f.independentTemporal || key === 'workers'"
              class="field"
            >
              <label :for="key"
                ><span
                  >{{ label }}<FieldHelp :label="label" :text="fieldHelp(label)" /></span></label
              ><InputNumber
                :aria-label="label"
                :input-id="key"
                v-model="f[key]"
                :min="key === 'dropout' ? 0 : key === 'learningRate' ? 0.000001 : 1"
                :max="
                  key === 'dropout'
                    ? 0.99
                    : key === 'learningRate'
                      ? 1
                      : key === 'workers'
                        ? 64
                        : 100000
                "
                :max-fraction-digits="6"
                :use-grouping="false"
              />
            </div>
            <div
              v-if="mode === 'TrainingStudy' && checkpoints.length > 1 && !f.independentTemporal"
              class="field"
            >
              <label for="checkpoint">Checkpoint metric</label>
              <Select
                input-id="checkpoint"
                aria-label="Checkpoint metric"
                v-model="f.checkpoint"
                :options="objectiveChoices(['Automatic', ...checkpoints])"
                option-label="label"
                option-value="value"
              />
              <small class="muted"
                >Automatic follows the study objective when supported and uses loss
                otherwise.</small
              >
            </div>
            <div v-if="!f.independentTemporal" class="field">
              <label for="validation-interval">Validation interval in steps</label>
              <InputText
                id="validation-interval"
                v-model="f.validationInterval"
                inputmode="numeric"
                placeholder="Epoch end only"
              />
              <small class="muted"
                >Also validate every N optimizer steps. Each check counts toward patience.</small
              >
            </div>
            <div v-if="!f.independentTemporal" class="field">
              <label for="validation-delta">Minimum improvement</label>
              <InputText
                id="validation-delta"
                v-model="f.minDelta"
                :placeholder="rankingSelection ? 'Default 0' : 'Default 0.000001'"
              />
              <small class="muted"
                >The score must improve by more than this amount.
                <template v-if="rankingSelection">Use a fraction for ranking scores.</template>
                <template v-else-if="task === 'Regression' || task === 'Forecast'"
                  >Validation uses standardized targets.</template
                ></small
              >
            </div>
            <div v-if="supportsRanking(task)" class="field wide">
              <label for="ranking-report">
                <input
                  id="ranking-report"
                  type="checkbox"
                  :checked="f.reportRanking || rankingSelection"
                  :disabled="rankingSelection"
                  @change="f.reportRanking = ($event.target as HTMLInputElement).checked"
                />
                Report NDCG@K and Recall@K at every validation
              </label>
              <small class="muted"
                >Each check ranks all eligible candidates. Ranking-based checkpoint selection
                requires this evaluation.</small
              >
            </div>
            <div class="field wide">
              <ResourceBudget
                :training-gpu="
                  !f.independentTemporal ||
                  cudaTrainer ||
                  (f.independentFamily === 'IndependentTemporalV2' && !!policy.cudaTrainerAvailable)
                "
                licensed
                v-model="f.resources"
                label="Training resource budget"
              /><small class="muted"
                >Defaults are a starting budget, not a capacity estimate. Cluster policy may reject
                them.</small
              >
              <PodPlacement v-model="f.trainerPlacement" role="trainer" :cuda="cudaTrainer" />
              <PodPlacement v-model="f.materializationPlacement" role="materialization" />
            </div>
          </div>
        </details>
        <Message v-if="error" severity="error" role="alert">{{ error }}</Message><Button
          type="submit"
          label="Review training →"
        />
      </form>
      <ResourceDetail
        v-if="selected"
        :key="selected.uid"
        :kind="selectedKind"
        :resource="selected"
        :result-navigation="runDetail"
        @updated="selected = $event"
        @close="close"
      />
    </div>
    <section
      v-if="context && !runDetail && !formVisible"
      class="panel"
      aria-label="Training history"
    >
      <QueryHistoryItems :items="trainingItems" />
      <p v-if="!trainingItems.length" role="status" class="muted">
        {{ context.loading.value ? 'Loading training…' : 'No runs or studies for this query yet.' }}
      </p>
    </section>
    <aside v-if="!context && !runDetail" class="stack">
      <ResourceList
        kind="TrainingStudy"
        title="Studies"
        :revision="revision"
        @select="select($event, 'TrainingStudy')"
      /><ResourceList
        kind="TrainingRun"
        title="Training runs"
        :revision="revision"
        @select="select($event, 'TrainingRun')"
      />
    </aside>
  </div>
  <Dialog
    v-model:visible="preparationVisible"
    modal
    header="Prepare training data"
    class="review-workspace"
    ><SnapshotPreparation
      v-if="preparationVisible"
      :graph-name="text(field(query?.spec, 'graphRef.name'))"
      @created="usePrepared"
  /></Dialog>
  <ReviewCreate
    v-model="review"
    :kind="mode"
    :name="f.name"
    :spec="spec"
    :validate-before-create="validateBeforeCreate"
    @saved="saved"
  />
</template>
