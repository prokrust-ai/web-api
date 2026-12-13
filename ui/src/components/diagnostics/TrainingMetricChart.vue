<script setup lang="ts">
import {
  Chart,
  LineController,
  LineElement,
  LinearScale,
  PointElement,
  Tooltip,
  type Plugin,
  type ChartOptions,
} from 'chart.js'
import { computed, onMounted, onScopeDispose, ref, useId, watch } from 'vue'
import type {
  TrainingDiagnosticEvent,
  TrainingMetricDescriptor,
  TrainingMetricPoint,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  axes,
  coordinate,
  formatDuration,
  formatMetric,
  humanLabel,
  metricDirection,
  metricUnit,
  type TrainingAxis,
} from '../../training-diagnostics'

Chart.register(LineController, LineElement, PointElement, LinearScale, Tooltip)
const props = defineProps<{
  metric: TrainingMetricDescriptor
  points: readonly TrainingMetricPoint[]
  gaps: readonly TrainingDiagnosticEvent[]
  axis: TrainingAxis
  axisMin?: number
  axisMax?: number
  valueMin?: number
  valueMax?: number
  comparison?: {
    label: string
    color: string
    dash: number[]
    points: readonly TrainingMetricPoint[]
    gaps: readonly TrainingDiagnosticEvent[]
  }[]
  selection?: TrainingDiagnosticEvent
  selectionLabel?: string
  online?: boolean
  validation?: boolean
}>()

const id = useId()
const canvas = ref<HTMLCanvasElement>()
const title = computed(() => props.metric.label || props.metric.key)
// Studies show the operator's raw scores next to the curves. Use the same
// fraction scale on these axes so the table and the plot agree.
const displayUnit = computed(() =>
  props.comparison && metricUnit(props.metric.unit) === '%'
    ? 'fraction'
    : metricUnit(props.metric.unit),
)
const direction = computed(() => metricDirection(props.metric.direction))
const axisLabel = computed(() => axes.find((axis) => axis.value === props.axis)!.label)
const observations = computed(() =>
  props.points.filter((point) => {
    const x = coordinate(point, props.axis)
    return x !== undefined && Number.isSafeInteger(Number(x))
  }),
)
const latest = computed(() =>
  observations.value.filter((point) => Number.isFinite(point.value)).at(-1),
)
const available = computed(() => Boolean(latest.value))
const selectionLabel = computed(() => {
  if (!props.selection || !props.selectionLabel) return ''
  const { epoch, optimizerStep } = props.selection
  return [
    props.selectionLabel,
    epoch === undefined ? '' : `epoch ${epoch}`,
    props.axis === 'step' && optimizerStep !== undefined
      ? `step ${optimizerStep.toLocaleString()}`
      : '',
  ]
    .filter(Boolean)
    .join(' · ')
})
const selectionValue = computed(() =>
  props.selection?.value === undefined
    ? ''
    : formatMetric(props.selection.value, props.metric.unit),
)
const legend = computed(() =>
  [humanLabel(props.metric.split), humanLabel(props.metric.reduction)].filter(Boolean).join(' · '),
)
const accessibleSummary = computed(() => {
  if (props.comparison)
    return (
      title.value +
      ' by ' +
      axisLabel.value.toLowerCase() +
      '. ' +
      props.comparison.map((series) => series.label).join(', ')
    )
  const latestValue = formatMetric(latest.value?.value, props.metric.unit)
  return `${title.value} by ${axisLabel.value.toLowerCase()}. Latest recorded value ${latestValue}. ${selectionLabel.value}`.trim()
})

type PlotPoint = { x: number; y: number | null; point?: TrainingMetricPoint }
function plot(
  source: readonly TrainingMetricPoint[],
  events: readonly TrainingDiagnosticEvent[],
): PlotPoint[] {
  const points: PlotPoint[] = []
  const gaps = events
    .filter((gap) => !gap.metricKey || gap.metricKey === props.metric.key)
    .slice()
    .sort((a, b) => (a.sequence < b.sequence ? -1 : 1))
  let gapIndex = 0
  let afterGap = false
  for (const point of source) {
    const x = Number(coordinate(point, props.axis))
    if (!Number.isSafeInteger(x)) {
      afterGap = true
      continue
    }
    while (gaps[gapIndex] && gaps[gapIndex]!.sequence < point.sequence) {
      gapIndex++
      afterGap = true
    }
    if (afterGap && points.length) points.push({ x, y: null })
    afterGap = false
    points.push({ x, y: Number.isFinite(point.value) ? point.value! : null, point })
  }
  return points
}
const chartLines = computed(
  () =>
    props.comparison?.map((line) => ({
      ...line,
      data: plot(line.points, line.gaps),
    })) ?? [{ label: title.value, color: '', dash: [], data: plot(props.points, props.gaps) }],
)

function axisValue(value: number) {
  if (props.axis === 'elapsed' && Math.round(value) % 1000) return Math.round(value) / 1000 + 's'
  return props.axis === 'elapsed'
    ? formatDuration(BigInt(Math.max(0, Math.round(value))))
    : value.toLocaleString()
}

