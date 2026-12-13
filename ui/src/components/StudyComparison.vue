<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { useQueryContext } from '../query-context'
import { studyTrialLocation, studyModelLocation } from '../query-resource-navigation'
import { field, text } from '../resources'
import { chartBounds, studySelection, type StudyTrial } from '../study-comparison'
import { useStudyComparison } from '../use-study-comparison'
import { formatMetric, metricGroup } from '../training-diagnostics'
import TrainingMetricChart from './diagnostics/TrainingMetricChart.vue'
import UiIcon from './UiIcon.vue'

const props = defineProps<{ study: Resource }>()
const route = useRoute()
const router = useRouter()
const context = useQueryContext()
const study = computed(() => props.study)
const selection = computed(() => studySelection(study.value))
const trials = computed(() => selection.value.trials)
const { metrics, metric, axis, axes, rows, refresh, busy } = useStudyComparison(study, trials)
const objectiveLabel = computed(() => {
  const label =
    selection.value.objective?.label ?? text(props.study.spec?.objective).replace(/^Validation/, '')
  if (!label.endsWith('@K')) return label
  const key = label === 'NDCG@K' ? 'validation/ndcg_at_k' : 'validation/recall_at_k'
  const k = metrics.value.find((item) => item.key === key)?.parameters.k
  return k ? label.replace('@K', '@' + k) : label
})
function choose(key: string, event: Event) {
  const value = (event.target as HTMLSelectElement).value
  void router.push({ path: route.path, query: { ...route.query, [key]: value } })
}
function metricLabel(item: (typeof metrics.value)[number]) {
  const split = metricGroup(item) === 'validation' ? 'Validation' : 'Training'
  const label = item.label || item.key
  return label.toLowerCase().startsWith(split.toLowerCase()) ? label : split + ' · ' + label
}
const colors = ['--color-info', '--color-rust', '--color-primary']
const lines = computed(() =>
  rows.value.map((row, index) => {
    const seed = selection.value.seeds.indexOf(row.trial.seed)
    const byCandidate = selection.value.seeds.length === 2
    const order = byCandidate ? (row.trial.candidate ?? index) : index
    const dashed = byCandidate ? seed === 1 : index >= colors.length
    return {
      ...row,
      label: row.trial.label,
      color: colors[order % colors.length]!,
      dash: dashed ? [6, 4] : [],
    }
  }),
)
const plotted = computed(() => lines.value.filter((item) => item.plotted))
const bounds = computed(() => chartBounds(plotted.value, axis.value || 'epoch'))
const groups = computed(() =>
  plotted.value.length > 6
    ? plotted.value.map((item) => [item])
    : plotted.value.length
      ? [plotted.value]
      : [],
)

// Report parameters from the pinned run rather than deriving a grid position
// from the generated name. Outside a query workspace these rows may be absent.
function settings(trial: StudyTrial) {
  const run = context?.rows.value.TrainingRun?.find(
    (r) => r.uid === trial.run?.uid && r.name === trial.run?.name,
  )
  if (!run) return ''
  return [
    ['learningRates', 'learningRate', 'Learning rate'],
    ['hiddenDimensions', 'hiddenDimension', 'Width'],
    ['dropouts', 'dropout', 'Dropout'],
    ['batchSizes', 'batchSize', 'Batch'],
    ['maxEpochs', 'maxEpochs', 'Epochs'],
    ['validationMetrics', 'validationMetric', 'Checkpoint'],
  ]
    .flatMap(([key, path, label]) => {
      const value = field(run.spec, 'model.' + path)
      return field(props.study.spec, 'grid.' + key) && value !== undefined
        ? [label + ' ' + text(value)]
        : []
    })
    .join(' · ')
}
const ranked = computed(() =>
  selection.value.candidates.map((group) => ({
    ...group,
    settings: settings(group.trials[0]!),
    members: group.trials.map((trial) => lines.value.find((line) => line.trial === trial)!),
  })),
)
</script>

