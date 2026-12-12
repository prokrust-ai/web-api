import type { JsonObject } from '@bufbuild/protobuf'
import { decodeJson, unbase64, type SourceEntry } from './connectors'
import { array, object, text } from './resources'
import { tableDefinitionIssues } from './table-definition'

export type DatasetImportSource = {
  namespace: string
  connection: { type: { apiVersion: string; kind: string }; name: string; uid: string }
  datasetLabel: string
  parent?: NonNullable<SourceEntry['selector']>
  sourceKind?: 'bigquery-dataset'
}
export type ImportDraft = {
  id: string
  selector: NonNullable<SourceEntry['selector']>
  label: string
  name: string
  spec: JsonObject
  selected: boolean
  inspectionAttempted: boolean
  inspected: boolean
  notices: string[]
  error: string
  created: boolean
}

const scalarTypes: Record<string, string> = {
  TYPE_KIND_BOOLEAN: 'Boolean',
  TYPE_KIND_INT64: 'Int64',
  TYPE_KIND_FLOAT64: 'Float64',
  TYPE_KIND_UTF8: 'Utf8',
  TYPE_KIND_TIMESTAMP_MICROS_UTC: 'TimestampNanosecondUtc',
  TYPE_KIND_TIMESTAMP_NANOS_UTC: 'TimestampNanosecondUtc',
}
function physicalType(type: JsonObject): string | undefined {
  if (type.kind !== 'TYPE_KIND_LIST') return scalarTypes[text(type.kind)]
  const member = scalarTypes[text(object(object(type.listElement).type).kind)]
  return member && ['Boolean', 'Int64', 'Utf8'].includes(member) ? 'List' + member : undefined
}

export function inspectedColumns(result: JsonObject): { columns: JsonObject[]; notices: string[] } {
  const notices = array(result.diagnostics)
    .map(object)
    .map((d) => text(d.message || d.code))
    .filter(Boolean)
  const columns = array(object(result.schema).fields).map((v) => {
    const field = object(v)
    const name = text(field.name)
    const type = object(field.type)
    const physical = physicalType(type)
    if (!physical)
      notices.push(
        `${name} (${text(type.kind) || 'unknown type'}): select a supported output type and configure any required conversion, or remove the column.`,
      )
    return {
      name,
      semanticType: 'Ignored',
      feature: false,
      ...(physical ? { physicalType: physical } : {}),
    }
  })
  if (!columns.length) notices.push('No columns returned. Enter the table schema to continue.')
  return { columns, notices }
}

export function datasetDraft(
  entry: SourceEntry,
  source: DatasetImportSource,
): ImportDraft | undefined {
  if (!entry.selectable || !entry.selector) return
  const config = decodeJson<JsonObject>(unbase64(entry.selector.canonicalJson))
  if (source.sourceKind === 'bigquery-dataset') {
    const dataset =
      source.parent && decodeJson<JsonObject>(unbase64(source.parent.canonicalJson)).dataset
    if (
      typeof dataset !== 'string' ||
      config.dataset !== dataset ||
      config.kind !== 'table' ||
      typeof config.table !== 'string'
    )
      throw new Error('The connector returned a table outside the selected dataset.')
  }
  const label =
    entry.displayName ||
    (source.sourceKind === 'bigquery-dataset' ? text(config.table) : '') ||
    'Source'
  const name = label
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, '-')
    .slice(0, 63)
    .replace(/^-+|-+$/g, '')
  return {
    id: JSON.stringify([entry.selector.schemaVersion, entry.selector.canonicalJson]),
    selector: entry.selector,
    label,
    name,
    selected: false,
    inspectionAttempted: false,
    inspected: false,
    notices: [],
    error: '',
    created: false,
    spec: {
      source: {
        connectionRef: { ...source.connection.type, name: source.connection.name },
        selector: { schemaVersion: entry.selector.schemaVersion, config },
      },
      columns: [],
    },
  }
}

export function importIssues(row: ImportDraft, rows: ImportDraft[]): string[] {
  const issues = tableDefinitionIssues(row.spec)
  if (
    !/^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$/.test(row.name) ||
    row.name.length > 253 ||
    row.name.split('.').some((part) => !/^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/.test(part))
  )
    issues.unshift('Enter a table name of up to 253 lowercase letters, numbers, hyphens or dots.')
  if (
    rows.some(
      (other) => other !== row && other.id !== row.id && other.selected && other.name === row.name,
    )
  )
    issues.unshift('Selected definitions must have distinct names.')
  if (array(row.spec.columns).some((column) => !object(column).physicalType))
    issues.push('Choose a physical type for each included column.')
  return issues
}
