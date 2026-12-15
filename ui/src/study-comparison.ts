import type {
  Resource,
  TrainingDiagnosticsSummaryResponse,
  TrainingMetricDescriptor,
  TrainingMetricPoint,
  TrainingReportResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { array, field, object, text } from './resources'
import { constraintMetrics, temporalObjectives } from './study-constraints'
import { metricColumns, rankingPopulation } from './report-metrics'
import { axes, coordinate, metricGroup, type TrainingAxis } from './training-diagnostics'

const objectives: Record<string, { label: string; maximize: boolean; keys: string[] }> = {
  ...Object.fromEntries(
    temporalObjectives.map(({ key, label }) => [key, { label, maximize: true, keys: [] }]),
  ),
  ValidationNdcgAtK: { label: 'NDCG@K', maximize: true, keys: ['ndcgatk'] },
  ValidationRecallAtK: { label: 'Recall@K', maximize: true, keys: ['recallatk'] },
  ValidationMae: { label: 'MAE', maximize: false, keys: ['mae', 'secondary'] },
  ValidationMse: { label: 'MSE', maximize: false, keys: ['mse', 'objective', 'loss'] },
  ValidationLoss: { label: 'loss', maximize: false, keys: ['loss', 'objective'] },
  ValidationAccuracy: { label: 'accuracy', maximize: true, keys: ['accuracy', 'secondary'] },
}

function resourceRef(value: unknown) {
  const { name, uid } = object(value)
  return typeof name === 'string' && name && typeof uid === 'string' && uid
    ? { name, uid }
    : undefined
}
function number(value: unknown) {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

// Use only the operator's scored trials. The model was selected from the first
// declared seed of the winning candidate, independently of plotted checkpoints.
export function studySelection(study: Resource) {
  const seeds = array(study.spec?.seeds).map(text)
  const objective = objectives[text(study.spec?.objective)]
  const constraints = array(study.spec?.constraints).map((value) => {
    const row = object(value)
    const label = constraintMetrics.find((m) => m.key === row.metric)?.label ?? text(row.metric)
    const relative = row.baseline === 'PersonalFrequency'
    const bounds = relative
      ? '≥ ' + row.minRatio + ' × personal frequency'
      : [row.min !== undefined ? '≥ ' + row.min : '', row.max !== undefined ? '≤ ' + row.max : '']
          .filter(Boolean)
          .join(' and ')
    return { label, bounds, relative }
  })
  const exclusions = array(study.status?.candidateExclusions).map(object)
  const winner = object(study.status?.winner)
  const children = array(study.status?.trials).map(object)
  const planned = array(study.status?.plannedTrials)
    .map(object)
    .filter(
      (plan) =>
        !children.some(
          (child) =>
            child.candidateIndex === plan.candidateIndex && text(child.seed) === text(plan.seed),
        ),
    )
  const trials = [...children, ...planned].map((raw, index) => {
    const candidate = number(raw.candidateIndex)
    const seed = text(raw.seed)
    const name = candidate === undefined ? 'Unknown candidate' : `Candidate ${candidate + 1}`
    const run = resourceRef(raw.trainingRun)
    return {
      candidate,
      seed,
      run,
      name,
      id: run?.uid || `missing-${index}`,
      label: `${name} · Seed ${seed}`,
      phase: text(raw.phase) || (index >= children.length ? 'Planned' : 'Pending'),
      failure: text(raw.failureCode),
      score: number(raw.validationScore),
      constraintScores: array(raw.constraintScores).map(object),
      model: resourceRef(raw.modelRef),
    }
  })
  trials.sort(
    (a, b) =>
      (a.candidate ?? Infinity) - (b.candidate ?? Infinity) ||
      seeds.indexOf(a.seed) - seeds.indexOf(b.seed),
  )
  const candidates = [...new Set(trials.map((t) => t.candidate))].map((candidate) => {
    const group = trials.filter((t) => t.candidate === candidate)
    const selected = candidate !== undefined && winner.candidateIndex === candidate
    const members = seeds.map((seed) => {
      const matching = group.filter((t) => t.seed === seed)
      const trial = matching[0]
      return matching.length === 1 && trial?.phase === 'Succeeded' && trial.model
        ? trial
        : undefined
    })
    function meanOf(get: (trial: (typeof group)[number]) => number | undefined) {
      const scores = members.map((trial) => trial && get(trial))
      return scores.length && scores.every((v) => v !== undefined)
        ? number(scores.reduce((sum, score) => sum + score, 0) / scores.length)
        : undefined
    }
    const mean = meanOf((t) => t.score)
    return {
      candidate,
      name: group[0]!.name,
      complete: members.length > 0 && members.every(Boolean) && members.length === group.length,
      reasons: array(exclusions.find((item) => item.candidateIndex === candidate)?.reasons).map(
        text,
      ),
      checks: constraints.map((constraint, i) => ({
        ...constraint,
        value: meanOf((trial) => number(trial.constraintScores[i]?.value)),
        baseline: meanOf((trial) => number(trial.constraintScores[i]?.baseline)),
      })),
      trials: group,
      selected,
      mean: selected ? (number(winner.meanValidationScore) ?? mean) : mean,
    }
  })
  candidates.sort((a, b) => {
    if (a.selected !== b.selected) return a.selected ? -1 : 1
    if (Boolean(a.reasons.length) !== Boolean(b.reasons.length)) return a.reasons.length ? 1 : -1
    if (a.mean !== undefined && b.mean !== undefined && objective && a.mean !== b.mean)
      return objective.maximize ? b.mean - a.mean : a.mean - b.mean
    if ((a.mean === undefined) !== (b.mean === undefined)) return a.mean === undefined ? 1 : -1
    return (a.candidate ?? Infinity) - (b.candidate ?? Infinity)
  })
  return {
    objective,
    constraints,
    noQualifier: object(study.status?.failure).code === 'StudyNoQualifyingCandidate',
    trials,
    candidates,
    seeds,
    model: resourceRef(winner.modelRef),
    winningRun: resourceRef(winner.trainingRun),
  }
}

export type StudyTrial = ReturnType<typeof studySelection>['trials'][number]

function signature(metric: TrainingMetricDescriptor) {
  return JSON.stringify([
    metric.key,
    metric.split.toLowerCase(),
    metric.unit,
    metric.direction,
    metric.reduction,
    metric.semantics,
    metric.countUnit,
    Object.entries(metric.parameters).sort(([a], [b]) => a.localeCompare(b)),
  ])
}

export function compatible(
  summary: TrainingDiagnosticsSummaryResponse,
  metric: TrainingMetricDescriptor,
) {
  return summary.descriptors.some((item) => signature(item) === signature(metric))
}

function commonDescriptors(
  summaries: TrainingDiagnosticsSummaryResponse[],
  include: (descriptor: TrainingMetricDescriptor) => boolean,
  minimum = 1,
) {
  const metrics = new Map<string, { descriptor: TrainingMetricDescriptor; count: number }>()
  for (const summary of summaries) {
    for (const descriptor of summary.descriptors) {
      if (!include(descriptor)) continue
      const key = signature(descriptor)
      const match = metrics.get(key)
      if (match) match.count++
      else metrics.set(key, { descriptor, count: 1 })
    }
  }
  // A key may have different definitions across versions. Keep its most common
  // definition and flag the others on their trial rows instead of mixing units.
  return [...metrics.values()]
    .filter((m) => m.count >= minimum)
    .sort((a, b) => b.count - a.count)
    .map((m) => m.descriptor)
    .filter((m, i, items) => i === items.findIndex((other) => other.key === m.key))
}

const finalPaths = new Map([
  ['final/validation/loss', 'meanLoss'],
  ['final/validation/secondary', 'secondary'],
  ...metricColumns.map(
    ({ wire, key }) => [`final/validation/${wire}`, `taskMetrics.${key}`] as const,
  ),
])

export function validationDescriptors(
  summaries: TrainingDiagnosticsSummaryResponse[],
  objective: string,
) {
  return commonDescriptors(
    summaries.filter((s) => s.finalReportDigest),
    (m) =>
      finalPaths.has(m.key) &&
      m.split.toLowerCase() === 'validation' &&
      ['maximize', 'minimize'].includes(m.direction.toLowerCase()) &&
      !objectives[objective]?.keys.includes(
        m.key.slice('final/validation/'.length).replaceAll('_', ''),
      ),
    2,
  )
}

// Cache only finite validation values from the report pinned by this attempt.
export function validationScores(
  summary: TrainingDiagnosticsSummaryResponse,
  report: TrainingReportResponse,
) {
  const scores = new Map<string, number>()
  if (
    !summary.trainingRunUid ||
    !summary.finalReportDigest ||
    summary.finalReportDigest !== report.reportDigest ||
    report.trainingRunUid !== summary.trainingRunUid
  )
    return { scores, ranking: undefined }
  const validation = field(JSON.parse(report.reportJson), 'validation')
  for (const [key, path] of finalPaths) {
    const score = number(field(validation, path))
    if (score !== undefined) scores.set(key, score)
  }
  const descriptor = summary.descriptors.find(
    (m) => m.key === 'final/validation/ndcg_at_k' && m.split.toLowerCase() === 'validation',
  )
  const ranking = rankingPopulation(field(validation, 'taskMetrics'), descriptor?.parameters.k)
  return { scores, ranking }
}

// Derived comparisons use the verified final validation split only. Keep
// different K values separate, even when histories come from older trainers.
export function rankingComparisons(
  reports: { uid: string; ranking?: ReturnType<typeof rankingPopulation> }[],
  objective: string,
) {
  const options = new Map<
    string,
    { key: string; label: string; maximize: boolean; scores: Map<string, number> }
  >()
  for (const { uid, ranking } of reports) {
    if (!ranking) continue
    const { k, temporal } = ranking
    function add(key: string, label: string, value?: number) {
      if (key === objective || value === undefined || !Number.isFinite(value)) return
      const id = 'ranking/' + k + '/' + key
      if (!options.has(id))
        options.set(id, {
          key: id,
          label: label.replace('@K', '@' + k),
          maximize: true,
          scores: new Map(),
        })
      options.get(id)!.scores.set(uid, value)
    }
    add('nonempty', 'NDCG@K on nonempty rows', ranking.nonempty)
    if (!temporal) continue
    add('difference', 'NDCG@K difference vs personal frequency', temporal.difference)
    add(
      'lift',
      'NDCG@K lift over personal frequency (%)',
      temporal.lift === undefined ? undefined : temporal.lift * 100,
    )
    for (const { key, label, group, rate } of temporalObjectives)
      add(key, label, temporal.model[group][rate])
    add('repeatHits', 'Repeat hits@K', temporal.model.repeat.hits)
    add('discoveryHits', 'Discovery hits@K', temporal.model.discovery.hits)
  }
  return [...options.values()].filter((m) => m.scores.size >= 2)
}

export function studyMetrics(summaries: TrainingDiagnosticsSummaryResponse[], objective: string) {
  function priority(metric: TrainingMetricDescriptor) {
    if (metricGroup(metric) !== 'validation') return 2
    const id = metric.key
      .toLowerCase()
      .replace(/^validation/, '')
      .replace(/[^a-z]/g, '')
    return objectives[objective]?.keys.includes(id) ? 0 : 1
  }
  return commonDescriptors(summaries, (descriptor) =>
    ['training', 'validation'].includes(metricGroup(descriptor) || ''),
  ).sort((a, b) => priority(a) - priority(b))
}

export function studyAxes(
  summaries: TrainingDiagnosticsSummaryResponse[],
  metric?: TrainingMetricDescriptor,
) {
  const available = metric ? summaries.filter((item) => compatible(item, metric)) : []
  return axes
    .map((axis) => ({
      ...axis,
      count: available.filter((s) => s.axes.includes(axis.value)).length,
    }))
    .filter((item) => item.count > 0)
    .sort((a, b) => b.count - a.count)
}

export function chartBounds(curves: { points: TrainingMetricPoint[] }[], axis: TrainingAxis) {
  let xmin = Infinity,
    xmax = -Infinity,
    ymin = Infinity,
    ymax = -Infinity
  for (const curve of curves)
    for (const point of curve.points) {
      const x = Number(coordinate(point, axis))
      if (!Number.isSafeInteger(x) || point.value === undefined || !Number.isFinite(point.value))
        continue
      xmin = Math.min(xmin, x)
      xmax = Math.max(xmax, x)
      ymin = Math.min(ymin, point.value)
      ymax = Math.max(ymax, point.value)
    }
  if (!Number.isFinite(xmin)) return {}
  const pad = (ymax - ymin) * 0.08 || Math.abs(ymax) * 0.05 || 0.1
  return {
    axisMin: xmin,
    axisMax: xmin === xmax ? xmax + 1 : xmax,
    valueMin: ymin - pad,
    valueMax: ymax + pad,
  }
}
