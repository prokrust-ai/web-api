import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { activeActivityState } from './activity'
const record = (v: unknown): Record<string, unknown> =>
  v && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : {}
const records = (v: unknown) => (Array.isArray(v) ? v.map(record) : [])
export function executionDiagnostic(value: unknown) {
  const item = record(value)
  const text = (input: unknown) => (typeof input === 'string' ? input : '')
  if (!text(item.code) && !text(item.message)) return
  const related = record(item.relatedResource)
  return {
    code: text(item.code) || 'ExecutionFailed',
    message: text(item.message),
    stage: text(item.stage),
    suggestedAction: text(item.suggestedAction),
    retryable: typeof item.retryable === 'boolean' ? item.retryable : undefined,
    relatedResource: [text(related.kind), text(related.name)].filter(Boolean).join('/'),
    at: text(item.at),
  }
}
export function executionHistory(value: unknown) {
  return records(value).flatMap((item) => {
    const diagnostic = executionDiagnostic(item)
    return diagnostic ? [diagnostic] : []
  })
}
export function healthSummary(resource: Resource) {
  const status = record(resource.status),
    generation = String(resource.generation)
  const current = String(status.observedGeneration) === generation
  if (resource.deletionTimestamp) {
    const conditions = records(status.conditions)
    const blocker = conditions.find(
      (condition) =>
        condition.status === 'False' && /cleanup|delet/i.test(String(condition.reason)),
    )
    const last = record(status.failure)
    const detail = blocker?.message || last.message
    return {
      current,
      failure: undefined,
      failureHistory: [],
      label: 'Deleting',
      severity: 'warn' as const,
      primary: {
        reason: String(blocker?.reason || 'DeletionPending'),
        message: `Deletion accepted at ${resource.deletionTimestamp}. Waiting for controller cleanup and Kubernetes removal.${detail ? ` Last recorded diagnostic${current ? '' : ' (previous generation)'}: ${String(detail)}` : ''}`,
      },
      conditions,
      diagnostics: records(status.diagnostics),
      lastCheck: resource.deletionTimestamp,
    }
  }
  const conditions = current
    ? records(status.conditions).filter((c) => String(c.observedGeneration) === generation)
    : []
  const diagnostics = current ? records(status.diagnostics) : []
  const failure = current ? executionDiagnostic(status.failure) : undefined
  const failureHistory = current ? executionHistory(status.failureHistory) : []
  const falseConditions = conditions.filter((c) => c.status === 'False')
  const primaryCondition = falseConditions.find((c) => c.type === 'Ready') || falseConditions[0]
  const primary = failure
    ? { reason: failure.code, message: failure.message }
    : primaryCondition
      ? {
          reason: String(primaryCondition.reason || primaryCondition.type),
          message: String(
            primaryCondition.message || primaryCondition.reason || primaryCondition.type,
          ),
        }
      : undefined
  const phase = String(status.phase || '')
  const capacity = record(status.capacity)
  const intentionalCapacity =
    current &&
    ['Idle', 'Starting', 'Draining'].includes(phase) &&
    capacity.phase === phase &&
    !failure
  const waitingForCapacity = current && failure?.code === 'WaitingForBallistaCapacity'
  const failed = current && (['Failed', 'Corrupt', 'Degraded'].includes(phase) || !!failure)
  const isReady =
    current && !failed && conditions.some((c) => c.type === 'Ready' && c.status === 'True')
  const label = !current
    ? 'Reconciling'
    : intentionalCapacity
      ? phase
      : waitingForCapacity
        ? 'Waiting for capacity'
        : failed
          ? activeActivityState(phase)
            ? phase
            : 'Failed'
          : isReady
            ? 'Ready'
            : primary
              ? 'Blocked'
              : String(status.phase || 'Reconciling')
  const timestamps = [
    status.lastProbeTime,
    status.updatedAt,
    ...conditions.map((c) => c.lastTransitionTime),
  ]
    .filter((x): x is string => typeof x === 'string' && Number.isFinite(Date.parse(x)))
    .sort((a, b) => Date.parse(b) - Date.parse(a))
  return {
    current,
    failure,
    failureHistory,
    label,
    severity:
      intentionalCapacity || waitingForCapacity
        ? ('info' as const)
        : isReady
          ? ('success' as const)
          : failed
            ? ('error' as const)
            : primary
              ? ('warn' as const)
              : ('info' as const),
    primary,
    conditions,
    diagnostics: diagnostics.filter((d) => String(d.message) !== primary?.message),
    lastCheck: timestamps[0],
  }
}
