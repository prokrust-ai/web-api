<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Button from 'primevue/button'
import type {
  TrainingMetricDescriptor,
  TrainingMetricSeries,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { formatMetric } from '../../training-diagnostics'

const props = defineProps<{
  series: TrainingMetricSeries[]
  metrics: TrainingMetricDescriptor[]
  reduced: boolean
}>()
const pageSize = 25
const page = ref(0)
const metricKey = ref('')
const selected = computed(
  () => props.series.find((series) => series.key === metricKey.value) || props.series[0],
)
const metric = computed(() => props.metrics.find((metric) => metric.key === selected.value?.key))
const hasWindow = computed(() =>
  selected.value?.points.some(
    (point) =>
      point.windowStartElapsedMs !== undefined || point.windowStartOptimizerStep !== undefined,
  ),
)
const hasWeight = computed(() =>
  selected.value?.points.some((point) => point.weightSum !== undefined),
)
const total = computed(() => selected.value?.points.length ?? 0)
const shown = computed(() => {
  const end = total.value - page.value * pageSize
  return selected.value?.points.slice(Math.max(0, end - pageSize), end).reverse() ?? []
})
watch([() => selected.value?.key, total], ([key], [oldKey]) => {
  page.value =
    key === oldKey ? Math.min(page.value, Math.max(0, Math.ceil(total.value / pageSize) - 1)) : 0
})
</script>

<template>
  <details v-if="series.length" class="recorded-values">
    <summary>View recorded values</summary>
    <div class="values-tools">
      <label v-if="series.length > 1">
        Metric
        <select
          aria-label="Recorded metric"
          :value="selected?.key"
          @change="metricKey = ($event.target as HTMLSelectElement).value"
        >
          <option v-for="entry in series" :key="entry.key" :value="entry.key">
            {{ metrics.find((metric) => metric.key === entry.key)?.label || entry.key }}
          </option>
        </select>
      </label>
      <small v-if="reduced"
        >Showing exact values for a reduced selection of observations. Download JSONL for the full
        recorded history.</small
      >
    </div>
    <div v-if="shown.length" class="table-scroll" tabindex="0" aria-label="Recorded metric values">
      <table class="preview-table">
        <caption>
          {{
            metric?.label || selected?.key
          }}
          · exact recorded values
        </caption>
        <thead>
          <tr>
            <th scope="col">Epoch</th>
            <th scope="col">Optimizer step</th>
            <th scope="col">Elapsed (ms)</th>
            <th scope="col">Value</th>
            <th scope="col">
              Support count<template v-if="metric?.countUnit"> ({{ metric.countUnit }})</template>
            </th>
            <th v-if="hasWeight" scope="col">Weight sum</th>
            <th v-if="hasWindow" scope="col">Window start</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="point in shown" :key="String(point.sequence)">
            <td>{{ point.epoch ?? '—' }}</td>
            <td>{{ point.optimizerStep?.toLocaleString() ?? '—' }}</td>
            <td>{{ point.elapsedMs.toLocaleString() }}</td>
            <td>{{ formatMetric(point.value, metric?.unit ?? '', true) }}</td>
            <td>{{ point.count?.toLocaleString() ?? '—' }}</td>
            <td v-if="hasWeight">{{ point.weightSum ?? '—' }}</td>
            <td v-if="hasWindow">
              <template v-if="point.windowStartElapsedMs !== undefined"
                >{{ point.windowStartElapsedMs.toLocaleString() }} ms</template
              >
              <template v-if="point.windowStartOptimizerStep !== undefined"
                ><br v-if="point.windowStartElapsedMs !== undefined" />Step
                {{ point.windowStartOptimizerStep.toLocaleString() }}</template
              >
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <p v-else>No recorded values in this range.</p>
    <div v-if="total > pageSize" class="actions">
      <Button label="Newer values" text size="small" :disabled="page === 0" @click="page--" />
      <small>Page {{ page + 1 }} of {{ Math.ceil(total / pageSize) }}</small>
      <Button
        label="Older values"
        text
        size="small"
        :disabled="(page + 1) * pageSize >= total"
        @click="page++"
      />
    </div>
  </details>
</template>

<style scoped>
.recorded-values summary {
  cursor: pointer;
}
.values-tools {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 0.75rem;
  margin-block: 0.5rem;
}
.recorded-values caption {
  text-align: left;
  padding: 0.4rem 0.7rem;
}
</style>
