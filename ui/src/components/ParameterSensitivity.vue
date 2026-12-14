<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { sensitivityGroups, type ParameterPoint, type ParameterField } from '../study-parameters'
import { formatMetric } from '../training-diagnostics'

const props = defineProps<{
  points: ParameterPoint[]
  fields: ParameterField[]
  axis: ParameterField
  metric: string
}>()
const emit = defineEmits<{ select: [candidate: number] }>()
const active = ref<number>()
const choices = ref<number[]>([])
const colors = [
  '--color-info',
  '--color-rust',
  '--color-primary',
  '--color-muted',
  '--color-warning',
]
const chart = computed(() => {
  const key = props.axis.key
  const groups = sensitivityGroups(props.points, props.fields, key)
  const data = groups.flatMap((g) => g.points)
  if (!data.length) return
  const values = [...new Set(data.map((p) => p.values[key]))]
  const numeric = values.every((v) => typeof v === 'number')
  values.sort((a, b) => (numeric ? Number(a) - Number(b) : String(a).localeCompare(String(b))))
  const positions = values.map((v, i) => (numeric ? Number(v) : i))
  const first = positions[0]!,
    last = positions.at(-1)!
  const xs = positions.map((v) =>
    first === last ? 178 : 62 + (232 * (v - first)) / (last - first),
  )
  const samples = data.flatMap((p) => [p.mean - p.sd, p.mean + p.sd, ...p.samples])
  const low = Math.min(...samples),
    high = Math.max(...samples)
  const pad = high === low ? Math.abs(high) * 0.05 || 0.1 : 0
  const y = (v: number) => 129 - (115 * (v - low + pad)) / (high - low + 2 * pad)
  const ticks = [0, 1, 2, 3, 4].map((i) => {
    const v = low - pad + ((high - low + 2 * pad) * i) / 4
    const rounded = Number(v.toPrecision(5))
    return { y: y(v), label: String(rounded).length > 9 ? v.toExponential(2) : String(rounded) }
  })
  // Preserve both endpoints and omit interior labels that would collide.
  const labels = [{ value: values[0]!, x: xs[0]! }]
  for (let i = 1; i < values.length; i++) {
    const x = xs[i]!
    if (i === values.length - 1 || (x - labels.at(-1)!.x >= 56 && xs.at(-1)! - x >= 56))
      labels.push({ value: values[i]!, x })
  }
  const series = groups.map((group, i) => {
    const marks = group.points.map((p) => {
      const x = xs[values.indexOf(p.values[key])]!
      const label = [
        `Candidate ${p.candidate + 1}`,
        `${props.axis.label} ${p.values[key]}`,
        group.label,
        formatMetric(p.mean, '') + (p.samples.length > 1 ? ' ± ' + formatMetric(p.sd, '') : ''),
      ]
        .filter(Boolean)
        .join(' · ')
      return { ...p, x, y: y(p.mean), label }
    })
    const connect =
      numeric && marks.length > 1 && new Set(marks.map((p) => p.x)).size === marks.length
    return {
      marks,
      color: `var(${colors[i % colors.length]})`,
      line: connect ? marks.map((p) => p.x + ',' + p.y).join(' ') : '',
    }
  })
  const summary = data.some((p) => p.samples.length > 1)
    ? 'Seed scores and mean ± SD'
    : data.length + (data.length === 1 ? ' candidate' : ' candidates')
  return { labels, ticks, series, y, marks: series.flatMap((s) => s.marks), summary }
})
const current = computed(() => chart.value?.marks.find((p) => p.candidate === active.value))
const nearby = computed(
  () => chart.value?.marks.filter((p) => choices.value.includes(p.candidate)) ?? [],
)
watch(chart, () => {
  active.value = undefined
  choices.value = []
})
function inspect(point: { x: number; y: number; candidate: number }) {
  // At small chart sizes several configurations can occupy the same pixels.
  const close = chart.value!.marks.filter((p) => Math.hypot(p.x - point.x, p.y - point.y) < 13)
  if (close.length === 1) emit('select', point.candidate)
  else choices.value = close.map((p) => p.candidate)
}
</script>