<template>
  <div class="study-comparison" :class="{ crowded: trials.length > 6 }">
    <section aria-label="Trial curves" class="trial-curves" v-if="trials.length">
      <div class="study-tools">
        <label v-if="metrics.length">
          Chart metric
          <select aria-label="Chart metric" :value="metric?.key" @change="choose('metric', $event)">
            <option v-for="item in metrics" :key="item.key" :value="item.key">
              {{ metricLabel(item) }}
            </option>
          </select>
        </label>
        <label v-if="axes.length">
          X axis
          <select aria-label="X axis" :value="axis" @change="choose('axis', $event)">
            <option v-for="item in axes" :key="item.value" :value="item.value">
              {{ item.label }}
            </option>
          </select>
        </label>
        <button type="button" :disabled="busy" @click="refresh" aria-label="Refresh trial curves">
          <UiIcon name="refresh" :size="14" /> Refresh
        </button>
      </div>
      <div
        v-if="metric && axis && groups.length"
        class="study-plots"
        :class="{ multiple: groups.length > 1 }"
      >
        <div v-for="group in groups" :key="group[0]!.trial.id" class="study-plot">
          <RouterLink
            v-if="groups.length > 1 && group[0]!.trial.run"
            :to="studyTrialLocation(group[0]!.trial.run, route, context)"
          >
            {{ group[0]!.label }} <UiIcon name="arrow" :size="14" />
          </RouterLink>
          <TrainingMetricChart
            :metric="metric"
            :axis="axis"
            :comparison="group"
            :points="group[0]!.points"
            :gaps="group[0]!.gaps"
            v-bind="bounds"
          />
        </div>
      </div>
      <p role="status" class="study-caption">
        <template v-if="busy && !plotted.length">Loading trial histories…</template>
        <template v-else-if="!plotted.length"
          >No comparable curves available for this selection.</template
        >
        <template v-else
          >{{ plotted.length }} of {{ trials.length }} trials plotted{{
            groups.length > 1 ? ' on shared scales' : ''
          }}. Gaps indicate missing observations.</template
        >
      </p>
    </section>
    <section aria-label="Study selection">
      <div class="study-heading">
        <div>
          <h3>Selection by mean validation {{ objectiveLabel }}</h3>
          <p class="study-caption">
            <template v-if="selection.objective"
              >{{ selection.objective.maximize ? 'Higher' : 'Lower' }} is better. </template
            >Only candidates that succeed on all declared seeds qualify.
          </p>
        </div>
        <RouterLink
          v-if="selection.model"
          :to="studyModelLocation(selection.model, route, context)"
        >
          Selected model <UiIcon name="arrow" :size="15" />
        </RouterLink>
      </div>
      <div v-if="ranked.length" class="study-table">
        <div class="candidate labels" aria-hidden="true">
          <span>Candidate</span><span>Validation score by seed</span><span>Mean</span>
        </div>
        <div v-for="group in ranked" :key="group.name" class="candidate">
          <div class="candidate-name">
            <strong>{{ group.name }}</strong>
            <span v-if="group.selected" class="winner"
              ><UiIcon name="check" :size="14" /> Selected</span
            >
            <small v-if="group.settings">{{ group.settings }}</small>
          </div>
          <div class="seeds">
            <div class="seed" v-for="line in group.members" :key="line.trial.id">
              <RouterLink
                v-if="line.trial.run"
                :to="studyTrialLocation(line.trial.run, route, context)"
                :title="line.trial.run.name"
                :aria-label="
                  line.label +
                  ' · ' +
                  (line.trial.score === undefined
                    ? line.trial.phase
                    : formatMetric(line.trial.score, ''))
                "
              >
                <i
                  v-if="line.plotted"
                  aria-hidden="true"
                  :style="{
                    color: 'var(' + line.color + ')',
                    borderTopStyle: line.dash.length ? 'dashed' : 'solid',
                  }"
                />
                Seed {{ line.trial.seed }} ·
                {{
                  line.trial.score === undefined
                    ? line.trial.phase
                    : formatMetric(line.trial.score, '')
                }}
              </RouterLink>
              <span v-else>Seed {{ line.trial.seed }} · {{ line.trial.phase }}</span>
              <small v-if="line.trial.failure">{{ line.trial.failure }}</small>
              <small
                v-if="
                  line.trial.run &&
                  line.trial.run.uid === selection.winningRun?.uid &&
                  line.trial.run.name === selection.winningRun.name
                "
                >Selected model source</small
              >
              <small v-if="line.status">{{ line.status }}</small>
            </div>
          </div>
          <strong class="mean"
            ><span>Mean </span
            >{{ group.mean === undefined ? '—' : formatMetric(group.mean, '') }}</strong
          >
        </div>
      </div>
      <p v-else class="study-caption">Trials appear after the study is admitted.</p>
    </section>
  </div>
