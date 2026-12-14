import { computed, onScopeDispose, ref, shallowRef, watch, type ComputedRef } from 'vue'
import { useRoute } from 'vue-router'
import type {
  Resource,
  TrainingDiagnosticsSummaryResponse,
  TrainingMetricSeriesResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { training, session, options, errorText } from './api'
import { coordinate, phaseIsTerminal } from './training-diagnostics'
import { compatible, studyAxes, studyMetrics, type StudyTrial } from './study-comparison'

type History = {
  summary?: TrainingDiagnosticsSummaryResponse
  series?: TrainingMetricSeriesResponse
  metric?: string
  axis?: string
  error?: string
}

// Summary and series share two artifact slots. Even a large study never
// submits more than two simultaneous reads or fetches full JSONL histories.
async function readPairs<T>(items: T[], signal: AbortSignal, read: (item: T) => Promise<void>) {
  let index = 0
  async function worker() {
    while (!signal.aborted && index < items.length) await read(items[index++]!)
  }
  await Promise.all([worker(), worker()])
}

export function useStudyComparison(
  study: ComputedRef<Resource>,
  trials: ComputedRef<StudyTrial[]>,
) {
  const route = useRoute()
  const histories = shallowRef(new Map<string, History>())
  const busy = ref(false)
  const summaries = computed(() =>
    [...histories.value.values()].flatMap(({ summary }) => (summary ? [summary] : [])),
  )
  const metrics = computed(() => studyMetrics(summaries.value, String(study.value.spec?.objective)))
  const metric = computed(
    () => metrics.value.find((m) => m.key === route.query.metric) ?? metrics.value[0],
  )
  const axes = computed(() => studyAxes(summaries.value, metric.value))
  const axis = computed(
    () => (axes.value.find((a) => a.value === route.query.axis) ?? axes.value[0])?.value,
  )
  const hidden = ref(document.hidden)
  const manual = ref(0)
  const identity = computed(() =>
    [session.epoch, study.value.namespace, study.value.uid].join('\n'),
  )
  const trialKey = computed(() =>
    JSON.stringify([study.value.status?.phase, trials.value.map((t) => [t.run, t.phase])]),
  )
  const visibility = () => (hidden.value = document.hidden)
  document.addEventListener('visibilitychange', visibility)
  onScopeDispose(() => document.removeEventListener('visibilitychange', visibility))

  watch(
    [identity, trialKey, () => route.query.metric, () => route.query.axis, hidden, manual],
    ([id], old, cleanup) => {
      if (id !== old[0]) histories.value = new Map()
      busy.value = false
      if (hidden.value || !study.value.uid) return
      const { namespace } = study.value
      const tasks = trials.value.flatMap((t) =>
        t.run ? [{ ...t.run, resourceKind: 'TrainingRun', namespace }] : [],
      )
      const controller = new AbortController()
      const signal = controller.signal
      const callOptions = () => options(AbortSignal.any([signal, AbortSignal.timeout(15000)]))
      let timer: ReturnType<typeof setTimeout>
      let attempts = 0
      cleanup(() => {
        controller.abort()
        clearTimeout(timer)
      })
      async function load() {
        busy.value = true
        const next = new Map<string, History>()
        await readPairs(tasks, signal, async (scope) => {
          const previous = histories.value.get(scope.uid)
          if (previous?.summary?.availability === 'Sealed') {
            next.set(scope.uid, { ...previous, error: undefined })
            return
          }
          try {
            const summary = await training.getTrainingDiagnosticsSummary({ scope }, callOptions())
            if (summary.resourceUid !== scope.uid || summary.trainingRunUid !== scope.uid)
              throw new Error('Trial diagnostics identity changed.')
            if (
              previous?.summary &&
              summary.attemptUid === previous.summary.attemptUid &&
              summary.revision < previous.summary.revision
            )
              throw new Error('Trial history changed during the read.')
            next.set(scope.uid, {
              summary,
              ...(previous?.summary?.attemptUid === summary.attemptUid
                ? { metric: previous.metric, axis: previous.axis, series: previous.series }
                : {}),
            })
          } catch (cause) {
            next.set(scope.uid, { error: errorText(cause) })
          }
        })
        if (signal.aborted) return
        histories.value = new Map(tasks.map(({ uid }) => [uid, next.get(uid)!]))
        const selected = metric.value,
          x = axis.value
        if (selected && x)
          await readPairs(tasks, signal, async (scope) => {
            const history = next.get(scope.uid)!
            const current = history.summary
            if (
              !current?.attemptUid ||
              !['Live', 'Sealed', 'Partial'].includes(current.availability) ||
              !compatible(current, selected) ||
              !current.axes.includes(x) ||
              (history.series &&
                history.series.revision >= current.revision &&
                history.metric === selected.key &&
                history.axis === x)
            )
              return
            try {
              const response = await training.getTrainingMetricSeries(
                {
                  scope: { ...scope, attemptUid: current.attemptUid },
                  metricKeys: [selected.key],
                  axis: x,
                  maxPoints: 500,
                },
                callOptions(),
              )
              if (
                response.resourceUid !== scope.uid ||
                response.attemptUid !== current.attemptUid ||
                response.revision < current.revision ||
                response.resync
              )
                throw new Error('Trial history changed during the read.')
              next.set(scope.uid, {
                summary: current,
                metric: selected.key,
                axis: x,
                series: response,
              })
            } catch (cause) {
              next.set(scope.uid, { summary: current, error: errorText(cause) })
            }
          })
        if (signal.aborted) return
        histories.value = new Map(tasks.map(({ uid }) => [uid, next.get(uid)!]))
        busy.value = false
        attempts++
        const active = !phaseIsTerminal(String(study.value.status?.phase))
        const settling = [...next.values()].some((h) =>
          ['Live', 'Pending'].includes(h.summary?.availability || ''),
        )
        if (active || (settling && attempts < 5)) timer = setTimeout(load, 5000)
      }
      void load()
    },
    { immediate: true },
  )

  const rows = computed(() =>
    trials.value.map((trial) => {
      const history = histories.value.get(trial.id)
      const current = history?.summary
      const selected = metric.value,
        x = axis.value
      const series =
        history?.metric === selected?.key && history?.axis === x ? history?.series : undefined
      const points = series?.series.find((item) => item.key === selected?.key)?.points ?? []
      const plotted = Boolean(
        x &&
        points.some(
          (point) =>
            Number.isSafeInteger(Number(coordinate(point, x))) && Number.isFinite(point.value),
        ),
      )
      function status() {
        if (!trial.run) return trial.phase === 'Planned' ? '' : 'Missing run identity'
        if (history?.error) return history.error
        if (!current) return 'Loading…'
        if (current.availability === 'Pending') return 'Waiting for metrics'
        if (current.availability === 'NotRecorded') return 'No history recorded'
        if (current.availability === 'Disabled') return 'Recording disabled'
        if (current.availability === 'Unsupported') return 'Unsupported history'
        if (!current.attemptUid || !['Live', 'Sealed', 'Partial'].includes(current.availability))
          return 'History unavailable'
        if (!selected || !compatible(current, selected)) return 'No matching metric'
        if (!x || !current.axes.includes(x)) return 'Axis unavailable'
        if (!series && busy.value) return 'Loading…'
        const partial =
          current.availability === 'Partial' || current.incomplete || series?.gaps.length
        return [
          !plotted ? 'No recorded values' : '',
          partial ? 'Partial history' : '',
          series?.hasMore ? 'Truncated' : series?.downsampled ? 'Downsampled' : '',
        ]
          .filter(Boolean)
          .join(' · ')
      }
      return { trial, points, gaps: series?.gaps ?? [], plotted, status: status() }
    }),
  )
  return { metrics, metric, axes, axis, rows, busy, refresh: () => manual.value++ }
}
