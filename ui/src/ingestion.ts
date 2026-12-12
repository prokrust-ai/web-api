import type { JsonObject, JsonValue } from '@bufbuild/protobuf'
import { array, object, text } from './resources'

let nextColumnId = 0
export type EditableColumn = {
  draftId: string
  origin: 'discovered' | 'manual'
  name: string
  source: JsonObject
  compositeNames: string[]
  physicalType: string
  semanticType: string
  feature: boolean
  included: boolean
  nullTokens: string
  emptyIsNull: string
  trueValues: string
  falseValues: string
  timestampFormat: string
  timezone: string
  epochUnit: string
  decimalSeparator: string
  groupingSeparator: string
  allowFloatApproximation: boolean
  binaryEncoding: string
}

export function editableColumn(
  column: JsonObject,
  mapping: JsonObject = {},
  origin: 'discovered' | 'manual' = 'manual',
): EditableColumn {
  const timestamp = object(mapping.timestamp)
  const number = object(mapping.number)
  const boolean = object(mapping.boolean)
  const tokens = (value: JsonValue | undefined) =>
    Array.isArray(value) ? value.map((v) => String(v)).join('\n') : ''
  return {
    draftId: 'column-' + ++nextColumnId,
    origin,
    name: text(column.name),
    source: Object.keys(object(mapping.source)).length
      ? object(mapping.source)
      : { name: text(column.name) },
    compositeNames: [],
    physicalType: text(column.physicalType) || 'Utf8',
    semanticType: text(column.semanticType) || 'Categorical',
    feature: column.feature === true,
    included: true,
    nullTokens: tokens(mapping.nullTokens),
    emptyIsNull:
      mapping.emptyIsNull === true
        ? 'Null'
        : mapping.emptyIsNull === false
          ? 'Preserve'
          : 'Default',
    trueValues: tokens(boolean.trueValues),
    falseValues: tokens(boolean.falseValues),
    timestampFormat: text(timestamp.format),
    timezone: text(timestamp.naiveTimezone),
    epochUnit: text(timestamp.epochUnit),
    decimalSeparator: text(number.decimalSeparator),
    groupingSeparator: text(number.groupingSeparator),
    allowFloatApproximation: mapping.allowFloatApproximation === true,
    binaryEncoding: text(mapping.binaryEncoding),
  }
}

export function suggestedColumns(spec: JsonObject): EditableColumn[] {
  const mappings = array(object(spec.ingestion).columns).map(object)
  return array(spec.columns)
    .map(object)
    .map((column) =>
      editableColumn(
        column,
        mappings.find((mapping) => mapping.name === column.name),
        'discovered',
      ),
    )
}

function tokenLines(value: string): string[] {
  if (!value) return []
  const tokens = value.split('\n')
  if (new Set(tokens).size !== tokens.length)
    throw new Error('Null and boolean token lists must contain unique values.')
  return tokens
}

export function buildColumnMapping(column: EditableColumn): JsonObject {
  const mapping: JsonObject = { name: column.name, source: column.source }
  const nullTokens = tokenLines(column.nullTokens)
  if (nullTokens.length) mapping.nullTokens = nullTokens
  if (column.emptyIsNull !== 'Default') mapping.emptyIsNull = column.emptyIsNull === 'Null'
  if (column.trueValues || column.falseValues) {
    const trueValues = tokenLines(column.trueValues)
    const falseValues = tokenLines(column.falseValues)
    if (
      !trueValues.length ||
      !falseValues.length ||
      trueValues.some((v) => falseValues.includes(v))
    )
      throw new Error('Boolean mappings need disjoint, nonempty true and false token lists.')
    mapping.boolean = { trueValues, falseValues }
  }
  const timestamp: JsonObject = {}
  if (column.timestampFormat) timestamp.format = column.timestampFormat
  if (column.timezone) timestamp.naiveTimezone = column.timezone
  if (column.epochUnit) timestamp.epochUnit = column.epochUnit
  if (Object.keys(timestamp).length) mapping.timestamp = timestamp
  const number: JsonObject = {}
  if (column.decimalSeparator) number.decimalSeparator = column.decimalSeparator
  if (column.groupingSeparator) number.groupingSeparator = column.groupingSeparator
  if (Object.keys(number).length) mapping.number = number
  if (column.allowFloatApproximation) mapping.allowFloatApproximation = true
  if (column.binaryEncoding) mapping.binaryEncoding = column.binaryEncoding
  return mapping
}

