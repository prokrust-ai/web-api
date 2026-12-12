import { computed, ref, watch, toValue, onScopeDispose, type MaybeRefOrGetter } from 'vue'
import type { JsonObject, JsonValue } from '@bufbuild/protobuf'
import type {
  Resource,
  PreviewValue,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { resourceApi, options, session, errorText, type Kind } from './api'
import { refreshRecentQueries } from './recent-queries'
import { queryKinds, useQueryContext } from './query-context'
export const object = (v: unknown): JsonObject =>
  v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as JsonObject) : {}
export const array = (v: unknown): JsonValue[] => (Array.isArray(v) ? v : [])
export const text = (v: unknown): string => (v == null ? '' : String(v))
export function field(v: unknown, path: string): JsonValue | undefined {
  return path.split('.').reduce<JsonValue | undefined>((a, key) => object(a)[key], v as JsonValue)
}
export function ready(r?: Resource) {
  if (!r || r.deletionTimestamp || text(r.status?.observedGeneration) !== String(r.generation))
    return false
  return array(r.status?.conditions).some(
    (c) =>
      field(c, 'type') === 'Ready' &&
      field(c, 'status') === 'True' &&
      text(field(c, 'observedGeneration')) === String(r.generation),
  )
}
export type LicenseAdmission = { label: string; message: string; reason: string }
// Only current-generation, namespace-scoped operator conditions are authoritative.
// No global activation, credential, reservation ledger or other tenant data is requested.
export function licenseAdmission(r: Resource): LicenseAdmission | undefined {
  if (r.deletionTimestamp) return undefined
  if (text(r.status?.observedGeneration) !== String(r.generation)) return undefined
  for (const condition of array(r.status?.conditions)) {
    if (
      field(condition, 'status') !== 'False' ||
      text(field(condition, 'observedGeneration')) !== String(r.generation)
    )
      continue
    const reason = text(field(condition, 'reason'))
    const message = text(field(condition, 'message'))
    const type = text(field(condition, 'type'))
    const capacity =
      reason === 'LicenseCapacityUnavailable' ||
      message.startsWith('LicenseCapacityUnavailable:') ||
      type === 'CapacityAvailable'
    const licensing =
      capacity ||
      reason === 'LicensePending' ||
      reason === 'EntitlementExpired' ||
      reason === 'LicenseUnavailable' ||
      type === 'LicenseReady'
    if (licensing)
      return {
        label: capacity ? 'Waiting for licensed capacity' : 'Waiting for license',
        message:
          message ||
          (capacity
            ? 'Work starts when licensed CPU/GPU capacity becomes available.'
            : 'An administrator must activate or renew the installation license before new work starts.'),
        reason,
      }
  }
  return undefined
}
export function phase(r: Resource) {
  if (r.deletionTimestamp) return 'Deleting'
  const admission = licenseAdmission(r)
  if (admission) return admission.label
  if (ready(r)) return 'Ready'
  if (text(r.status?.observedGeneration) !== String(r.generation)) return 'Reconciling'
  return text(r.status?.phase) === 'Ready' ? 'Not ready' : text(r.status?.phase) || 'Pending'
}
export const identity = (r: Resource) => ({
  namespace: r.namespace,
  name: r.name,
  uid: r.uid,
  resourceVersion: r.resourceVersion,
})
export const json = (v: unknown) =>
  JSON.stringify(v, (_, x) => (typeof x === 'bigint' ? String(x) : x), 2)
type PreviewType =
  | { kind: 'scalar' }
  | { kind: 'list'; item: PreviewType }
  | { kind: 'struct'; fields: { name: string; type: PreviewType }[] }

