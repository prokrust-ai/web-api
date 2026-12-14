<script setup lang="ts">
import type { JsonObject } from '@bufbuild/protobuf'
import { object } from '../resources'
import type { rankingPopulation } from '../report-metrics'
import { formatMetric } from '../training-diagnostics'

defineProps<{
  split: string
  diagnostics: JsonObject
  population?: ReturnType<typeof rankingPopulation>
}>()
const history = [
  ['trainingPositive', 'With positive targets'],
  ['trainingNegativeOnly', 'Negative examples only'],
  ['newSource', 'New to evaluation'],
] as const
const number = new Intl.NumberFormat(undefined, { maximumSignificantDigits: 5 })
function count(value: unknown) {
  return typeof value === 'number' ? value.toLocaleString() : 'Unavailable'
}
function score(value: unknown, suffix = '') {
  return typeof value === 'number' ? number.format(value) + suffix : 'Unavailable'
}
function recall(value: unknown) {
  return formatMetric(typeof value === 'number' ? value : undefined, 'fraction')
}
function cohort(data: JsonObject, key: string) {
  return object(object(data.cohorts)[key])
}
</script>

<template>
  <section class="ranking" :aria-label="`${split} ranking diagnostics`">
    <h4>{{ split }} ranking diagnostics</h4>
    <p v-if="population">
      Each row covers one entity at one cutoff. A nonempty row has at least one positive label in
      the future observation window.
    </p>
    <dl>
      <template v-if="population">
        <div>
          <dt>Positive-label rate</dt>
          <dd>{{ formatMetric(population.rate, 'fraction') }}</dd>
          <small>{{ count(population.nonemptyRows) }} of {{ count(population.rows) }} rows</small>
        </div>
        <div v-if="population.overall !== undefined">
          <dt>NDCG@{{ population.k }} on all rows</dt>
          <dd>{{ formatMetric(population.overall, '') }}</dd>
          <small>Rows without positive labels score zero</small>
        </div>
        <div v-if="population.nonempty !== undefined">
          <dt>NDCG@{{ population.k }} on nonempty rows</dt>
          <dd>{{ formatMetric(population.nonempty, '') }}</dd>
          <small>Mean over rows with positive labels</small>
        </div>
      </template>
      <div>
        <dt>Recall@{{ diagnostics.k }} on nonempty rows</dt>
        <dd>{{ recall(diagnostics.recallAtKNonempty) }}</dd>
      </div>
      <div>
        <dt>Lift over random</dt>
        <dd>{{ score(diagnostics.liftOverRandom, '×') }}</dd>
        <small
          >{{ count(diagnostics.hits) }} hits · {{ score(diagnostics.expectedRandomHits) }} expected
          at random</small
        >
      </div>
      <div>
        <dt>Positive pairs seen in training</dt>
        <dd>
          {{ count(diagnostics.seenTrainingPairs) }} of
          {{ count(diagnostics.distinctPositivePairs) }}
        </dd>
        <small>Distinct source and target pairs across all dates</small>
      </div>
    </dl>
    <details>
      <summary>Breakdown by source history</summary>
      <div class="table-scroll" role="region" tabindex="0" :aria-label="`${split} source history`">
        <table class="preview-table">
          <thead>
            <tr>
              <th scope="col">Source in training</th>
              <th scope="col">Rows</th>
              <th scope="col">Nonempty rows</th>
              <th scope="col">Hits</th>
              <th scope="col">Recall@{{ diagnostics.k }} on nonempty rows</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="[key, label] in history" :key="key">
              <th scope="row">{{ label }}</th>
              <td>{{ count(cohort(diagnostics, key).rows) }}</td>
              <td>{{ count(cohort(diagnostics, key).nonemptyRows) }}</td>
              <td>{{ count(cohort(diagnostics, key).hits) }}</td>
              <td>{{ recall(cohort(diagnostics, key).recallAtKNonempty) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <p>
        Each hit is a matching target in one ranked list. The same pair can count on multiple dates.
        The random baseline assumes a uniform draw from each row’s eligible candidates.
      </p>
    </details>
  </section>
</template>

<style scoped>
.ranking {
  border: 1px solid var(--color-border);
  border-radius: 7px;
  padding: 1rem;
}
h4,
dl,
dd,
p {
  margin: 0;
}
dl {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 15rem), 1fr));
  gap: 1rem;
  padding: 0.9rem 0;
}
dt,
small,
p {
  color: var(--color-muted);
  font-size: 0.82rem;
}
dd {
  font-size: 1.2rem;
  font-variant-numeric: tabular-nums;
  font-weight: 600;
  margin: 0.18rem 0;
}
.table-scroll,
p {
  margin-top: 0.75rem;
}
th,
td {
  white-space: normal;
  overflow-wrap: normal;
}
</style>
