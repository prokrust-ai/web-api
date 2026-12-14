<script setup lang="ts">
import { computed, ref } from 'vue'
import { formatMetric } from '../training-diagnostics'
import type { ParameterField, ParameterPoint } from '../study-parameters'
import ParameterSensitivity from './ParameterSensitivity.vue'

const props = defineProps<{
  fields: ParameterField[]
  points: ParameterPoint[]
  metric: string
  maximize: boolean
}>()
const emit = defineEmits<{ select: [candidate: number] }>()
const column = ref('')
const focus = ref('')
const charts = computed(() =>
  focus.value ? props.fields.filter((f) => f.key === focus.value) : props.fields.slice(0, 3),
)
const levels = (field: ParameterField) =>
  [...new Set(props.points.map((p) => p.values[field.key]!))].sort((a, b) =>
    typeof a === 'number' && typeof b === 'number' ? a - b : String(a).localeCompare(String(b)),
  )
function rowKey(point: ParameterPoint, axis: ParameterField) {
  return JSON.stringify(
    props.fields.filter((f) => f.key !== axis.key).map((f) => point.values[f.key]),
  )
}
// Prefer a dense grid, even when only a subset of combinations was tried.
const horizontal = computed(() => {
  const explicit = props.fields.find((f) => f.key === column.value)
  if (explicit) return explicit
  return props.fields
    .map((field) => ({
      field,
      cells: new Set(props.points.map((p) => rowKey(p, field))).size * levels(field).length,
    }))
    .sort((a, b) => a.cells - b.cells || a.field.label.localeCompare(b.field.label))[0]!.field
})
const matrix = computed(() => {
  const x = horizontal.value
  const columns = levels(x)
  const other = props.fields
    .filter((f) => f.key !== x.key)
    .sort((a, b) => levels(b).length - levels(a).length)
  const rows = new Map<string, ParameterPoint[]>()
  for (const point of props.points) {
    const key = rowKey(point, x)
    if (!rows.has(key)) rows.set(key, [])
    rows.get(key)!.push(point)
  }
  return {
    columns,
    other,
    rows: [...rows]
      .map(([key, group]) => ({
        key,
        values: other.map((f) => group[0]!.values[f.key]),
        cells: columns.map((value) => group.filter((p) => p.values[x.key] === value)),
      }))
      .sort((a, b) => {
        for (let i = 0; i < a.values.length; i++) {
          const left = a.values[i]!,
            right = b.values[i]!
          if (left !== right)
            return typeof left === 'number' && typeof right === 'number'
              ? i === 0 && other.length > 1
                ? right - left
                : left - right
              : String(left).localeCompare(String(right))
        }
        return 0
      }),
  }
})
const range = computed(() => {
  const scores = props.points.map((p) => p.mean)
  return { low: Math.min(...scores), high: Math.max(...scores) }
})
function shade(value: number) {
  const { low, high } = range.value
  const fraction = high === low ? 0.5 : (props.maximize ? value - low : high - value) / (high - low)
  return (
    'color-mix(in srgb, var(--color-primary) ' + (5 + fraction * 34) + '%, var(--color-surface))'
  )
}
function description(p: ParameterPoint) {
  return [
    'Candidate ' + (p.candidate + 1),
    ...props.fields.map((f) => f.label + ' ' + p.values[f.key]),
    props.metric + ' ' + formatMetric(p.mean, ''),
    p.selected ? 'Winner' : '',
  ]
    .filter(Boolean)
    .join(' · ')
}
</script>
<template>
  <section v-if="fields.length > 1" aria-label="Parameter heatmap">
    <div class="plot-tools">
      <label
        >Columns
        <select
          :value="horizontal.key"
          @change="column = ($event.target as HTMLSelectElement).value"
        >
          <option v-for="f in fields" :key="f.key" :value="f.key">{{ f.label }}</option>
        </select>
      </label>
      <span class="scale"
        >{{ formatMetric(range.low, '') }}<i :class="{ reverse: !maximize }" />{{
          formatMetric(range.high, '')
        }}</span
      >
    </div>
    <div class="wide">
      <table>
        <thead>
          <tr>
            <th v-for="field in matrix.other" :key="field.key" scope="col">{{ field.label }}</th>
            <th v-for="value in matrix.columns" :key="JSON.stringify(value)" scope="col">
              {{ value }}
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in matrix.rows" :key="row.key">
            <th v-for="(value, i) in row.values" :key="i" scope="row">{{ value }}</th>
            <td v-for="(cell, i) in row.cells" :key="i">
              <button
                v-for="p in cell"
                :key="p.candidate"
                type="button"
                :style="{ background: shade(p.mean) }"
                :class="{ winner: p.selected }"
                :aria-label="description(p)"
                :title="description(p)"
                @click="emit('select', p.candidate)"
              >
                {{ formatMetric(p.mean, '') }}<small v-if="p.selected">Winner</small>
              </button>
              <span v-if="!cell.length">—</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
  <section aria-label="Parameter sensitivity">
    <div v-if="fields.length > 1" class="plot-tools">
      <label
        >Sensitivity
        <select v-model="focus" aria-label="Sensitivity parameter">
          <option value="">
            {{ fields.length <= 3 ? 'All parameters' : 'First three parameters' }}
          </option>
          <option v-for="f in fields" :key="f.key" :value="f.key">{{ f.label }}</option>
        </select>
      </label>
      <span>Lines connect runs with the same remaining settings.</span>
    </div>
    <div class="charts">
      <ParameterSensitivity
        v-for="f in charts"
        :key="f.key"
        :fields="fields"
        :points="points"
        :axis="f"
        :metric="metric"
        @select="emit('select', $event)"
      />
    </div>
  </section>