const checkpointMarker: Plugin<'line'> = {
  id: 'training-checkpoint-marker',
  afterDatasetsDraw({ ctx, chartArea, scales }) {
    const scale = scales.x
    const selected = props.selection
    const hasElapsed = Boolean(
      selected?.elapsedMs || selected?.recordedAt || selected?.optimizerStep !== undefined,
    )
    const value =
      selected && (props.axis !== 'elapsed' || hasElapsed)
        ? coordinate(selected, props.axis)
        : undefined
    if (!selectionLabel.value || !scale || value === undefined) return
    const x = scale.getPixelForValue(Number(value))
    if (x < chartArea.left || x > chartArea.right) return
    const colors = palette()
    ctx.save()
    ctx.strokeStyle = colors.primary
    ctx.globalAlpha = 0.6
    ctx.setLineDash([2, 4])
    ctx.beginPath()
    ctx.moveTo(x, chartArea.top)
    ctx.lineTo(x, chartArea.bottom)
    ctx.stroke()
    ctx.globalAlpha = 1
    ctx.setLineDash([])
    ctx.font = '10px system-ui, sans-serif'
    const label = selectionLabel.value
    const width = ctx.measureText(label).width + 12
    const labelX = Math.max(chartArea.left, Math.min(x - width / 2, chartArea.right - width))
    ctx.fillStyle = colors.subtle
    ctx.beginPath()
    ctx.roundRect(labelX, chartArea.top + 3, width, 20, 4)
    ctx.fill()
    ctx.fillStyle = colors.primary
    ctx.fillText(label, labelX + 6, chartArea.top + 16)
    const y = selected?.value === undefined ? undefined : scales.y?.getPixelForValue(selected.value)
    if (y !== undefined && y >= chartArea.top && y <= chartArea.bottom) {
      ctx.lineWidth = 2
      ctx.fillStyle = colors.surface
      ctx.strokeStyle = colors.line
      ctx.beginPath()
      ctx.arc(x, y, 3.5, 0, Math.PI * 2)
      ctx.fill()
      ctx.stroke()
    }
    ctx.restore()
  },
}

let chart: Chart<'line', PlotPoint[]> | undefined
let themeObserver: MutationObserver | undefined
function palette() {
  const styles = getComputedStyle(canvas.value ?? document.documentElement)
  const color = (name: string) => styles.getPropertyValue(name).trim()
  return {
    line: color('--chart-line'),
    muted: color('--color-muted'),
    grid: color('--color-border'),
    primary: color('--color-primary'),
    subtle: color('--color-subtle'),
    surface: color('--color-surface'),
    text: color('--color-text'),
  }
}

function chartOptions(): ChartOptions<'line'> {
  const { muted, grid, surface, text } = palette()
  return {
    responsive: true,
    maintainAspectRatio: false,
    animation: false,
    parsing: false,
    spanGaps: false,
    interaction: { mode: 'nearest', intersect: false },
    layout: { padding: { right: 4, top: 8 } },
    scales: {
      x: {
        type: 'linear',
        min: props.axisMin,
        max: props.axisMax,
        grid: { display: false },
        border: { display: false },
        ticks: {
          color: muted,
          maxTicksLimit: 6,
          precision: 0,
          font: { size: 10 },
          callback: (value) => axisValue(Number(value)),
        },
        title: { display: true, text: axisLabel.value, color: muted, font: { size: 10 } },
      },
      y: {
        min: props.valueMin,
        max: props.valueMax,
        border: { display: false },
        grid: { color: grid, drawTicks: false },
        ticks: {
          color: muted,
          maxTicksLimit: 5,
          padding: 8,
          font: { size: 10 },
          callback: (value) =>
            formatMetric(Number(value), displayUnit.value === '%' ? 'fraction' : ''),
        },
        title: { display: false },
      },
    },
    plugins: {
      tooltip: {
        backgroundColor: surface,
        titleColor: text,
        bodyColor: text,
        borderColor: grid,
        borderWidth: 1,
        callbacks: {
          title: (items) => `${axisLabel.value} · ${axisValue(items[0]?.parsed.x ?? 0)}`,
          label: ({ raw, dataset }) => {
            const { point } = raw as PlotPoint
            return [
              ...(props.comparison ? [dataset.label ?? ''] : []),
              formatMetric(point?.value, props.metric.unit, true),
              ...(point?.count === undefined
                ? []
                : [`Support: ${point.count.toLocaleString()} ${props.metric.countUnit}`.trim()]),
              ...(point?.windowStartElapsedMs === undefined
                ? []
                : [`Window: ${point.windowStartElapsedMs}–${point.elapsedMs} ms`]),
              ...(point?.weightSum === undefined ? [] : [`Weight sum: ${point.weightSum}`]),
            ]
          },
        },
      },
    },
  }
}

