<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { useQueryContext } from '../query-context'
import { studyTrialLocation, studyModelLocation } from '../query-resource-navigation'
import { text } from '../resources'
import { chartBounds, studySelection, type StudyTrial } from '../study-comparison'
import { useStudyComparison } from '../use-study-comparison'
import { formatMetric, metricGroup } from '../training-diagnostics'
import { studyParameters, type ParameterPoint } from '../study-parameters'
import RankingTradeoff from './RankingTradeoff.vue'
import StudyParameterPlots from './StudyParameterPlots.vue'
import TrainingMetricChart from './diagnostics/TrainingMetricChart.vue'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'

const props = defineProps<{ study: Resource }>()
const route = useRoute()
const router = useRouter()
const context = useQueryContext()
const study = computed(() => props.study)
const selection = computed(() => studySelection(study.value))
const trials = computed(() => selection.value.trials)
const { metrics, metric, axis, axes, rows, refresh, busy, validationMetrics, iterative, rankingK } =
  useStudyComparison(study, trials)
const rankingSize = computed(() => {
  const key =
    study.value.spec?.objective === 'ValidationRecallAtK'
      ? 'validation/recall_at_k'
      : 'validation/ndcg_at_k'
  const sizes = new Set(rows.value.flatMap((row) => (row.ranking ? [row.ranking.k] : [])))
  return (
    rankingK(key) ??
    (sizes.size > 1
      ? 'K'
      : sizes.size
        ? String([...sizes][0])
        : metrics.value.find((item) => item.key === key)?.parameters.k)
  )
})
function atK(label: string) {
  return label.replace('@K', '@' + (rankingSize.value ?? 'K'))
}
const objectiveLabel = computed(() => {
  const label =
    selection.value.objective?.label ?? text(props.study.spec?.objective).replace(/^Validation/, '')
  return atK(label)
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
const hasRanking = computed(() => lines.value.some((line) => line.ranking))
const hasTemporal = computed(() => lines.value.some((line) => line.ranking?.temporal))
const tradeoff = ref<'recall' | 'precision' | 'share'>('recall')
const templateLabel = computed(() => (hasTemporal.value ? 'template' : 'baseline'))
const plotted = computed(() => lines.value.filter((item) => item.plotted))
const bounds = computed(() => chartBounds(plotted.value, axis.value || 'epoch'))
const groups = computed(() =>
  plotted.value.length > 6
    ? plotted.value.map((item) => [item])
    : plotted.value.length
      ? [plotted.value]
      : [],
)

const parameters = computed(() =>
  studyParameters(selection.value, context?.rows.value.TrainingRun ?? []),
)
// Protobuf map iteration order can change on every refresh.
const fields = computed(() =>
  [...parameters.value.fields].sort((a, b) => a.label.localeCompare(b.label)),
)
const multiple = computed(() => selection.value.seeds.length > 1)
const scoreKey = ref('')
const alternate = computed(() => validationMetrics.value.find((m) => m.key === scoreKey.value))
const label = computed(() => alternate.value?.label ?? objectiveLabel.value)
const maximize = computed(
  () => alternate.value?.maximize ?? selection.value.objective?.maximize ?? true,
)
const filters = ref<Record<string, string>>({})
const filtering = ref(false)
const sortKey = ref('')
const ascending = ref(true)
watch(
  () => props.study.uid,
  () => {
    scoreKey.value = ''
    filters.value = {}
    filtering.value = false
    sortKey.value = ''
  },
)
watch(scoreKey, () => {
  sortKey.value = ''
})
function score(t: StudyTrial) {
  return alternate.value ? alternate.value.scores.get(t.id) : t.score
}
const candidates = computed(() =>
  selection.value.candidates.map((group) => {
    const members = group.trials.map((trial) => lines.value.find((line) => line.trial === trial)!)
    const values =
      group.candidate === undefined ? undefined : parameters.value.values.get(group.candidate)
    const samples = group.trials.map(score).filter((v): v is number => v !== undefined)
    // Keep the operator's selection and require the same complete seed set for other metrics.
    const mean = !alternate.value
      ? group.mean
      : group.complete && samples.length === selection.value.seeds.length && samples.length
        ? samples.reduce((a, b) => a + b, 0) / samples.length
        : undefined
    const sd =
      mean !== undefined && samples.length > 1
        ? Math.sqrt(samples.reduce((total, v) => total + (v - mean) ** 2, 0) / samples.length)
        : 0
    return { ...group, members, values, mean, sd, samples }
  }),
)
type Candidate = (typeof candidates.value)[number]
// The study controller reserves candidate zero for the original template.
const baseline = computed(() => candidates.value.find((g) => g.candidate === 0)?.mean)
const hasResults = computed(() => candidates.value.some((g) => g.mean !== undefined))
function delta(group: Candidate) {
  const base = baseline.value
  if (group.candidate === 0 || base === undefined || base === 0 || group.mean === undefined) return
  return ((group.mean - base) / Math.abs(base)) * 100
}
function change(value: number | undefined) {
  if (value === undefined) return '—'
  return (value > 0 ? '+' : '') + value.toFixed(2) + '%'
}
const winner = computed(() => candidates.value.find((c) => c.selected))
const differences = computed(() => {
  const first = parameters.value.values.get(0)
  const best = winner.value?.values
  if (!best || !first) return []
  return fields.value.flatMap(({ key, label }) =>
    first[key] !== undefined && best[key] !== undefined && first[key] !== best[key]
      ? [label + ' ' + first[key] + ' → ' + best[key]]
      : [],
  )
})
const levels = computed(() =>
  fields.value.map((f) => ({
    ...f,
    options: [...new Set(candidates.value.map((c) => c.values?.[f.key]))]
      .filter((v) => v !== undefined)
      .sort((a, b) => String(a).localeCompare(String(b), undefined, { numeric: true })),
  })),
)
const visible = computed(() =>
  candidates.value.filter((group) =>
    fields.value.every(
      (f) =>
        !filters.value[f.key] || filters.value[f.key] === JSON.stringify(group.values?.[f.key]),
    ),
  ),
)
const points = computed<ParameterPoint[]>(() =>
  visible.value.flatMap(({ candidate, values, mean, sd, samples, selected }) => {
    if (
      candidate === undefined ||
      !values ||
      mean === undefined ||
      fields.value.some((f) => values[f.key] === undefined)
    )
      return []
    return [{ candidate, values, mean, sd, samples, selected }]
  }),
)
function select(candidate: number) {
  const row = candidates.value.find((c) => c.candidate === candidate)
  const run = row?.trials[0]?.run
  if (!multiple.value && run) void router.push(studyTrialLocation(run, route, context))
  else document.getElementById('study-candidate-' + candidate)?.focus()
}
const columns = computed(() => [
  { key: 'candidate', label: 'Candidate' },
  ...fields.value.map((f) => ({ key: 'param.' + f.key, label: f.label })),
  { key: 'score', label: (multiple.value ? 'Mean ' : '') + label.value },
  ...(multiple.value ? [{ key: 'sd', label: 'Std. dev.' }] : []),
  { key: 'delta', label: 'vs ' + templateLabel.value },
])
function sort(key: string) {
  ascending.value =
    sortKey.value === key
      ? !ascending.value
      : key === 'score' || key === 'delta'
        ? !maximize.value
        : true
  sortKey.value = key
}
const ranked = computed(() => {
  if (!sortKey.value && !alternate.value) return visible.value
  const key = sortKey.value || 'score'
  const direction = (sortKey.value ? ascending.value : !maximize.value) ? 1 : -1
  function value(g: Candidate) {
    if (key === 'candidate') return g.candidate
    if (key === 'score') return g.mean
    if (key === 'sd') return g.mean === undefined ? undefined : g.sd
    if (key === 'delta') return delta(g)
    return g.values?.[key.slice(6)]
  }
  return [...visible.value].sort((left, right) => {
    const a = value(left),
      b = value(right)
    if (a === undefined || b === undefined) return Number(a === undefined) - Number(b === undefined)
    return (
      direction *
      (typeof a === 'number' && typeof b === 'number' ? a - b : String(a).localeCompare(String(b)))
    )
  })
})
</script>
<template>
  <section class="study-comparison" aria-label="Study selection">
    <div class="study-heading" v-if="candidates.length">
      <div>
        <h3>Selection by {{ multiple ? 'mean ' : '' }}validation {{ objectiveLabel }}</h3>
        <p v-if="!alternate && winner && winner.mean !== undefined" class="study-caption">
          <strong>{{ winner.name }} won</strong> · {{ formatMetric(winner.mean, '') }}
          <template v-if="delta(winner) !== undefined">
            ({{ change(delta(winner)) }} vs {{ templateLabel }})</template
          >
          <template v-if="differences.length && differences.length <= 3">
            · {{ differences.join(' · ') }}</template
          >
        </p>
        <p v-else class="study-caption">
          <template v-if="selection.objective && !alternate"
            >{{ selection.objective.maximize ? 'Higher' : 'Lower' }} is better.
          </template>
          <template v-if="multiple"
            >Only candidates that succeed on all declared seeds qualify.
          </template>
          <template v-if="alternate"
            >{{ maximize ? 'Higher' : 'Lower' }} {{ label }} is better. Winner reflects
            {{ objectiveLabel }}.</template
          >
        </p>
      </div>
      <div class="study-tools">
        <label v-if="validationMetrics.length"
          >Validation metric
          <select v-model="scoreKey" aria-label="Validation metric">
            <option value="">{{ objectiveLabel }}</option>
            <option v-for="m in validationMetrics" :key="m.key" :value="m.key">
              {{ m.label }}
            </option>
          </select>
        </label>
        <button
          v-if="fields.length > 2"
          type="button"
          class="filter-toggle"
          :aria-expanded="filtering"
          @click="filtering = !filtering"
        >
          Filters<template v-if="visible.length !== candidates.length">
            ({{ visible.length }} of {{ candidates.length }})</template
          >
        </button>
        <RouterLink v-if="selection.model" :to="studyModelLocation(selection.model, route, context)"
          >Selected model <UiIcon name="arrow" :size="15"
        /></RouterLink>
      </div>
    </div>
    <div v-if="selection.constraints.length || selection.noQualifier" class="rules">
      <h3 v-if="selection.noQualifier">No candidate qualified. No model was selected.</h3>
      <template v-if="selection.constraints.length">
        <strong>Study constraints</strong>
        <div class="study-caption">
          Every seed must have a score. Each validation mean must meet all applicable bounds. A
          relative bound compares means and requires a positive reference.
        </div>
        <ul>
          <li v-for="(rule, i) in selection.constraints" :key="i">
            {{ atK(rule.label) }} {{ rule.bounds }}
          </li>
        </ul>
      </template>
    </div>
    <div v-if="fields.length > 2 && filtering" class="filters">
      <label v-for="f in levels" :key="f.key"
        >{{ f.label }}
        <select v-model="filters[f.key]" :aria-label="'Filter by ' + f.label">
          <option :value="undefined">All</option>
          <option
            v-for="value in f.options"
            :key="JSON.stringify(value)"
            :value="JSON.stringify(value)"
          >
            {{ value }}
          </option>
        </select>
      </label>
      <button type="button" v-if="visible.length !== candidates.length" @click="filters = {}">
        Clear filters
      </button>
    </div>
    <StudyParameterPlots
      v-if="fields.length && points.length"
      :key="study.uid"
      :fields="fields"
      :points="points"
      :metric="label"
      :maximize="maximize"
      @select="select"
    />
    <section>
      <div class="study-heading">
        <h3>
          Candidates
          <span class="study-caption"
            >{{ visible.length
            }}<template v-if="visible.length !== candidates.length">
              of {{ candidates.length }}</template
            ></span
          >
        </h3>
        <span v-if="multiple && points.length" class="study-caption"
          >Points show individual seeds. Bars show ±1 standard deviation.</span
        >
        <label v-if="ranked.length > 1" class="mobile-sort"
          >Sort
          <select :value="sortKey" @change="sort(($event.target as HTMLSelectElement).value)">
            <option value="">Default</option>
            <option v-for="col in columns" :key="col.key" :value="col.key">{{ col.label }}</option>
          </select>
          <button v-if="sortKey" type="button" @click="ascending = !ascending">
            {{ ascending ? 'Ascending' : 'Descending' }}
          </button>
        </label>
      </div>
      <p v-if="hasRanking" class="study-caption">
        Positive-label rate counts rows with at least one future label. Each row represents one
        entity at one cutoff.
      </p>
      <div class="study-tools" v-if="hasTemporal">
        <label>
          Repeat and discovery
          <select v-model="tradeoff" aria-label="Repeat and discovery">
            <option value="recall">Recall</option>
            <option value="precision">Precision</option>
            <option value="share">Recommendation share</option>
          </select>
        </label>
        <span class="study-caption"
          >Bars show validation rates from 0 to 100%. Markers show personal frequency at the same
          cutoff.</span
        >
      </div>
      <div
        class="study-table"
        :class="{ temporal: hasTemporal }"
        v-if="ranked.length"
        role="region"
        aria-label="Candidate scores"
        tabindex="0"
      >
        <table>
          <thead>
            <tr>
              <th
                v-for="c in columns"
                :key="c.key"
                scope="col"
                :aria-sort="sortKey === c.key ? (ascending ? 'ascending' : 'descending') : 'none'"
              >
                <button type="button" @click="sort(c.key)">
                  {{ c.label
                  }}<span aria-hidden="true">{{
                    sortKey === c.key ? (ascending ? ' ↑' : ' ↓') : ' ↕'
                  }}</span>
                </button>
              </th>
              <th v-if="hasTemporal" scope="col">Repeat and discovery {{ tradeoff }}</th>
              <th v-if="hasRanking" scope="col">Validation ranking</th>
              <th v-if="multiple" scope="col">By seed</th>
              <th v-else scope="col">Model</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="group in ranked"
              :key="group.name"
              class="candidate"
              :id="'study-candidate-' + group.candidate"
              tabindex="-1"
            >
              <th scope="row">
                <RouterLink
                  v-if="!multiple && group.trials[0]?.run"
                  :to="studyTrialLocation(group.trials[0].run, route, context)"
                  >{{ group.name }}</RouterLink
                >
                <strong v-else>{{ group.name }}</strong>
                <span v-if="group.selected" class="winner">Winner</span>
                <span v-if="group.candidate === 0" class="baseline">{{
                  hasTemporal ? 'Template' : 'Baseline'
                }}</span>
                <div v-if="group.reasons.length" class="exclusion">
                  <strong>Excluded</strong>
                  <small v-for="reason in group.reasons" :key="reason">{{ reason }}</small>
                </div>
                <details v-if="group.complete && group.checks.length" class="constraint-scores">
                  <summary>Constraint scores</summary>
                  <small v-for="(check, i) in group.checks" :key="i">
                    {{ atK(check.label) }} · {{ formatMetric(check.value, '') }}
                    <template v-if="check.relative">
                      vs {{ formatMetric(check.baseline, '') }} personal frequency</template
                    >
                  </small>
                </details>
                <template v-if="!multiple">
                  <small v-if="group.trials[0]?.phase !== 'Succeeded'">{{
                    group.trials[0]?.phase
                  }}</small>
                  <small v-if="group.trials[0]?.failure">{{ group.trials[0].failure }}</small>
                  <small v-if="group.members[0]?.status">{{ group.members[0].status }}</small>
                </template>
              </th>
              <td v-for="f in fields" :key="f.key" :data-label="f.label">
                {{ group.values?.[f.key] ?? '—' }}
              </td>
              <td class="mean" :data-label="label">
                {{ group.mean === undefined ? '—' : formatMetric(group.mean, '') }}
              </td>
              <td v-if="multiple" data-label="Std. dev.">
                {{ group.mean === undefined ? '—' : formatMetric(group.sd, '') }}
              </td>
              <td :data-label="'vs ' + templateLabel">{{ change(delta(group)) }}</td>
              <td v-if="hasTemporal" :data-label="'Repeat and discovery ' + tradeoff">
                <template v-for="line in group.members" :key="line.trial.id">
                  <div v-if="line.ranking?.temporal">
                    <small v-if="multiple">Seed {{ line.trial.seed }}</small>
                    <RankingTradeoff :temporal="line.ranking.temporal" :metric="tradeoff" />
                  </div>
                </template>
              </td>
              <td v-if="hasRanking" class="ranking" data-label="Validation ranking">
                <template v-for="line in group.members" :key="line.trial.id">
                  <div v-if="line.ranking">
                    <small>
                      <template v-if="multiple">Seed {{ line.trial.seed }} · </template>
                      Positive labels {{ formatMetric(line.ranking.rate, 'fraction') }} ({{
                        line.ranking.nonemptyRows.toLocaleString()
                      }}
                      of {{ line.ranking.rows.toLocaleString() }})
                    </small>
                    <span v-if="line.ranking.overall !== undefined">
                      NDCG@{{ line.ranking.k }} ·
                      {{ formatMetric(line.ranking.overall, '') }} overall<template
                        v-if="line.ranking.nonempty !== undefined"
                      >
                        · {{ formatMetric(line.ranking.nonempty, '') }} on nonempty rows</template
                      >
                    </span>
                    <small v-if="line.ranking.temporal">
                      Personal frequency {{ formatMetric(line.ranking.temporal.ndcgAtK, '') }} ·
                      NDCG difference {{ formatMetric(line.ranking.temporal.difference, '') }} ·
                      NDCG lift {{ formatMetric(line.ranking.temporal.lift, 'fraction') }}
                    </small>
                  </div>
                </template>
              </td>
              <td v-if="multiple" class="seeds">
                <div class="seed" v-for="line in group.members" :key="line.trial.id">
                  <RouterLink
                    v-if="line.trial.run"
                    :to="studyTrialLocation(line.trial.run, route, context)"
                    :title="line.trial.run.name"
                    :aria-label="
                      line.label +
                      ' · ' +
                      (score(line.trial) === undefined
                        ? line.trial.phase
                        : formatMetric(score(line.trial), ''))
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
                      score(line.trial) === undefined
                        ? line.trial.phase
                        : formatMetric(score(line.trial), '')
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
              </td>
              <td v-else data-label="Model">
                <RouterLink
                  v-if="group.trials[0]?.model"
                  :to="studyModelLocation(group.trials[0].model, route, context)"
                  :aria-label="'Model for ' + group.name"
                  >View model</RouterLink
                ><template v-else>—</template>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <p v-else class="study-caption">
        {{
          candidates.length
            ? 'No candidates match these filters.'
            : 'Trials appear after the study is admitted.'
        }}
      </p>
    </section>
    <section
      aria-label="Trial curves"
      class="trial-curves"
      v-if="plotted.length || (metrics.length && (route.query.metric || !hasResults || iterative))"
    >
      <div class="study-tools">
        <h3>Learning curves</h3>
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
        <RefreshButton label="Refresh trial curves" show-label :disabled="busy" @click="refresh" />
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
  </section>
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
.filters label {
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

h3,
.study-caption {
  margin: 0;
}
h3 {
  font-size: 0.95rem;
  margin-bottom: 0.25rem;
}
.study-caption,
.study-tools label,
.candidate small,
.filters {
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
.study-comparison :deep(select) {
  background: var(--color-surface);
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 0.42rem 0.6rem;
  color: var(--color-text);
  font: inherit;
  cursor: pointer;
  max-width: 100%;
}
.study-comparison a,
.winner {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
}
.study-tools .refresh-button {
  margin-inline-start: auto;
}
.study-comparison a {
  color: var(--color-primary);
  font-weight: 600;
  text-underline-offset: 3px;
  justify-self: start;
}
.filter-toggle {
  color: var(--color-primary);
  font-weight: 600;
}
.study-caption strong {
  color: var(--color-text);
}
.study-comparison > .study-heading {
  margin-bottom: 0;
}
.study-table {
  overflow-x: auto;
}
@media (min-width: 721px) {
  .study-table.temporal th,
  .study-table.temporal td {
    padding-inline: 0.35rem;
  }
  .study-table.temporal thead th {
    white-space: normal;
  }
}
.study-table table {
  border-collapse: collapse;
  width: 100%;
  font-variant-numeric: tabular-nums;
  font-size: 0.81rem;
  white-space: nowrap;
}
th,
td {
  text-align: right;
  padding: 0.64rem 0.55rem;
  border-bottom: 1px solid var(--color-border);
  font-weight: 400;
}
th:first-child,
.seeds {
  text-align: left;
}
thead th,
.baseline {
  color: var(--color-muted);
  font-size: 0.76rem;
}
button {
  border: 0;
  background: none;
  color: inherit;
  cursor: pointer;
  padding: 0;
}
button:hover,
button:focus-visible,
.filters button,
.filter-toggle[aria-expanded='true'] {
  color: var(--color-primary);
  text-decoration: underline;
}
.filters {
  display: flex;
  gap: 0.65rem;
  align-items: center;
  flex-wrap: wrap;
}
.mean {
  font-weight: 650;
}
.winner,
.baseline {
  margin-left: 0.55rem;
}
.winner {
  color: var(--color-primary);
  font-size: 0.74rem;
  font-weight: 650;
}
.rules ul {
  margin: 0.35rem 0 0;
  padding-left: 1.25rem;
}
.rules .study-caption {
  margin-top: 0.25rem;
}
.constraint-scores,
.exclusion {
  max-width: 17rem;
  min-width: 10rem;
  white-space: normal;
  font-size: 0.77rem;
  margin-top: 0.3rem;
}
.constraint-scores summary {
  color: var(--color-muted);
  cursor: pointer;
}
.exclusion strong {
  color: var(--color-rust);
}
.ranking {
  white-space: normal;
  min-width: 12rem;
  font-size: 0.77rem;
}
.seed {
  padding-block: 0.18rem;
}
.seed i {
  display: inline-block;
  flex: none;
  width: 1.1rem;
  border-top: 2px solid;
}
.candidate small {
  display: block;
  white-space: normal;
}
.mobile-sort {
  display: none;
}
@media (max-width: 720px) {
  .mobile-sort {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.4rem;
    font-size: 0.75rem;
  }
  .study-table table,
  tbody {
    display: block;
    white-space: normal;
  }
  thead {
    display: none;
  }
  .candidate {
    display: flex;
    flex-wrap: wrap;
    gap: 0.45rem 0.95rem;
    align-items: start;
    border-bottom: 1px solid var(--color-border);
    padding: 0.7rem 0;
  }
  th,
  td {
    padding: 0;
    border: 0;
    text-align: left;
  }
  th,
  .seeds {
    width: 100%;
  }
  td[data-label]::before {
    content: attr(data-label);
    display: block;
    color: var(--color-muted);
    font-size: 0.72rem;
    font-weight: 400;
    margin-bottom: 0.2rem;
  }
  .filters label {
    display: grid;
    gap: 0.3rem;
  }
}
</style>