</template>
<style scoped>
section {
  min-width: 0;
}
.plot-tools,
.scale,
label {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  flex-wrap: wrap;
}
.plot-tools {
  justify-content: space-between;
  margin-bottom: 0.55rem;
  color: var(--color-muted);
  font-size: 0.78rem;
}
.scale {
  font-variant-numeric: tabular-nums;
}
.scale i {
  width: 4rem;
  height: 0.5rem;
  border-radius: 2px;
  background: linear-gradient(
    90deg,
    color-mix(in srgb, var(--color-primary) 5%, var(--color-surface)),
    color-mix(in srgb, var(--color-primary) 39%, var(--color-surface))
  );
}
.scale .reverse {
  transform: scaleX(-1);
}
.wide {
  overflow-x: auto;
}
table {
  width: 100%;
  font-variant-numeric: tabular-nums;
  border-spacing: 3px;
  text-align: center;
}
th {
  font-weight: 500;
  font-size: 0.78rem;
  color: var(--color-muted);
  padding: 0.28rem;
}
td {
  padding: 0;
  min-width: 5.1rem;
}
td button {
  display: block;
  width: 100%;
  min-height: 2.7rem;
  padding: 0.3rem 0.35rem;
  cursor: pointer;
  color: var(--color-text);
  border-radius: 5px;
  border: 0;
  font-weight: 600;
}
td button.winner,
td button:hover,
td button:focus-visible {
  box-shadow: inset 0 0 0 2px var(--color-primary);
}
small {
  margin-left: 0.6rem;
  font-size: 0.68rem;
}
.charts {
  display: grid;
  gap: 1.4rem;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr));
}
@media (max-width: 600px) {
  table {
    font-size: 0.7rem;
    border-spacing: 2px;
  }
  td {
    min-width: 3.65rem;
  }
  th {
    font-size: 0.65rem;
    padding: 0.12rem;
  }
  td button {
    padding: 0.18rem;
  }
  small {
    display: block;
    margin: 0;
  }
}
</style>
