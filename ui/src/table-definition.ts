import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { JsonObject } from '@bufbuild/protobuf'
import { array, field, object, text } from './resources'
import { sameObject } from './object-draft'
export const cloneSpec = (spec: JsonObject | undefined): JsonObject =>
  JSON.parse(JSON.stringify(spec || {}))
export function bigQueryTableIssue(value: unknown) {
  const selector = object(value)
  if (
    selector.kind !== 'table' ||
    typeof selector.dataset !== 'string' ||
    typeof selector.table !== 'string' ||
    !selector.table ||
    !selector.dataset
  )
    return 'Choose a BigQuery table in a dataset.'
  if (
    !/^[A-Za-z0-9_]{1,256}$/.test(selector.dataset) ||
    !/^[A-Za-z0-9_-]{1,256}$/.test(selector.table)
  )
    return 'Enter a valid BigQuery dataset and table name.'
  return ''
}
export function tableDefinitionIssues(spec: JsonObject): string[] {
  const columns = array(spec.columns).map(object)
  const issues: string[] = []
  if (['apiVersion', 'kind', 'name'].some((key) => !field(spec, 'source.connectionRef.' + key)))
    issues.push('A namespaced source connection is required.')
  const config = field(spec, 'source.selector.config')
  if (
    !field(spec, 'source.selector.schemaVersion') ||
    !config ||
    Array.isArray(config) ||
    typeof config !== 'object'
  )
    issues.push('Choose a source or enter one manually.')
  else if (
    field(spec, 'source.connectionRef.apiVersion') === 'google.sources.prokrust.ai/v1beta1' &&
    field(spec, 'source.connectionRef.kind') === 'BigQueryConnection' &&
    field(spec, 'source.selector.schemaVersion') === 'v1'
  ) {
    const issue = bigQueryTableIssue(config)
    if (issue) issues.push(issue)
  }
  if (!columns.length) issues.push('At least one column is required.')
  if (new Set(columns.map((c) => c.name)).size !== columns.length)
    issues.push('Column names must be unique.')
  if (columns.some((c) => !/^[A-Za-z_][A-Za-z0-9_]*$/.test(text(c.name))))
    issues.push('Each column needs a valid name.')
  if (
    !columns.some(
      (c) =>
        c.name === spec.primaryKey &&
        c.semanticType === 'Id' &&
        ['Int64', 'Utf8'].includes(text(c.physicalType)),
    )
  )
    issues.push('Primary key must name an Int64 or Utf8 Id column.')
  if (spec.featureTimePolicy === 'RowEventTime') {
    if (
      !columns.some(
        (c) =>
          c.name === spec.eventTime &&
          c.semanticType === 'Timestamp' &&
          c.physicalType === 'TimestampNanosecondUtc',
      )
    )
      issues.push(
        'RowEventTime requires an event-time Timestamp column with TimestampNanosecondUtc physical type.',
      )
  } else if (spec.featureTimePolicy === 'Static') {
    if ('eventTime' in spec) issues.push('Static definitions must omit eventTime.')
  } else issues.push('Select Static or RowEventTime feature-time policy.')
  if (
    spec.candidateEndTime != null &&
    !columns.some(
      (c) =>
        c.name === spec.candidateEndTime &&
        c.semanticType === 'Timestamp' &&
        c.physicalType === 'TimestampNanosecondUtc',
    )
  )
    issues.push(
      'Candidate end time must name a Timestamp column with TimestampNanosecondUtc physical type.',
    )
  for (const column of columns) {
    const allowed: Record<string, string[]> = {
      Id: ['Int64', 'Utf8'],
      Numerical: ['Int64', 'Float64'],
      Categorical: ['Boolean', 'Int64', 'Float64', 'Utf8'],
      Timestamp: ['TimestampNanosecondUtc'],
      Text: ['Utf8'],
      Multicategorical: ['ListBoolean', 'ListInt64', 'ListUtf8'],
    }
    if (
      column.semanticType !== 'Ignored' &&
      !allowed[text(column.semanticType)]?.includes(text(column.physicalType))
    )
      issues.push(`Column ${text(column.name)} has incompatible physical and semantic types.`)
    if (
      column.feature === true &&
      (!['Numerical', 'Categorical'].includes(text(column.semanticType)) ||
        (column.semanticType === 'Categorical' && column.physicalType === 'Float64'))
    ) {
      const roles: Record<string, string> = {
        Int64: 'Numerical or Categorical',
        Float64: 'Numerical',
        Boolean: 'Categorical',
        Utf8: 'Categorical',
      }
      const role = roles[text(column.physicalType)]
      const reason = `Column ${text(column.name)} cannot be used as a model feature with role ${text(column.semanticType)} and type ${text(column.physicalType)}.`
      issues.push(
        reason +
          (role
            ? ` Change its semantic role to ${role}, or clear the Feature checkbox.`
            : ' Clear the Feature checkbox.'),
      )
    }
    if (column.multicategoricalDelimiter != null) {
      const delimiter = column.multicategoricalDelimiter
      if (
        typeof delimiter !== 'string' ||
        [...delimiter].length < 1 ||
        [...delimiter].length > 64 ||
        column.semanticType !== 'Multicategorical' ||
        column.physicalType !== 'ListUtf8'
      )
        issues.push(
          `Column ${text(column.name)} requires a nonempty delimiter of at most 64 characters on a Multicategorical ListUtf8 column.`,
        )
      if (!spec.ingestion) issues.push('A delimiter requires an explicit ingestion recipe.')
    }
  }
  return issues
}
export function changedSpecFields(before: JsonObject, after: JsonObject): string[] {
  return [...new Set([...Object.keys(before), ...Object.keys(after)])]
    .filter((key) => !sameObject(before[key], after[key]))
    .sort()
}

export function frozenDefinition(resource: Resource): Resource {
  return {
    ...resource,
    spec: cloneSpec(resource.spec),
    labels: { ...resource.labels },
    annotations: { ...resource.annotations },
  }
}

/** Change one column field without rebuilding source/ingestion or choosing a primary key. */
export function patchTableColumn(
  spec: JsonObject,
  index: number,
  key: string,
  value: import('@bufbuild/protobuf').JsonValue | undefined,
): JsonObject {
  const next = cloneSpec(spec)
  const columns = array(next.columns)
  if (!columns[index]) return next
  const column = { ...object(columns[index]) }
  if (value === undefined) delete column[key]
  else column[key] = value
  columns[index] = column
  next.columns = columns
  return next
}
export function makeIdSpec(spec: JsonObject, name: string): JsonObject {
  const index = array(spec.columns)
    .map(object)
    .findIndex((column) => column.name === name)
  if (index < 0) throw new Error('The selected column is no longer present.')
  const column = object(array(spec.columns)[index])
  if (!['Int64', 'Utf8'].includes(text(column.physicalType)))
    throw new Error(
      'Id role requires an Int64 or Utf8 physical type. Change the physical type explicitly before applying this role.',
    )
  return patchTableColumn(spec, index, 'semanticType', 'Id')
}

export function sourceTableName(table?: Resource): string {
  if (
    field(table?.spec, 'source.connectionRef.apiVersion') !==
      'google.sources.prokrust.ai/v1beta1' ||
    field(table?.spec, 'source.connectionRef.kind') !== 'BigQueryConnection' ||
    field(table?.spec, 'source.selector.config.kind') !== 'table'
  )
    return ''
  return text(field(table?.spec, 'source.selector.config.table')).trim()
}
