import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { phaseIsTerminal } from './training-diagnostics'

export function isActiveTraining(resource: Resource) {
  const phase = String(resource.status?.phase || '')
  return Boolean(
    resource.uid &&
    !resource.deletionTimestamp &&
    !phaseIsTerminal(phase) &&
    !['Error', 'Terminated', 'Canceled', 'Deleting'].includes(phase),
  )
}

export function logPrefix(workflow: string, pod: string) {
  // LogTarget has no stage field. Argo v2 pod names include the template between
  // the exact workflow prefix and the numeric node hash. Keep the full pod ID.
  const step =
    workflow && pod.startsWith(workflow + '-')
      ? pod.slice(workflow.length + 1).match(/^(.+)-\d+$/)?.[1]
      : ''
  return `[${step || 'main'} / ${pod}]`
}

export type TrainingLine = { pod: string; prefix: string; line: string }
export const tailLimit = 500
const characterLimit = 200_000

export function appendLog(lines: TrainingLine[], entry: TrainingLine, reconnect: boolean) {
  // The log API always replays a tail and has no cursor. Replace only that
  // pod's previous snapshot when the first verified replay line arrives.
  if (reconnect) {
    for (let i = lines.length - 1; i >= 0; i--) if (lines[i]!.pod === entry.pod) lines.splice(i, 1)
  }
  const limit = characterLimit - entry.prefix.length
  let trimmed = entry.line.length > limit
  lines.push(trimmed ? { ...entry, line: entry.line.slice(-limit) } : entry)
  let size = 0
  for (let i = lines.length - 1; i >= 0; i--) {
    size += lines[i]!.line.length + lines[i]!.prefix.length
    if (size > characterLimit || lines.length - i > tailLimit) {
      lines.splice(0, i + 1)
      trimmed = true
      break
    }
  }
  return trimmed
}