// The API encodes struct field names as JSON strings in the Arrow type, and
// values as items in field order. Never parse the values as JavaScript numbers.
function previewType(source: string): PreviewType | undefined {
  let pos = 0
  function parse(): PreviewType {
    if (source.startsWith('struct<', pos)) {
      pos += 'struct<'.length
      const fields: { name: string; type: PreviewType }[] = []
      while (source[pos] !== '>') {
        if (source[pos] !== '"') throw new Error('Invalid field')
        const start = pos++
        while (pos < source.length && source[pos] !== '"') {
          if (source[pos] === '\\') pos++
          pos++
        }
        if (source[pos++] !== '"') throw new Error('Invalid field')
        const name: unknown = JSON.parse(source.slice(start, pos))
        if (typeof name !== 'string' || source[pos++] !== ':') throw new Error('Invalid field')
        fields.push({ name, type: parse() })
        if (source[pos] !== ',') break
        pos++
      }
      if (source[pos++] !== '>') throw new Error('Invalid struct')
      return { kind: 'struct', fields }
    }
    for (const prefix of ['list<', 'fixed_size_list<']) {
      if (!source.startsWith(prefix, pos)) continue
      pos += prefix.length
      const item = parse()
      if (prefix === 'fixed_size_list<') {
        if (source[pos++] !== ',') throw new Error('Invalid list')
        const size = /^\d+/.exec(source.slice(pos))?.[0]
        if (!size) throw new Error('Invalid list')
        pos += size.length
      }
      if (source[pos++] !== '>') throw new Error('Invalid list')
      return { kind: 'list', item }
    }
    const scalar = /^[a-z0-9_]+/.exec(source.slice(pos))?.[0]
    if (!scalar) throw new Error('Invalid scalar')
    pos += scalar.length
    return { kind: 'scalar' }
  }
  try {
    const type = parse()
    return pos === source.length ? type : undefined
  } catch {
    return undefined
  }
}

function previewData(value: PreviewValue, type?: PreviewType): unknown {
  if (value.isNull) return null
  if (type?.kind === 'list') return value.items.map((item) => previewData(item, type.item))
  if (type?.kind === 'struct' && type.fields.length === value.items.length) {
    const record: Record<string, unknown> = Object.create(null)
    type.fields.forEach(
      (field, i) => (record[field.name] = previewData(value.items[i]!, field.type)),
    )
    return record
  }
  // Preserve nested data even if a future server provides an unfamiliar type.
  if (value.items.length) return value.items.map((item) => previewData(item))
  return value.text
}

export function previewValue(value: PreviewValue, type: string): string {
  const data = previewData(value, previewType(type))
  return typeof data === 'string' ? data : JSON.stringify(data)
}
export function useList(kind: MaybeRefOrGetter<Kind>, unscoped = false) {
  const context = useQueryContext()
  const scoped = computed(() => !unscoped && !!context && queryKinds.includes(toValue(kind)))
  const rows = ref<Resource[]>([]),
    next = ref(''),
    loading = ref(false),
    error = ref('')
  let controller: AbortController | undefined
  async function load(more = false) {
    if (scoped.value) return context!.refresh()
    controller?.abort()
    const current = (controller = new AbortController())
    loading.value = true
    error.value = ''
    if (!more) {
      rows.value = []
      next.value = ''
    }
    try {
      const result = await resourceApi[toValue(kind)].list(
        { namespace: session.namespace, pageSize: 100, pageToken: more ? next.value : '' },
        options(current.signal),
      )
      if (current.signal.aborted) return
      if (toValue(kind) === 'PredictionQuery' && !more) void refreshRecentQueries(result)
      rows.value = more ? [...rows.value, ...result.resources] : result.resources
      next.value = result.nextPageToken
    } catch (e) {
      if (!current.signal.aborted) error.value = errorText(e)
    } finally {
      if (controller === current) loading.value = false
    }
  }
  watch(
    () => [toValue(kind), session.epoch],
    () => {
      if (session.token) void load()
    },
    { immediate: true },
  )
  onScopeDispose(() => controller?.abort())
  return {
    rows: computed(() => (scoped.value ? context!.rows.value[toValue(kind)] || [] : rows.value)),
    next: computed(() => (scoped.value ? '' : next.value)),
    loading: computed(() => (scoped.value ? context!.loading.value : loading.value)),
    error: computed(() => {
      if (!scoped.value) return error.value
      const currentKind = toValue(kind)
      const dependencyKinds: Kind[] =
        currentKind === 'Model'
          ? ['TrainingStudy', 'TrainingRun']
          : ['PredictionRun', 'InferenceEndpoint'].includes(currentKind)
            ? ['TrainingStudy', 'TrainingRun', 'Model']
            : currentKind === 'TrainingRun'
              ? ['TrainingStudy']
              : []
      const ownError = context!.errors.value[currentKind]
      const dependencies = dependencyKinds.filter((k) => context!.errors.value[k])
      return [
        ownError,
        dependencies.length
          ? `Some lineage is unavailable: ${dependencies.map((k) => `${k}: ${context!.errors.value[k]}`).join(' · ')}`
          : '',
      ]
        .filter(Boolean)
        .join(' · ')
    }),
    load,
  }
}
