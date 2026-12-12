<script setup lang="ts">
import StatusGlyph from '../StatusGlyph.vue'
import { computed, useId } from 'vue'
import type { TrainingDiagnosticsSummaryResponse } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  formatDuration,
  formatMetric,
  humanLabel,
  phaseIsTerminal,
} from '../../training-diagnostics'

const props = defineProps<{
  summary?: TrainingDiagnosticsSummaryResponse
  resourcePhase: string
  completedEpochs?: number
  finalSelection: boolean
}>()
const heading = useId()
const phase = computed(() => props.resourcePhase)
const terminal = computed(() => phaseIsTerminal(phase.value))
const selection = computed(() => props.summary?.selection)
const selectionMetric = computed(() =>
  props.summary?.descriptors.find((metric) => metric.key === selection.value?.metricKey),
)
const completed = computed(() => props.completedEpochs)
const limit = computed(() => props.summary?.epochLimit)
const progress = computed(() =>
  completed.value !== undefined && limit.value && completed.value <= limit.value
    ? { value: completed.value, max: limit.value }
    : undefined,
)
const stage = computed(() => {
  if (['Succeeded', 'Completed', 'Ready'].includes(phase.value)) return 'Training completed'
  if (terminal.value) return `Training ${phase.value.toLowerCase()}`
  const diagnosticStage = props.summary?.stage
  const stageName =
    humanLabel(diagnosticStage && diagnosticStage !== 'Terminal' ? diagnosticStage : phase.value) ||
    'Preparing training'
  return props.summary?.epoch ? `${stageName} · epoch ${props.summary.epoch}` : stageName
})
const history = computed(() => {
  switch (props.summary?.availability) {
    case 'Live':
      return 'Recording'
    case 'Sealed':
      return props.summary.incomplete ? 'Saved with gaps' : 'Saved'
    case 'Partial':
      return 'Partial history'
    case 'Pending':
      return 'Waiting for data'
    case 'NotRecorded':
      return terminal.value ? 'Not recorded' : 'Waiting for data'
    case 'Disabled':
      return 'Disabled'
    case 'Unsupported':
      return 'Unsupported'
    case 'Unavailable':
      return 'Unavailable'
    default:
      return undefined
  }
})
const historyDetail = computed(() => {
  switch (props.summary?.availability) {
    case 'Live':
      return props.summary.incomplete ? 'Saved with gaps' : 'Saving observations'
    case 'Sealed':
      return props.summary.incomplete ? 'Available observations were saved' : 'Saved history'
    case 'Partial':
      return 'Committed partial history'
    default:
      return ''
  }
})
</script>

<template>
  <section class="summary" :aria-labelledby="heading">
    <div class="summary-heading">
      <h3 :id="heading">{{ stage }}</h3>
      <span v-if="completed !== undefined" class="muted-text">
        {{ completed }}<template v-if="limit"> of {{ limit }}</template> epochs complete
      </span>
    </div>
    <progress
      v-if="progress"
      :value="progress.value"
      :max="progress.max"
      aria-label="Completed epochs"
    />
    <p v-if="summary?.stopReason" class="muted-text stop-reason">
      {{ humanLabel(summary.stopReason) }}
    </p>
    <dl v-if="summary" class="summary-facts">
      <div v-if="summary.elapsedMs !== undefined">
        <dt>{{ terminal ? 'Duration' : 'Elapsed' }}</dt>
        <dd>{{ formatDuration(summary.elapsedMs) }}</dd>
      </div>
      <div v-if="summary.optimizerStep !== undefined">
        <dt>Optimizer steps</dt>
        <dd>{{ summary.optimizerStep.toLocaleString() }}</dd>
      </div>
      <div v-if="selection">
        <dt>{{ finalSelection ? 'Selected checkpoint' : 'Best checkpoint so far' }}</dt>
        <dd>
          <span v-if="selection.epoch !== undefined">Epoch {{ selection.epoch }}</span>
          <span
            v-if="
              selection.optimizerStep !== undefined &&
              (selection.epoch === undefined || summary.provenance.validationIntervalSteps)
            "
          >
            Step {{ selection.optimizerStep.toLocaleString() }}
          </span>
          <small v-if="selectionMetric && selection.value !== undefined">
            {{ selectionMetric.label || selectionMetric.key }}
            {{ formatMetric(selection.value, selectionMetric.unit) }}
          </small>
        </dd>
      </div>
      <div v-if="history">
        <dt>Diagnostic history</dt>
        <dd>
          <StatusGlyph :value="history" />
          <small v-if="historyDetail">{{ historyDetail }}</small>
        </dd>
      </div>
    </dl>
  </section>
</template>

<style scoped>
.summary {
  display: grid;
  gap: 0.55rem;
  min-width: 0;
  padding: 0.95rem 1.25rem 1.2rem;
  background: var(--color-surface);
  border: 1px solid var(--color-border);
  border-radius: 8px;
}
.summary-heading {
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 0.4rem 1rem;
}
.summary-heading h3 {
  margin: 0;
  font-size: 0.8rem;
}
.summary progress {
  display: block;
  width: 100%;
  height: 5px;
  border: 0;
  border-radius: 5px;
  appearance: none;
  color: var(--color-primary);
  background: var(--color-subtle);
}
.summary progress::-webkit-progress-bar {
  background: var(--color-subtle);
  border-radius: 5px;
}
.summary progress::-webkit-progress-value {
  background: currentColor;
  border-radius: 5px;
}
.summary progress::-moz-progress-bar {
  background: currentColor;
  border-radius: 5px;
}
.summary-facts {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(9.5rem, 100%), 1fr));
  gap: 0.75rem 1.25rem;
  margin: 0.85rem 0 0;
}
.summary-facts > div + div {
  border-left: 1px solid var(--color-border);
  padding-left: 1.25rem;
}
.summary-facts dd {
  margin: 0.3rem 0 0;
  font-size: 1.2rem;
  font-weight: 700;
  overflow-wrap: anywhere;
}
.summary-facts dd small {
  display: block;
  margin-top: 0.35rem;
  font-weight: 400;
}
.muted-text,
.summary-facts dt,
.summary-facts dd small {
  color: var(--color-muted);
  font-size: 0.72rem;
}
.stop-reason {
  margin: 0;
}
@media (max-width: 900px) {
  .summary-facts > div + div {
    border-left: 0;
    padding-left: 0;
  }
}
</style>
