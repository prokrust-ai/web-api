import { computed, onScopeDispose, ref, shallowRef, watch, type ComputedRef } from 'vue'
import { useRoute } from 'vue-router'
import type {
  Resource,
  TrainingDiagnosticsSummaryResponse,
  TrainingMetricSeriesResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { training, session, options, errorText } from './api'
import { coordinate, phaseIsTerminal } from './training-diagnostics'
import {
  compatible,
  studyAxes,
  studyMetrics,
  validationDescriptors,
  validationScores,
  rankingComparisons,
  type StudyTrial,
} from './study-comparison'

type History = {
  summary?: TrainingDiagnosticsSummaryResponse
  series?: TrainingMetricSeriesResponse
  validation?: ReturnType<typeof validationScores>
  metric?: string
  axis?: string
  error?: string
}

// Summaries, series and reports share two artifact slots. Even a large study never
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
  const completed = computed(() =>
    trials.value.flatMap((t) => (t.run && t.phase === 'Succeeded' ? [t.run] : [])),
  )
  const descriptors = computed(() =>
    validationDescriptors(
      completed.value.flatMap(({ uid }) => histories.value.get(uid)?.summary ?? []),
      String(study.value.spec?.objective),
    ),
  )
  const validationMetrics = computed(() => [
    ...descriptors.value.flatMap((item) => {
      const scores = new Map<string, number>()
      for (const { uid } of completed.value) {
        const history = histories.value.get(uid)
        const score = history?.validation?.scores.get(item.key)
        if (score !== undefined && history?.summary && compatible(history.summary, item))
          scores.set(uid, score)
      }
      if (scores.size < 2) return []
      // Some trainers also write their ranking objective into the generic secondary slot.
      if (
        item.key === 'final/validation/secondary' &&
        trials.value.every((t) => !scores.has(t.id) || scores.get(t.id) === t.score)
      )
        return []
      return [
        {
          key: item.key,
          label: item.label || item.key,
          maximize: item.direction.toLowerCase() === 'maximize',
          scores,
        },
      ]
    }),
    ...rankingComparisons(
      completed.value.map(({ uid }) => ({
        uid,
        ranking: histories.value.get(uid)?.validation?.ranking,
      })),
      String(study.value.spec?.objective),
    ),
  ])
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
        // Keep trial order stable when equally common metric definitions tie.
        const publish = () => {
          histories.value = new Map(tasks.map(({ uid }) => [uid, next.get(uid)!]))
        }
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
              validation:
                previous?.summary?.finalReportDigest === summary.finalReportDigest
                  ? previous?.validation
                  : undefined,
              ...(previous?.summary?.attemptUid === summary.attemptUid
                ? { metric: previous.metric, axis: previous.axis, series: previous.series }
                : {}),
            })
          } catch (cause) {
            next.set(scope.uid, { error: errorText(cause) })
          }
        })
        if (signal.aborted) return
        publish()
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
                ...history,
                metric: selected.key,
                axis: x,
                series: response,
              })
            } catch (cause) {
              next.set(scope.uid, { ...history, series: undefined, error: errorText(cause) })
            }
          })
        if (signal.aborted) return
        publish()
        if (completed.value.length) {
          await readPairs(completed.value, signal, async ({ uid, name }) => {
            const history = next.get(uid)!
            const summary = history.summary
            if (
              history.validation ||
              !summary?.finalReportDigest ||
              !(
                descriptors.value.some((item) => compatible(summary, item)) ||
                summary.descriptors.some((m) => m.key === 'final/validation/ndcg_at_k')
              )
            )
              return
            try {
              const report = await training.getTrainingRunReport(
                { namespace, uid, name },
                callOptions(),
              )
              next.set(uid, { ...history, validation: validationScores(summary, report) })
            } catch {
              // A missing optional report must not erase a trial's score or curve.
              next.set(uid, { ...history, validation: { scores: new Map(), ranking: undefined } })
            }
          })
          if (signal.aborted) return
          publish()
        }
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
        if (!current) return trial.score === undefined ? 'Loading…' : ''
        if (
          trial.score !== undefined &&
          ['NotRecorded', 'Disabled', 'Unsupported'].includes(current.availability)
        )
          return ''
        if (current.availability === 'Pending') return 'Waiting for metrics'
        if (current.availability === 'NotRecorded') return 'No history recorded'
        if (current.availability === 'Disabled') return 'Recording disabled'
        if (current.availability === 'Unsupported') return 'Unsupported history'
        if (!current.attemptUid || !['Live', 'Sealed', 'Partial'].includes(current.availability))
          return 'History unavailable'
        if (!selected || !compatible(current, selected)) return 'No matching metric'
        if (!x || !current.axes.includes(x)) return 'Axis unavailable'
        if (!series && busy.value) return trial.score === undefined ? 'Loading…' : ''
        const partial =
          current.availability === 'Partial' || current.incomplete || series?.gaps.length
        return [
          !plotted && trial.score === undefined ? 'No recorded values' : '',
          partial ? 'Partial history' : '',
          series?.hasMore ? 'Truncated' : series?.downsampled ? 'Downsampled' : '',
        ]
          .filter(Boolean)
          .join(' · ')
      }
      return {
        trial,
        points,
        gaps: series?.gaps ?? [],
        plotted,
        status: status(),
        ranking: history?.validation?.ranking,
      }
    }),
  )
  function refresh() {
    for (const history of histories.value.values())
      if (!history.validation?.scores.size) history.validation = undefined
    manual.value++
  }
  function rankingK(key: string) {
    const ks = new Set(
      summaries.value.flatMap((s) =>
        s.descriptors
          .filter((m) => m.key === 'final/' + key && m.parameters.k)
          .map((m) => m.parameters.k),
      ),
    )
    return ks.size === 1 ? [...ks][0] : ks.size === 0 ? undefined : 'K'
  }
  const iterative = computed(() => summaries.value.some((s) => Number(s.completedEpochs) > 0))
  return {
    metrics,
    metric,
    axes,
    axis,
    rows,
    busy,
    refresh,
    validationMetrics,
    iterative,
    rankingK,
  }
}
