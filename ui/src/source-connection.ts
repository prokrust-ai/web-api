import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { options, resourceApi, type Kind } from './api'
import { ready } from './resources'

function canonical(value: unknown): string {
  if (Array.isArray(value)) return '[' + value.map(canonical).join(',') + ']'
  if (value && typeof value === 'object')
    return (
      '{' +
      Object.entries(value)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, entry]) => JSON.stringify(key) + ':' + canonical(entry))
        .join(',') +
      '}'
    )
  return JSON.stringify(value) ?? 'null'
}

export function sameSource(selected: Resource, current: Resource): boolean {
  return (
    selected.uid === current.uid &&
    selected.namespace === current.namespace &&
    selected.name === current.name &&
    selected.generation === current.generation &&
    canonical(selected.spec) === canonical(current.spec)
  )
}

// Refresh status-only resourceVersion changes without silently accepting source changes.
export async function refreshSource(selected: Resource, kind: Kind, signal: AbortSignal) {
  const current = await resourceApi[kind].get(
    { namespace: selected.namespace, name: selected.name },
    options(signal),
  )
  if (!sameSource(selected, current))
    throw new Error(
      'Source connector configuration or identity changed. Refresh connector choices and select it again, then inspect. Your draft is preserved.',
    )
  if (!ready(current))
    throw new Error(
      'Source connector is not Ready. Refresh connector choices after it becomes Ready, then retry inspection.',
    )
  return current
}