<template>
  <figure v-if="chart" @keydown.esc="choices = []">
    <figcaption>
      <strong>{{ axis.label }}</strong><span>{{ metric }}</span>
    </figcaption>
    <svg viewBox="0 0 325 159" role="group" :aria-label="metric + ' by ' + axis.label">
      <g v-for="tick in chart.ticks" :key="tick.y">
        <line x1="57" x2="300" :y1="tick.y" :y2="tick.y" stroke="var(--color-border)" />
        <text x="51" :y="tick.y + 3" text-anchor="end">{{ tick.label }}</text>
      </g>
      <text v-for="tick in chart.labels" :key="tick.x" :x="tick.x" y="153" text-anchor="middle">
        {{ String(tick.value).length > 9 ? String(tick.value).slice(0, 8) + '…' : tick.value }}
      </text>
      <g
        v-for="s in chart.series"
        :key="s.marks[0]!.candidate"
        :style="{ color: s.color }"
        :opacity="current && !s.marks.includes(current) ? 0.24 : 1"
      >
        <polyline
          v-if="s.line"
          :points="s.line"
          fill="none"
          stroke="currentColor"
          stroke-width="1.6"
        />
        <g
          v-for="p in s.marks"
          :key="p.candidate"
          :transform="'translate(' + p.x + ',0)'"
          tabindex="0"
          role="button"
          :aria-label="p.label"
          @mouseenter="active = p.candidate"
          @mouseleave="active = undefined"
          @focus="active = p.candidate"
          @blur="active = undefined"
          @click="inspect(p)"
          @keydown.enter.prevent="emit('select', p.candidate)"
          @keydown.space.prevent="emit('select', p.candidate)"
        >
          <template v-if="p.samples.length > 1">
            <path
              :d="`M-4 ${chart.y(p.mean - p.sd)} h8 m-4 0 V${chart.y(p.mean + p.sd)} m-4 0 h8`"
              stroke="currentColor"
              fill="none"
            />
            <circle
              v-for="(sample, i) in p.samples"
              :key="i"
              :cx="i % 2 ? -4 : 4"
              :cy="chart.y(sample)"
              r="1.9"
              fill="currentColor"
            />
          </template>
          <circle :cy="p.y" r="3.6" fill="currentColor" stroke="var(--color-surface)" />
          <circle
            v-if="p.selected"
            :cy="p.y"
            r="6"
            fill="none"
            stroke="var(--color-primary)"
            stroke-width="1.5"
          />
          <circle class="target" :cy="p.y" r="8" fill="transparent" />
        </g>
      </g>
    </svg>
    <div v-if="nearby.length">
      <button type="button" @click="choices = []">Close</button>
      <button
        v-for="p in nearby"
        :key="p.candidate"
        type="button"
        @click="emit('select', p.candidate)"
      >
        {{ p.label }}
      </button>
    </div>
    <small v-else>{{ current?.label || chart.summary }}</small>
  </figure>
</template>

<style scoped>
figure {
  min-width: 0;
  margin: 0;
  font-variant-numeric: tabular-nums;
}
figcaption {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 0.3rem;
}
figcaption span,
small {
  color: var(--color-muted);
  font-size: 0.77rem;
}
svg {
  display: block;
  width: 100%;
  max-height: 17rem;
  margin-block: 0.35rem;
}
text {
  font-size: 10px;
  fill: var(--color-muted);
}
polyline {
  pointer-events: none;
}
[role='button'] {
  cursor: pointer;
  outline: none;
}
[role='button']:is(:hover, :focus-visible) .target {
  stroke: var(--color-text);
  stroke-width: 1.25;
}
small {
  display: block;
  min-height: 2.6em;
}
button {
  display: block;
  cursor: pointer;
  background: none;
  border: none;
  color: var(--color-primary);
  text-align: start;
  font: inherit;
  font-size: 0.77rem;
  padding: 0.4rem 0;
}
button:hover {
  text-decoration: underline;
}
</style>
