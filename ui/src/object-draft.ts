import type { JsonObject } from '@bufbuild/protobuf'
export function cloneObject<T>(value: T): T {
  return value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T)
}
export function canonicalObject(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalObject)
  if (value && typeof value === 'object')
    return Object.fromEntries(
      Object.entries(value)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, item]) => [key, canonicalObject(item)]),
    )
  return value
}
export function sameObject(a: unknown, b: unknown): boolean {
  return JSON.stringify(canonicalObject(a)) === JSON.stringify(canonicalObject(b))
}
export type FieldChange = {
  path: string
  before: unknown
  after: unknown
  kind: 'Added' | 'Removed' | 'Changed'
}
export function fieldChanges(before: unknown, after: unknown, path = ''): FieldChange[] {
  if (sameObject(before, after)) return []
  const record = (v: unknown): v is JsonObject => !!v && typeof v === 'object' && !Array.isArray(v)
  if (record(before) && record(after))
    return [...new Set([...Object.keys(before), ...Object.keys(after)])]
      .sort()
      .flatMap((key) => fieldChanges(before[key], after[key], path ? path + '.' + key : key))
  if (Array.isArray(before) && Array.isArray(after) && before.length === after.length)
    return before.flatMap((item, index) =>
      fieldChanges(item, after[index], path + '[' + (index + 1) + ']'),
    )
  return [
    {
      path: path || 'Definition',
      before,
      after,
      kind: before === undefined ? 'Added' : after === undefined ? 'Removed' : 'Changed',
    },
  ]
}
export function displayValue(value: unknown): string {
  if (value === undefined) return 'Not set'
  if (value === null) return 'None'
  if (typeof value === 'boolean') return value ? 'Yes' : 'No'
  if (Array.isArray(value))
    return value.length
      ? value
          .map((v) =>
            typeof v === 'object' && v !== null
              ? Object.entries(v)
                  .map(([k, x]) => fieldLabel(k) + ': ' + displayValue(x))
                  .join('; ')
              : displayValue(v),
          )
          .join(' · ')
      : 'Empty list'
  if (typeof value === 'object')
    return (
      Object.entries(value)
        .map(([k, v]) => fieldLabel(k) + ': ' + displayValue(v))
        .join(' · ') || 'Empty group'
    )
  return String(value)
}
function fieldLabel(key: string) {
  return key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/^./, (c) => c.toUpperCase())
}
