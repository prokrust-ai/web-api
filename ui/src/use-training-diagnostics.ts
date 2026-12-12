import { Code, ConnectError } from '@connectrpc/connect'
import { onScopeDispose, ref, shallowRef, toValue, watch, type MaybeRefOrGetter } from 'vue'
import { errorText, options, session, training } from './api'
import { phaseIsTerminal, type TrainingAxis, type TrainingRange } from './training-diagnostics'
import type {
  TrainingDiagnosticEvent,
  TrainingDiagnosticScope,
  TrainingDiagnosticsSummaryResponse,
  TrainingMetricSeriesResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

type Scope = Pick<
  TrainingDiagnosticScope,
  'resourceKind' | 'namespace' | 'name' | 'uid' | 'attemptUid'
>
type MetricQuery = TrainingRange & { axis: TrainingAxis; metricKeys: string[] }
type CommittedResponse = { resourceUid: string; attemptUid: string; revision: bigint }
const pollInterval = 5000
const maxPoints = 2000
const maxTerminalReads = 5
const exportLimit = 32 * 1024 * 1024

function identityMatches(scope: Scope, result: CommittedResponse) {
  if (
    result.resourceUid !== scope.uid ||
    (scope.attemptUid && result.attemptUid !== scope.attemptUid)
  )
    throw new Error('Training diagnostics identity changed. Refresh to check the selected attempt.')
}

function mergeSequence<T extends { sequence: bigint }>(before: T[], after: T[]) {
  const bySequence = new Map([...before, ...after].map((record) => [record.sequence, record]))
  return [...bySequence.values()].sort((a, b) => (a.sequence < b.sequence ? -1 : 1))
}

export function useTrainingDiagnostics(config: {
  scope: MaybeRefOrGetter<Scope>
  resourcePhase: MaybeRefOrGetter<string>
  trainingRunUid: MaybeRefOrGetter<string>
  metricQuery: (summary: TrainingDiagnosticsSummaryResponse | undefined) => MetricQuery
}) {
  const summary = shallowRef<TrainingDiagnosticsSummaryResponse>()
  const series = shallowRef<TrainingMetricSeriesResponse>()
  const events = shallowRef<TrainingDiagnosticEvent[]>([])
  const busy = ref(false)
  const error = ref('')
  const paused = ref(false)
  const exporting = ref(false)
  const exportError = ref('')
  const now = ref(Date.now())
  let eventCursor = ''
  let eventRevision: bigint | undefined
  let metricQueryKey = ''
  let timer: ReturnType<typeof setTimeout> | undefined
  let controller: AbortController | undefined
  let exportController: AbortController | undefined
  let failures = 0
  let terminalReads = 0
  let retriesAllowed = true

  function stop() {
    clearTimeout(timer)
    controller?.abort()
    controller = undefined
    busy.value = false
  }

  function clearHistory() {
    summary.value = undefined
    series.value = undefined
    events.value = []
    eventCursor = ''
    eventRevision = undefined
    metricQueryKey = ''
  }

  function isTerminal() {
    return (
      phaseIsTerminal(toValue(config.resourcePhase)) || phaseIsTerminal(summary.value?.phase ?? '')
    )
  }

  function shouldFollow() {
    if (paused.value || document.hidden || !retriesAllowed) return false
    const availability = summary.value?.availability
    if (availability === 'Unsupported' || availability === 'Disabled') return false
    if (!isTerminal()) return true
    return terminalReads < maxTerminalReads && (availability !== 'Sealed' || Boolean(error.value))
  }

  function schedule() {
    if (isTerminal()) terminalReads++
    if (shouldFollow())
      timer = setTimeout(() => void refresh(), Math.min(60000, pollInterval * 2 ** failures))
  }

  async function refresh(manual = false) {
    if (document.hidden || (!manual && paused.value) || controller) return
    clearTimeout(timer)
    if (manual) {
      retriesAllowed = true
      terminalReads = 0
    }
    const source = toValue(config.scope)
    if (!source.uid) return
    const active = (controller = new AbortController())
    const signal = AbortSignal.any([active.signal, AbortSignal.timeout(15000)])
    busy.value = true
    now.value = Date.now()
    try {
      const previous = summary.value
      const conditional = source.attemptUid && source.attemptUid === previous?.attemptUid
      const response = await training.getTrainingDiagnosticsSummary(
        {
          scope: source,
          ifRevision: conditional ? previous.revision : undefined,
          ifStateToken: conditional ? previous.stateToken : undefined,
        },
        options(signal),
      )
      if (active.signal.aborted) return
      identityMatches(source, response)
      const expectedRun = toValue(config.trainingRunUid)
      if (expectedRun && response.trainingRunUid !== expectedRun)
        throw new Error('The diagnostics do not match the producing run.')
      if (
        response.notModified &&
        (!previous ||
          response.revision !== previous.revision ||
          response.attemptUid !== previous.attemptUid)
      )
        throw new Error('The diagnostics revision did not match the cached attempt.')
      const current = response.notModified ? previous! : response
      if (current.attemptUid === previous?.attemptUid && current.revision < previous.revision)
        throw new Error('The committed diagnostics revision moved backwards.')
      if (previous && current.attemptUid !== previous.attemptUid) clearHistory()
      summary.value = current
      if (['Live', 'Sealed', 'Partial'].includes(current.availability) && current.attemptUid) {
        const scope = { ...source, attemptUid: current.attemptUid }
        const query = config.metricQuery(current)
        const queryKey = queryIdentity(query)
        const newestSeries = series.value
        const readSeries =
          query.metricKeys.length > 0 &&
          (metricQueryKey !== queryKey || !newestSeries || newestSeries.revision < current.revision)
        const readEvents = eventRevision === undefined || eventRevision < current.revision
        const [seriesResult, eventResult] = await Promise.allSettled([
          readSeries
            ? loadSeries(
                scope,
                current.revision,
                query,
                metricQueryKey === queryKey ? newestSeries : undefined,
                signal,
              )
            : undefined,
          readEvents ? loadEvents(scope, current.revision, signal) : undefined,
        ])
        if (active.signal.aborted) return
        const points = seriesResult.status === 'fulfilled' ? seriesResult.value : undefined
        if (points) {
          series.value = points
          metricQueryKey = queryKey
        }
        const milestones = eventResult.status === 'fulfilled' ? eventResult.value : undefined
        if (milestones) {
          events.value = mergeSequence(
            milestones.append ? events.value : [],
            milestones.events,
          ).slice(-100)
          eventCursor = milestones.cursor
          eventRevision = milestones.revision
        }
        if (seriesResult.status === 'rejected') throw seriesResult.reason
        if (eventResult.status === 'rejected') throw eventResult.reason
      }
      failures = 0
      error.value = ''
    } catch (cause) {
      if (active.signal.aborted) return
      const failure = ConnectError.from(cause)
      if ([Code.PermissionDenied, Code.Unauthenticated, Code.NotFound].includes(failure.code)) {
        clearHistory()
        retriesAllowed = false
      }
      if (failure.code === Code.Unimplemented) {
        clearHistory()
        retriesAllowed = false
        error.value = 'This Web API version does not support training diagnostics.'
      } else {
        error.value = errorText(cause)
      }
      failures = Math.min(failures + 1, 4)
    } finally {
      if (controller === active) {
        controller = undefined
        busy.value = false
        schedule()
      }
    }
  }

  async function loadSeries(
    scope: Scope,
    revision: bigint,
    query: MetricQuery,
    previous: TrainingMetricSeriesResponse | undefined,
    signal: AbortSignal,
  ) {
    async function read(cursor = '') {
      const response = await training.getTrainingMetricSeries(
        { scope, ...query, maxPoints, cursor },
        options(signal),
      )
      identityMatches(scope, response)
      return response
    }

    if (previous?.cursor && !previous.downsampled && !previous.hasMore) {
      const next = await read(previous.cursor)
      if (!next.resync && next.revision >= revision && !next.downsampled && !next.hasMore) {
        const merged = query.metricKeys.flatMap((key) => {
          const prior = previous.series.find((entry) => entry.key === key)
          const incoming = next.series.find((entry) => entry.key === key)
          if (!prior || !incoming) return prior ? [prior] : incoming ? [incoming] : []
          return [{ ...incoming, points: mergeSequence(prior.points, incoming.points) }]
        })
        const gaps = mergeSequence(previous.gaps, next.gaps)
        if (merged.every((entry) => entry.points.length <= maxPoints) && gaps.length <= maxPoints)
          return { ...next, series: merged, gaps }
      }
    }

    const overview = await read()
    if (overview.resync || overview.revision < revision)
      throw new Error('The recorded metric series changed during the read. Refresh to catch up.')
    return overview
  }

  async function loadEvents(scope: Scope, revision: bigint, signal: AbortSignal) {
    const initialCursor = eventCursor
    let cursor = initialCursor
    let append = Boolean(initialCursor)
    let collected: TrainingDiagnosticEvent[] = []
    // Bound per-refresh work. An extensive gap can still recover on the next refresh.
    for (let i = 0; i < 3; i++) {
      const page = await training.getTrainingDiagnosticEvents(
        { scope, cursor, limit: 100 },
        options(signal),
      )
      identityMatches(scope, page)
      if (page.resync) {
        if (!cursor) break
        cursor = ''
        append = false
        collected = []
        continue
      }
      if (page.revision < revision)
        throw new Error('The recorded events changed during the read. Refresh to catch up.')
      collected.push(...page.events)
      if (!page.hasMore)
        return { events: collected, cursor: page.cursor, revision: page.revision, append }
      if (!page.cursor || page.cursor === cursor) break
      cursor = page.cursor
      if (i === 2) return { events: collected, cursor, revision: undefined, append }
    }
    throw new Error('The training event history could not be synchronized.')
  }

  async function exportHistory() {
    const current = summary.value
    if (!current?.attemptUid || exporting.value) return
    const scope = { ...toValue(config.scope), attemptUid: current.attemptUid }
    const active = (exportController = new AbortController())
    exporting.value = true
    exportError.value = ''
    try {
      const pages: Uint8Array<ArrayBuffer>[] = []
      const encoder = new TextEncoder()
      let cursor = ''
      let size = 0
      let revision: bigint | undefined
      for (let i = 0; i < 128; i++) {
        const page = await training.exportTrainingDiagnostics(
          { scope, cursor },
          options(AbortSignal.any([active.signal, AbortSignal.timeout(15000)])),
        )
        if (active.signal.aborted) return
        identityMatches(scope, page)
        revision ??= page.revision
        if (page.resync || revision !== page.revision)
          throw new Error('The export revision expired. Retry to download a current snapshot.')
        const bytes = encoder.encode(page.jsonl)
        size += bytes.byteLength
        if (size > exportLimit) throw new Error('The raw export exceeds the 32 MiB limit.')
        pages.push(bytes)
        if (!page.hasMore) {
          const link = document.createElement('a')
          const url = URL.createObjectURL(new Blob(pages, { type: 'application/x-ndjson' }))
          link.href = url
          link.download = `${scope.name}-${scope.attemptUid}.jsonl`
          link.click()
          setTimeout(() => URL.revokeObjectURL(url), 1000)
          return
        }
        if (!page.cursor || page.cursor === cursor)
          throw new Error('The export continuation was invalid.')
        cursor = page.cursor
      }
      throw new Error('The raw export exceeds the page limit.')
    } catch (cause) {
      if (!active.signal.aborted) exportError.value = errorText(cause)
    } finally {
      if (exportController === active) {
        exportController = undefined
        exporting.value = false
      }
    }
  }

  function queryIdentity(query: MetricQuery) {
    return [query.axis, query.from, query.to, ...query.metricKeys].join('\n')
  }

  function togglePause() {
    paused.value = !paused.value
    if (paused.value) stop()
    else void refresh(true)
  }

  function visibility() {
    if (document.hidden) stop()
    else if (shouldFollow()) void refresh()
  }

  watch(
    () => {
      const { resourceKind, namespace, name, uid, attemptUid } = toValue(config.scope)
      return [session.epoch, resourceKind, namespace, name, uid, attemptUid].join('\n')
    },
    (next, previous) => {
      // Canonicalizing a link to the attempt we just loaded preserves the active view.
      if (previous && next === `${previous}${summary.value?.attemptUid || ''}`) return
      stop()
      exportController?.abort()
      exportController = undefined
      exporting.value = false
      exportError.value = ''
      clearHistory()
      paused.value = false
      failures = 0
      terminalReads = 0
      retriesAllowed = true
      error.value = ''
      void refresh()
    },
    { immediate: true },
  )
  watch(
    () => queryIdentity(config.metricQuery(undefined)),
    () => {
      stop()
      series.value = undefined
      metricQueryKey = ''
      void refresh(true)
    },
  )
  watch(
    () => toValue(config.resourcePhase),
    (next, previous) => {
      if (phaseIsTerminal(next) && !phaseIsTerminal(previous)) {
        stop()
        terminalReads = 0
        void refresh()
      }
    },
  )
  document.addEventListener('visibilitychange', visibility)
  onScopeDispose(() => {
    document.removeEventListener('visibilitychange', visibility)
    stop()
    exportController?.abort()
  })

  return {
    summary,
    series,
    events,
    busy,
    error,
    paused,
    now,
    exporting,
    exportError,
    togglePause,
    refresh,
    exportHistory,
  }
}
