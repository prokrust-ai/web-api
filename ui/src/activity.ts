import { inject, type InjectionKey } from 'vue'
import type {
  ActivityNode,
  GetActivityExecutionResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

export type ActivityGroup = 'Active' | 'Needs attention' | 'Finished'
// Mirrors the API's pre-pagination state groups for locally loaded roots.
const active = new Set([
  'Pending',
  'Reconciling',
  'Validating',
  'Freezing',
  'WaitingForProducerCapacity',
  'Queued',
  'Running',
  'Verifying',
  'Committing',
  'Cancelling',
  'Deleting',
  'Planned',
  'Retrying',
  'Awaiting publication',
  'Admitted',
  'Candidate',
  'Preparing',
  'Provisioning',
  'Probing',
  'Updating',
  'Waiting for dependencies',
  'WaitingForDependencies',
  'Resolving',
  'PreparingTables',
  'PreparingGraph',
])
const finished = new Set(['Ready', 'Succeeded', 'Completed', 'Cancelled', 'Skipped'])
export const activeActivityState = (state: string) => active.has(state)
export function activityGroup(node?: ActivityNode): ActivityGroup {
  const state = node?.displayState || node?.phase || 'Pending'
  if (node?.unavailableReason) return 'Needs attention'
  if (activeActivityState(state)) return 'Active'
  if (finished.has(state)) return 'Finished'
  return 'Needs attention'
}

export function activityKindLabel(kind: string) {
  return kind
    .replace(/([a-z])([A-Z])/g, '$1 $2')
    .toLowerCase()
    .replace(/^./, (c) => c.toUpperCase())
}

export const workflowActivityKind = (kind: string) =>
  ['SnapshotBuild', 'TrainingRun', 'PredictionRun'].includes(kind)

export type ExpansionMode = 'one' | 'all' | 'none'
type ExpansionChoice = { mode: ExpansionMode; revision: number }
export type ActivityExpansion = {
  roots: Map<string, ExpansionChoice>
  rows: Map<string, { revision: number; open: boolean }>
}
export const activityExpansionKey: InjectionKey<ActivityExpansion> = Symbol('activity expansion')
export function useActivityExpansion() {
  return inject(activityExpansionKey)!
}

const failed = (node: ActivityNode) => ['Failed', 'Error'].includes(node.phase)
export function executionState(execution?: GetActivityExecutionResponse) {
  const historical = new Set<string>()
  if (!execution || execution.unavailableReason)
    return { recovered: 0, retrying: false, historical }
  const active = ['Pending', 'Running'].includes(execution.phase)
  const terminal = ['Failed', 'Error'].includes(execution.phase)
  let recovered = 0
  let retrying = false
  const remaining: ActivityNode[] = []
  const activeParents = new Set(
    execution.nodes
      .filter(
        (node) =>
          node.progress?.nodeType === 'Retry' && ['Pending', 'Running'].includes(node.phase),
      )
      .map(({ id }) => id),
  )
  const runningRetries = new Set(
    execution.nodes
      .filter(
        (node) => Number(node.progress?.attempt) > 1 && ['Pending', 'Running'].includes(node.phase),
      )
      .map((node) => node.progress?.retryParentId),
  )
  for (const node of execution.nodes) {
    if (!failed(node)) continue
    const state = node.progress?.retryState
    if (state === 'Recovered') {
      recovered++
      historical.add(node.id)
    } else if (state === 'Superseded') {
      historical.add(node.id)
      const parent = node.progress?.retryParentId
      if (
        active &&
        typeof parent === 'string' &&
        activeParents.has(parent) &&
        runningRetries.has(parent)
      )
        retrying = true
    } else if (active && state === 'Retrying') {
      retrying = true
      historical.add(node.id)
    } else if (node.stage && (terminal || state === 'Unresolved')) {
      remaining.push(node)
    }
  }
  const failure =
    remaining.find((node) => node.progress?.nodeType === 'Pod') ||
    remaining.find((node) => node.progress?.nodeType === 'Retry') ||
    remaining[0]
  return { recovered, retrying, failure, historical }
}

export function safeExecutionMessage(node: ActivityNode) {
  return node.progress?.safeMessage === true ? node.message : ''
}
