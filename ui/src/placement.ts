import { inject, ref, watch, type InjectionKey, type Ref } from 'vue'
import { Code, ConnectError } from '@connectrpc/connect'
import type { JsonObject } from '@bufbuild/protobuf'
import { catalog, errorText, options, session } from './api'
import { array, field, object, text } from './resources'

export const placementRoles = {
  trainer: 'Trainer',
  materialization: 'Materialization',
  predictor: 'Batch predictor',
  serving: 'Serving',
  snapshotTable: 'Table build',
  snapshotGraph: 'Graph build',
  ballistaScheduler: 'Ballista scheduler',
  ballistaExecutor: 'Ballista executor',
  ballistaProbe: 'Ballista probe',
  artifactStoreProbe: 'Storage probe',
  connectorRuntime: 'Connector runtime',
} as const
export type PlacementRole = keyof typeof placementRoles
const policy = ref<JsonObject>({})
const problem = ref('')
let read: Promise<void> | undefined
let activeScope = ''
let controller = new AbortController()

export const workspacePlacementKey: InjectionKey<{
  policy: Readonly<Ref<JsonObject>>
  problem: Readonly<Ref<string>>
  refreshPlacement: () => Promise<void>
}> = Symbol('workspace placement')

export function usePlacementPolicy() {
  const inherited = inject(workspacePlacementKey, undefined)
  if (inherited) return inherited
  watch(
    () => [session.namespace, session.epoch],
    () => {
      const scope = JSON.stringify([session.namespace, session.epoch])
      if (scope !== activeScope) {
        activeScope = scope
        controller.abort()
        controller = new AbortController()
        policy.value = {}
        problem.value = ''
        read = undefined
      }
      if (session.namespace && !read) void refreshPlacement()
    },
    { immediate: true },
  )
  return { policy, problem, refreshPlacement }
}

export function refreshPlacement() {
  const signal = controller.signal
  read = catalog
    .getProkrustPolicy({ namespace: session.namespace, name: 'default' }, options(signal))
    .then((result) => {
      if (!signal.aborted) {
        policy.value = object(field(result.status, 'placement'))
        problem.value = ''
      }
    })
    .catch((error) => {
      if (signal.aborted) return
      policy.value = {}
      problem.value =
        error instanceof ConnectError && error.code === Code.NotFound ? '' : errorText(error)
    })
  return read
}

export function placementOptions(value: JsonObject, role: PlacementRole, cuda = false) {
  if (role === 'serving' && cuda) return object(value.cudaServing)
  if (role === 'predictor' && cuda) return object(value.cudaPredictor)
  return role === 'trainer' && cuda && value.cudaTrainer ? object(value.cudaTrainer) : value
}

export function selection(role: PlacementRole, name: string | undefined, cuda = false) {
  const available = placementOptions(policy.value, role, cuda)
  if (!name) {
    const problem = text(object(available.errors)[role])
    if (problem) throw new Error(placementRoles[role] + ' workspace default: ' + problem)
    return
  }
  const template = object(object(available.templates)[name])
  if (!array(template.allowedRoles).includes(role)) {
    throw new Error(
      `${placementRoles[role]} pod placement "${name}" is unavailable. Review the workspace policy or choose another template.`,
    )
  }
  return { name }
}

export function placementFields(
  role: PlacementRole,
  name: string | undefined,
  key = 'placementTemplateRef',
  cuda = false,
): JsonObject {
  const reference = selection(role, name, cuda)
  return reference ? { [key]: reference } : {}
}

export function setPlacement(spec: JsonObject, key: string, name: string) {
  const updated = { ...spec }
  if (name) updated[key] = { name }
  else delete updated[key]
  return updated
}

export function placementName(spec: JsonObject | undefined, key: string) {
  return text(field(spec?.[key], 'name'))
}
