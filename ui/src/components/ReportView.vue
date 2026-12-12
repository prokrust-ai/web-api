<script setup lang="ts">
import RankingDiagnostics from './RankingDiagnostics.vue'
import FieldTree from './FieldTree.vue'
import UiIcon from './UiIcon.vue'
import { Code, ConnectError } from '@connectrpc/connect'
import { ref, computed, onScopeDispose, watch } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import { training, options, errorText } from '../api'
import { array, field, identity, object, text } from '../resources'
import { formatMetric } from '../training-diagnostics'
import type {
  Resource,
  TrainingReportResponse,
  TrainingMetricDescriptor,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  resource: Resource
  kind: 'Model' | 'TrainingRun'
  diagnostics?: boolean
  expectedDigest?: string
  expectedEpoch?: number
  expectedStep?: bigint
  descriptors?: TrainingMetricDescriptor[]
}>()
const report = ref<TrainingReportResponse>(),
  error = ref(''),
  busy = ref(false)
let controller = new AbortController()
const metrics = computed(() => {
  try {
    return object(JSON.parse(report.value?.reportJson || '{}'))
  } catch {
    return {}
  }
})
const splits = computed(() =>
  report.value?.evaluationMode === 'ValidationOnly'
    ? ['train', 'validation']
    : ['train', 'validation', 'test'],
)
const rankings = computed(() =>
  splits.value.flatMap((split) => {
    const diagnostics = object(field(metrics.value, `${split}.taskMetrics.rankingDiagnostics`))
    return typeof diagnostics.k === 'number' ? [{ split, diagnostics }] : []
  }),
)
const metricColumns = [
  { key: 'mae', wire: 'mae', label: 'MAE', unit: '' },
  { key: 'mse', wire: 'mse', label: 'MSE', unit: '' },
  { key: 'microF1', wire: 'micro_f1', label: 'Micro-F1', unit: 'fraction' },
  { key: 'precisionAtK', wire: 'precision_at_k', label: 'Precision@K', unit: 'fraction' },
  { key: 'recallAtK', wire: 'recall_at_k', label: 'Recall@K', unit: 'fraction' },
  { key: 'averagePrecisionAtK', wire: 'map_at_k', label: 'MAP@K', unit: 'fraction' },
  { key: 'ndcgAtK', wire: 'ndcg_at_k', label: 'NDCG@K', unit: 'fraction' },
]
function numeric(path: string) {
  const value = field(metrics.value, path)
  return typeof value === 'number' ? value : undefined
}
function descriptor(key: string) {
  return props.descriptors?.find((metric) => metric.key === `final/validation/${key}`)
}
const columns = computed(() => {
  const loss = descriptor('loss')
  const secondary = descriptor('secondary')
  return [
    { path: 'meanLoss', label: loss?.label || 'Mean loss', unit: loss?.unit || '' },
    ...(!props.diagnostics || secondary
      ? [
          {
            path: 'secondary',
            label: secondary?.label || 'Secondary metric',
            unit: secondary?.unit || '',
          },
        ]
      : []),
    ...metricColumns.flatMap((column) => {
      const path = `taskMetrics.${column.key}`
      const definition = descriptor(column.wire)
      return splits.value.some((split) => numeric(`${split}.${path}`) !== undefined)
        ? [
            {
              path,
              label: definition?.label || column.label,
              unit: definition?.unit || column.unit,
            },
          ]
        : []
    }),
  ]
})
const countLabel = computed(() => descriptor('loss')?.countUnit || 'examples')
const horizons = computed(() =>
  splits.value.flatMap((split) =>
    array(field(metrics.value, `${split}.taskMetrics.perHorizon`)).map((horizon) => ({
      split,
      horizonIndex: field(horizon, 'horizonIndex'),
      mae: field(horizon, 'mae'),
      mse: field(horizon, 'mse'),
      count: field(horizon, 'count'),
    })),
  ),
)
function splitLabel(split: string) {
  return split.charAt(0).toUpperCase() + split.slice(1)
}
function metricValue(path: string, unit: string) {
  return props.diagnostics
    ? formatMetric(numeric(path), unit)
    : text(field(metrics.value, path)) || 'Unavailable'
}
async function load() {
  busy.value = true
  error.value = ''
  const signal = controller.signal
  try {
    const r = await (
      props.kind === 'Model' ? training.getModelReport : training.getTrainingRunReport
    )(identity(props.resource), options(signal))
    if (signal.aborted) return
    const producingUid =
      props.kind === 'TrainingRun'
        ? props.resource.uid
        : text(field(props.resource.spec, 'trainingRunRef.uid'))
    if (producingUid && producingUid !== r.trainingRunUid)
      throw new Error('The evaluation report does not match the producing run.')
    if (props.expectedDigest && props.expectedDigest !== r.reportDigest)
      throw new Error('The evaluation report does not match the selected attempt.')
    const data = JSON.parse(r.reportJson)
    const step = field(data, 'selectedOptimizerStep')
    if (
      (props.expectedEpoch !== undefined && props.expectedEpoch !== field(data, 'selectedEpoch')) ||
      (props.expectedStep !== undefined &&
        step !== undefined &&
        Number(props.expectedStep) !== step)
    )
      throw new Error('The evaluation report does not match the selected checkpoint.')
    report.value = r
  } catch (e) {
    if (!signal.aborted) {
      const code = ConnectError.from(e).code
      if (
        props.diagnostics &&
        [Code.PermissionDenied, Code.Unauthenticated, Code.NotFound].includes(code)
      )
        report.value = undefined
      error.value = errorText(e)
    }
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
watch(
  [
    () => props.resource.uid,
    () => props.expectedDigest,
    () => props.expectedEpoch,
    () => props.expectedStep,
  ],
  () => {
    controller.abort()
    controller = new AbortController()
    report.value = undefined
    void load()
  },
  { immediate: true },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <section class="panel stack report-panel">
    <div class="actions between report-header">
      <h3>{{ diagnostics ? 'Final evaluation' : 'Evaluation report' }}</h3>
      <Button
        label="Reload report"
        text
        severity="secondary"
        size="small"
        :loading="busy"
        @click="load"
      >
        <template #icon><UiIcon name="refresh" /></template>
      </Button>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="busy && !report" class="report-note" role="status">Loading evaluation report…</p>
    <template v-if="report">
      <div class="actions report-summary">
        <p class="report-checkpoint">
          <UiIcon name="check" />
          Selected checkpoint · epoch {{ metrics.selectedEpoch ?? '—'
          }}<template v-if="metrics.selectedOptimizerStep !== undefined">
            · step {{ Number(metrics.selectedOptimizerStep).toLocaleString() }}</template
          >
        </p>
        <p v-if="report.evaluationMode === 'ValidationOnly'" class="report-note">
          {{
            diagnostics
              ? 'Test evaluation not run for this trial.'
              : 'Validation-only selection. Test data was not evaluated.'
          }}
        </p>
        <p v-else-if="!diagnostics" class="report-note">Includes the held-out test split.</p>
      </div>
      <div
        class="table-scroll report-results"
        tabindex="0"
        :aria-label="diagnostics ? 'Final evaluation results' : 'Evaluation results'"
        role="region"
      >
        <table class="preview-table">
          <thead>
            <tr>
              <th scope="col">Split</th>
              <th v-for="column in columns" :key="column.path" scope="col">{{ column.label }}</th>
              <th scope="col">{{ splitLabel(countLabel) }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="split in splits"
              :key="split"
              :class="{ 'report-validation': split === 'validation' }"
            >
              <th scope="row">{{ splitLabel(split) }}</th>
              <td v-for="column in columns" :key="column.path">
                {{ metricValue(`${split}.${column.path}`, column.unit) }}
              </td>
              <td>
                {{
                  numeric(`${split}.count`)?.toLocaleString() ?? metricValue(`${split}.count`, '')
                }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <RankingDiagnostics
        v-for="ranking in rankings"
        :key="ranking.split"
        :split="splitLabel(ranking.split)"
        :diagnostics="ranking.diagnostics"
      />
      <details v-if="horizons.length" class="report-details">
        <summary>Per-horizon results</summary>
        <div
          class="table-scroll report-results"
          tabindex="0"
          aria-label="Evaluation per-horizon results"
          role="region"
        >
          <table class="preview-table">
            <thead>
              <tr>
                <th scope="col">Split</th>
                <th scope="col">Horizon index</th>
                <th scope="col">MAE</th>
                <th scope="col">MSE</th>
                <th scope="col">Observed targets</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="horizon in horizons" :key="`${horizon.split}/${horizon.horizonIndex}`">
                <th scope="row">{{ splitLabel(horizon.split) }}</th>
                <td>{{ horizon.horizonIndex }}</td>
                <td>{{ horizon.mae }}</td>
                <td>{{ horizon.mse }}</td>
                <td>{{ horizon.count }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </details>
      <details v-if="!diagnostics" class="report-details">
        <summary>Verified report and provenance</summary>
        <p class="code">{{ report.reportDigest }}</p>
        <FieldTree :value="metrics" label="Verified evaluation report fields" />
      </details>
    </template>
  </section>
</template>

<style scoped>
.report-panel {
  gap: 0.8rem;
}
.report-header h3,
.report-details .code {
  margin: 0;
}
.report-summary {
  gap: 0.35rem 0.85rem;
}
.report-checkpoint {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  margin: 0;
  padding: 0.25rem 0.55rem;
  border-radius: 5px;
  background: var(--color-success-soft);
  color: var(--color-success);
  font-size: 0.8rem;
  font-weight: 600;
}
.report-results {
  border: 1px solid var(--color-border);
  border-radius: 7px;
}
.report-results :is(th, td) {
  padding: 0.6rem 0.8rem;
  white-space: normal;
  overflow-wrap: normal;
}
.report-results tbody th {
  background: var(--color-surface);
}
.report-results tbody tr:last-child > :is(th, td) {
  border-bottom: 0;
}
.report-results tbody .report-validation > :is(th, td) {
  background: var(--color-info-soft);
}
.report-details[open] summary {
  margin-bottom: 0.65rem;
}
.report-note {
  margin: 0;
  color: var(--color-muted);
  font-size: 0.85rem;
}
</style>