function render() {
  if (!canvas.value || !available.value) {
    chart?.destroy()
    chart = undefined
    return
  }
  const { line } = palette()
  const data = {
    datasets: chartLines.value.map(({ label, color, dash, data: points }) => {
      const stroke = color ? getComputedStyle(canvas.value!).getPropertyValue(color).trim() : line
      return {
        label,
        data: points,
        borderColor: stroke,
        backgroundColor: stroke,
        borderDash: dash,
        borderWidth: 2,
        clip: 6,
        pointRadius: points.map((point, index) =>
          point.y !== null &&
          !Number.isFinite(points[index - 1]?.y) &&
          !Number.isFinite(points[index + 1]?.y)
            ? 3
            : 0,
        ),
        pointHoverRadius: 5,
        tension: 0,
      }
    }),
  }
  const options = chartOptions()
  if (!chart)
    chart = new Chart(canvas.value, { type: 'line', data, options, plugins: [checkpointMarker] })
  else {
    chart.data = data
    chart.options = options
    chart.update('none')
  }
}

onMounted(() => {
  render()
  themeObserver = new MutationObserver(render)
  themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] })
  themeObserver.observe(document.body, { attributes: true, attributeFilter: ['class'] })
})
watch(
  [
    chartLines,
    () => props.valueMin,
    () => props.valueMax,
    canvas,
    axisLabel,
    () => props.metric,
    () => props.axisMin,
    () => props.axisMax,
    () => props.selection,
    selectionLabel,
  ],
  render,
  { flush: 'post' },
)
onScopeDispose(() => {
  themeObserver?.disconnect()
  chart?.destroy()
})
</script>

<template>
  <section
    class="chart-panel"
    :class="{ 'online-chart': online, 'validation-chart': validation }"
    :aria-labelledby="id"
  >
    <div class="chart-heading">
      <div>
        <h3 :id="id">{{ title }}</h3>
        <p v-if="displayUnit || direction" class="chart-description">
          {{ [displayUnit, direction.toLowerCase()].filter(Boolean).join(' · ') }}
        </p>
      </div>
      <div v-if="latest && !comparison" class="chart-latest">
        <strong>{{ formatMetric(latest.value, metric.unit) }}</strong>
        <span>Latest</span>
      </div>
    </div>
    <details v-if="!comparison && Object.keys(metric.parameters).length" class="chart-definition">
      <summary>Metric definition</summary>
      <dl>
        <template v-for="(value, key) in metric.parameters" :key="key">
          <dt>{{ humanLabel(key) }}</dt>
          <dd>{{ value }}</dd>
        </template>
      </dl>
    </details>
    <div v-if="available" class="plot">
      <canvas ref="canvas" role="img" :aria-label="accessibleSummary" />
    </div>
    <p v-else class="empty-chart">No recorded values in this range.</p>
    <div v-if="!comparison && (legend || selectionLabel || online)" class="chart-footer">
      <span v-if="legend" class="chart-legend"> <span aria-hidden="true" />{{ legend }} </span>
      <span v-if="selectionLabel">
        {{ selectionLabel }}<template v-if="selectionValue"> · {{ selectionValue }}</template>
      </span>
      <span v-else-if="online">Independent of validation metric</span>
    </div>
  </section>
</template>

<style scoped>
.chart-panel {
  --chart-line: var(--color-primary);
  min-width: 0;
  padding: 0.8rem 1.05rem 0;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
}
.validation-chart {
  --chart-line: var(--color-info);
}
.dark .validation-chart {
  --chart-line: var(--color-accent);
}
.online-chart {
  --chart-line: var(--color-rust);
}
.chart-heading,
.chart-footer {
  display: flex;
  gap: 0.5rem 1rem;
  align-items: center;
  flex-wrap: wrap;
  justify-content: space-between;
}
.chart-heading h3 {
  margin: 0;
  font-size: 0.8rem;
}
.chart-footer,
.chart-description,
.empty-chart,
.chart-latest span {
  color: var(--color-muted);
}
.chart-description {
  margin: 0.25rem 0 0;
  font-size: 0.72rem;
}
.chart-footer {
  margin-inline: -1.05rem;
  padding: 0.35rem 1.05rem;
  border-top: 1px solid var(--color-border);
  font-size: 0.7rem;
}
.chart-legend {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
}
.chart-legend span {
  width: 0.8rem;
  height: 2px;
  background: var(--chart-line);
}
.chart-latest {
  display: grid;
  gap: 0.15rem;
  text-align: end;
}
.chart-latest strong {
  font-size: 1.4rem;
  line-height: 1;
}
.chart-latest span {
  font-size: 0.7rem;
}
.chart-definition {
  margin-top: 0.25rem;
  font-size: 0.72rem;
}
.chart-definition summary {
  cursor: pointer;
}
.chart-definition dl {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 0.25rem 0.65rem;
}
.chart-definition dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.plot {
  position: relative;
  height: 200px;
  margin-top: 0.5rem;
}
.empty-chart {
  padding-block: 3rem;
  text-align: center;
}
</style>
