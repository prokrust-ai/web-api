// Policy spec schema from Core388473d with the CUDA predictor image from API e0c3909.
// Other spec schemas from Core9484d705.
// These describe forms; Kubernetes admission remains authoritative.
import table from './config-schemas/table.json'
import policy from './config-schemas/policy.json'
import artifactStore from './config-schemas/artifact-store.json'
import ballista from './config-schemas/ballista.json'
export type Schema = {
  type?: string
  title?: string
  description?: string
  format?: string
  nullable?: boolean
  properties?: Record<string, Schema>
  required?: string[]
  additionalProperties?: boolean | Schema
  items?: Schema
  enum?: (string | number | boolean)[]
  default?: unknown
  minimum?: number
  maximum?: number
  [key: string]: unknown
}
export const tableSchema = table as Schema
export const policySchema = policy as Schema
export const artifactStoreSchema = artifactStore as Schema
export const ballistaSchema = ballista as Schema
export function fieldLabel(key: string): string {
  const names: Record<string, string> = {
    bigQuery: 'BigQuery source',
    forcePathStyle: 'Use path-style addressing',
    lakehouse: 'Lakehouse source',
    ingestion: 'Conversions',
    connectionRef: 'Connection',
    probeResources: 'Probe resource budget',
    gcpRules: 'Google Cloud connection rules',
    catalogRules: 'Catalog connection rules',
    cpu: 'CPU',
    memory: 'Memory',
  }
  return (
    names[key] || key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/^./, (c) => c.toUpperCase())
  )
}
export function inferredSchema(value: unknown): Schema {
  if (Array.isArray(value))
    return { type: 'array', items: value.length ? inferredSchema(value[0]) : { type: 'string' } }
  if (value && typeof value === 'object')
    return {
      type: 'object',
      properties: Object.fromEntries(Object.entries(value).map(([k, v]) => [k, inferredSchema(v)])),
    }
  return {
    type: typeof value === 'number' ? 'number' : typeof value === 'boolean' ? 'boolean' : 'string',
  }
}
export function emptyValue(schema: Schema): unknown {
  if (schema.default !== undefined) return structuredClone(schema.default)
  if (schema.type === 'object')
    return Object.fromEntries(
      (schema.required || []).map((k) => [k, emptyValue(schema.properties?.[k] || {})]),
    )
  if (schema.type === 'array') return []
  if (schema.enum?.length) return schema.enum[0]
  if (schema.type === 'boolean') return false
  if (schema.type === 'integer' || schema.type === 'number') return schema.minimum ?? 0
  return ''
}
