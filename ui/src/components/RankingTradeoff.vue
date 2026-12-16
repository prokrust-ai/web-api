<script setup lang="ts">
import { computed } from 'vue'
import type { TemporalRanking } from '../report-metrics'
import { formatMetric } from '../training-diagnostics'

const props = defineProps<{ temporal: TemporalRanking; metric: 'recall' | 'precision' | 'share' }>()
const rows = computed(() =>
  (['repeat', 'discovery'] as const).map((group) => ({
    label: group === 'repeat' ? 'Repeat' : 'Discovery',
    value: props.temporal.model[group][props.metric],
    baseline: props.temporal.baseline[group][props.metric],
  })),
)
</script>

<template>
  <div
    class="tradeoff"
    v-for="row in rows"
    :key="row.label"
    :title="
      row.label + ' ' + metric + ' · Personal frequency ' + formatMetric(row.baseline, 'fraction')
    "
  >
    <span>{{ row.label }}</span>
    <span class="bar" aria-hidden="true">
      <span v-if="row.value !== undefined" :style="{ width: row.value * 100 + '%' }" />
      <i v-if="row.baseline !== undefined" :style="{ left: row.baseline * 100 + '%' }" />
    </span>
    <span>{{ formatMetric(row.value, 'fraction') }}</span>
    <span class="sr-only">Personal frequency {{ formatMetric(row.baseline, 'fraction') }}</span>
  </div>
</template>

<style scoped>
.tradeoff {
  display: grid;
  grid-template-columns: 4rem 1fr 5rem;
  align-items: center;
  gap: 0.35rem;
  min-width: 14rem;
  font-size: 0.76rem;
  line-height: 1.6;
}
.tradeoff > :first-child {
  text-align: left;
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
}
.bar {
  position: relative;
  height: 0.42rem;
  background: var(--color-border);
}
.bar span {
  display: block;
  height: 100%;
  background: var(--color-info);
}
.tradeoff:nth-of-type(even) .bar span {
  background: var(--color-primary);
}
.bar i {
  position: absolute;
  top: -0.17rem;
  bottom: -0.17rem;
  width: 2px;
  background: var(--color-text);
}
</style>
