import type {
  TrainingDiagnosticEvent,
  TrainingMetricDescriptor,
  TrainingMetricPoint,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

export const axes = [
  { value: 'epoch', label: 'Epoch' },
  { value: 'step', label: 'Optimizer step' },
  { value: 'elapsed', label: 'Elapsed time' },
] as const
export type TrainingAxis = (typeof axes)[number]['value']
export type TrainingRange = { from?: bigint; to?: bigint }

export function isTrainingAxis(axis: unknown): axis is TrainingAxis {
  return axes.some((entry) => entry.value === axis)
}

export function parseTrainingRange(from: string, to: string, axis: TrainingAxis): TrainingRange {
  function parse(value: string) {
    if (!value.trim()) return undefined
    if (!/^\d+$/.test(value)) throw new Error('Enter whole numbers for both range bounds.')
    const result = BigInt(value) * (axis === 'elapsed' ? 1000n : 1n)
    if (result > BigInt(Number.MAX_SAFE_INTEGER)) throw new Error('The range bound is too large.')
    return result
  }
  const first = parse(from)
  const last = parse(to)
  if (first !== undefined && last !== undefined && first > last)
    throw new Error('The start of the range must be before or equal to the end.')
  return { from: first, to: last }
}

export function coordinate(
  point: Partial<Pick<TrainingMetricPoint, 'epoch' | 'optimizerStep' | 'elapsedMs'>>,
  axis: TrainingAxis,
) {
  switch (axis) {
    case 'epoch':
      return point.epoch
    case 'step':
      return point.optimizerStep
    case 'elapsed':
      return point.elapsedMs
  }
}

export function formatDuration(milliseconds: bigint) {
  const seconds = milliseconds / 1000n
  const hours = seconds / 3600n
  const minutes = (seconds / 60n) % 60n
  const remainder = seconds % 60n
  if (hours) return `${hours}h ${minutes}m ${remainder}s`
  return minutes ? `${minutes}m ${remainder}s` : `${remainder}s`
}

export function metricUnit(unit: string) {
  switch (unit) {
    case 'fraction':
    case 'ratio':
    case 'proportion':
      return '%'
    case 'dimensionless':
    case 'unitless':
      return ''
    default:
      return unit
  }
}

const approximate = new Intl.NumberFormat(undefined, { maximumSignificantDigits: 5 })

export function formatMetric(value: number | undefined, unit: string, exact = false) {
  if (value === undefined || !Number.isFinite(value)) return 'Unavailable'
  if (['fraction', 'ratio', 'proportion'].includes(unit)) {
    return exact ? `${value} (fraction)` : `${approximate.format(value * 100)}%`
  }
  const label = metricUnit(unit)
  return [exact ? String(value) : approximate.format(value), label].filter(Boolean).join(' ')
}

export function metricDirection(direction: string) {
  switch (direction.toLowerCase()) {
    case 'minimize':
    case 'lower':
    case 'lower_is_better':
      return 'Lower is better'
    case 'maximize':
    case 'higher':
    case 'higher_is_better':
      return 'Higher is better'
    default:
      return ''
  }
}

export function metricGroup(metric: TrainingMetricDescriptor) {
  if (
    metric.split.toLowerCase() === 'test' ||
    metric.key.startsWith('final/') ||
    metric.semantics.toLowerCase().replace(/[_-]/g, '') === 'finalevaluation'
  )
    return undefined
  switch (metric.split.toLowerCase()) {
    case 'validation':
      return 'validation'
    case 'train':
    case 'training':
      return 'training'
    default:
      return metric.semantics === 'online_objective' ? 'training' : 'other'
  }
}

export function humanLabel(value: string) {
  const label = value.replace(/[_-]+/g, ' ').replace(/([a-z])([A-Z])/g, '$1 $2')
  return label ? label[0]!.toUpperCase() + label.slice(1) : ''
}

export function phaseIsTerminal(phase: string) {
  return ['Succeeded', 'Completed', 'Ready', 'Failed', 'Cancelled', 'Evicted', 'Corrupt'].includes(
    phase,
  )
}

export function milestoneText(
  event: TrainingDiagnosticEvent,
  metric: TrainingMetricDescriptor | undefined,
) {
  const epoch = event.epoch === undefined ? '' : ` · epoch ${event.epoch}`
  const value =
    event.value === undefined ? '' : ` · ${formatMetric(event.value, metric?.unit ?? '')}`
  const reason = event.reason ? ` · ${humanLabel(event.reason)}` : ''
  switch (event.kind.toLowerCase()) {
    case 'checkpoint':
    case 'checkpointselected':
    case 'checkpoint_selected':
    case 'selection':
      return `Checkpoint selected${epoch}${value}`
    case 'evaluation':
      return `${metric?.split.toLowerCase() === 'validation' || event.evaluationId.startsWith('validation-') ? 'Validation' : 'Evaluation'} completed${epoch}${value}`
    case 'gap':
      return `Telemetry gap${event.droppedCount ? ` · ${event.droppedCount} observations` : ''}${reason}`
    case 'progress':
    case 'stage':
      return `${humanLabel(event.stage || event.kind)}${epoch}${reason}`
    case 'termination':
    case 'terminal':
      return `Training ended${epoch}${reason}`
    default:
      return `${humanLabel(event.kind)}${epoch}${reason}${value}`
  }
}