</template>

<style scoped>
.study-comparison,
.trial-curves,
.study-plot {
  display: grid;
  gap: 0.65rem;
  min-width: 0;
  grid-template-columns: minmax(0, 1fr);
}
.study-comparison {
  gap: 1.35rem;
  font-size: 0.84rem;
  color: var(--color-text);
  overflow-wrap: anywhere;
}
.study-heading,
.study-tools,
.study-tools label,
.candidate-name {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.5rem 0.85rem;
  min-width: 0;
}
.study-heading {
  justify-content: space-between;
  margin-bottom: 0.75rem;
}
.crowded .trial-curves {
  order: 1;
}
.study-heading h3,
.study-caption {
  margin: 0;
}
.study-heading h3 {
  font-size: 0.95rem;
  margin-bottom: 0.25rem;
}
.study-caption,
.study-tools label,
.candidate small,
.labels {
  font-size: 0.77rem;
  color: var(--color-muted);
}
.study-plots {
  display: grid;
  gap: 0.8rem;
  grid-template-columns: minmax(0, 1fr);
}
.study-plots.multiple {
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 20rem), 1fr));
}
.study-tools select,
.study-tools button {
  background: var(--color-surface);
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 0.42rem 0.6rem;
  color: var(--color-text);
  font: inherit;
  cursor: pointer;
  max-width: 100%;
}
.study-tools button,
.study-comparison a,
.winner {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
}
.study-tools button {
  margin-inline-start: auto;
  font-size: 0.76rem;
}
.study-tools button:disabled {
  cursor: wait;
  color: var(--color-muted);
}
.study-comparison a {
  color: var(--color-primary);
  font-weight: 600;
  text-underline-offset: 3px;
  justify-self: start;
}
.candidate {
  border-bottom: 1px solid var(--color-border);
  display: grid;
  align-items: start;
  grid-template-columns: minmax(0, 1.25fr) minmax(0, 3fr) minmax(5rem, 0.5fr);
  gap: 1rem;
  padding: 0.8rem 0.25rem;
  font-variant-numeric: tabular-nums;
}
.candidate.labels {
  padding-block: 0.35rem;
}
.candidate > *:last-child {
  text-align: end;
}
.candidate-name {
  gap: 0.25rem 0.5rem;
}
.candidate-name small {
  width: 100%;
}
.winner {
  font-size: 0.73rem;
  font-weight: 600;
  color: var(--color-primary);
  gap: 0.15rem;
}
.seeds {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 10rem), 1fr));
  gap: 0.65rem;
}
.seed {
  display: grid;
  gap: 0.15rem;
  align-content: start;
  min-width: 0;
}
.seed i {
  display: inline-block;
  flex: none;
  width: 1.1rem;
  border-top: 2px solid;
}
.mean span {
  display: none;
}
@media (max-width: 720px) {
  .candidate.labels {
    display: none;
  }
  .candidate {
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 0.55rem;
    padding: 0.9rem 0;
  }
  .seeds {
    grid-area: 2/1/3/3;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 8rem), 1fr));
  }
  .mean span {
    display: inline;
  }
  .study-tools label {
    display: grid;
    gap: 0.3rem;
  }
}
</style>