export function tableColumns(columns: EditableColumn[]): JsonObject[] {
  const selected = columns.filter((c) => c.included)
  if (!selected.length) throw new Error('Include at least one column.')
  if (selected.some((c) => !/^[A-Za-z_][A-Za-z0-9_]*$/.test(c.name)))
    throw new Error(
      'Column names must start with a letter or underscore and contain letters, numbers, or underscores.',
    )
  if (new Set(selected.map((c) => c.name)).size !== selected.length)
    throw new Error('Column names must be unique.')
  return selected.map(({ name, physicalType, semanticType, feature }) => ({
    name,
    physicalType,
    semanticType,
    feature,
  }))
}

export function buildIngestion(
  base: JsonObject,
  columns: EditableColumn[],
  timezone: string,
  workers: number,
  partitionRoot: string,
  decodePartitions = false,
): JsonObject {
  if (!Number.isInteger(workers) || workers < 1 || workers > 64)
    throw new Error('Maximum conversion workers must be an integer from 1 to 64.')
  tableColumns(columns)
  const result: JsonObject = {
    ...base,
    contractVersion: 'prokrust.ingestion/v1',
    columns: columns
      .filter((c) => c.included)
      .map((column) => {
        const mapping = buildColumnMapping(column)
        if (column.compositeNames.length)
          mapping.source = compositeSource(columns, column.compositeNames)
        else if ('composite' in column.source && !array(column.source.composite).length)
          throw new Error('Choose components for the composite column.')
        return mapping
      }),
    maxParallelWorkers: workers,
  }
  delete result.naiveTimezone
  delete result.partitionRoot
  if (timezone) result.naiveTimezone = timezone
  if (partitionRoot) result.partitionRoot = partitionRoot
  result.percentDecodePartitionValues = decodePartitions
  if (
    array(result.columns)
      .map(object)
      .some((mapping) => {
        const source = object(mapping.source)
        return (
          'partition' in source ||
          array(source.composite).some((part) => 'partition' in object(part))
        )
      }) &&
    !partitionRoot
  )
    throw new Error(
      'Partition mappings require a full bucket-key partition root ending in a slash.',
    )
  if (partitionRoot && (!partitionRoot.endsWith('/') || partitionRoot.startsWith('/')))
    throw new Error('Partition root must be a full bucket-key prefix ending in a slash.')
  return result
}

export function addIdentity(
  columns: EditableColumn[],
  mode: string,
  name: string,
  components: string[],
): EditableColumn[] {
  if (mode === 'Existing column') return columns
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name) || columns.some((c) => c.name === name && c.included))
    throw new Error('Choose a unique valid name for the identity column.')
  let source: JsonObject
  if (mode === 'Generated row ID') {
    source = { generatedRowId: true }
  } else {
    source = compositeSource(columns, components)
  }
  return [
    ...columns,
    editableColumn({ name, physicalType: 'Utf8', semanticType: 'Id', feature: false }, { source }),
  ]
}

export const compositeTypes = ['Int64', 'Utf8', 'Boolean', 'TimestampNanosecondUtc']

function compositeSource(columns: EditableColumn[], components: string[]): JsonObject {
  if (
    components.length < 2 ||
    components.length > 32 ||
    new Set(components).size !== components.length
  )
    throw new Error('Select 2 to 32 distinct composite-key components.')
  return {
    composite: components.map((name) => {
      const matches = columns.filter((c) => c.name === name)
      const column = matches.length === 1 ? matches[0] : undefined
      if (
        !column ||
        !compositeTypes.includes(column.physicalType) ||
        (!('name' in column.source) &&
          !('position' in column.source) &&
          !('partition' in column.source))
      )
        throw new Error(
          'Composite components must be unambiguous Int64 or Utf8, boolean, or timestamp source columns.',
        )
      const mapping = buildColumnMapping(column)
      delete mapping.name
      delete mapping.source
      return { ...column.source, physicalType: column.physicalType, ...mapping }
    }),
  }
}
