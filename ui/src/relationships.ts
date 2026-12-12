import { sourceTableName } from './table-definition'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { array, object, text, field } from './resources'
export type ColumnInfo = {
  name: string
  physicalType: string
  semanticType: string
  feature: boolean
}
export type Endpoint = { table: string; column: string }
export type Relation = {
  name: string
  source: Endpoint
  destination: Endpoint
  missingDestination: 'Error' | 'Warning'
}
export type GraphDraft = {
  tables: Record<string, { tableRef: { name: string } }>
  relations: Relation[]
}
export function columns(table?: Resource): ColumnInfo[] {
  return array(table?.spec?.columns).map((c) => ({
    name: text(field(c, 'name')),
    physicalType: text(field(c, 'physicalType')),
    semanticType: text(field(c, 'semanticType')),
    feature: field(c, 'feature') === true,
  }))
}
export const primary = (table?: Resource) =>
  columns(table).find((c) => c.name === table?.spec?.primaryKey && c.semanticType === 'Id')
export function draft(graph?: Resource): GraphDraft {
  return JSON.parse(
    JSON.stringify({
      ...object(graph?.spec),
      tables: object(graph?.spec?.tables),
      relations: array(graph?.spec?.relations),
    }),
  ) as GraphDraft
}
const identifier = /^[a-z0-9_-]{1,63}$/
export function uniqueName(base: string, used: string[], max = 55): string {
  const stem =
    base
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, max) || 'table'
  let name = stem,
    i = 2
  while (
    used.includes(name) ||
    used.includes(name + '-reverse') ||
    used.some((n) => n + '-reverse' === name)
  ) {
    const suffix = '-' + i++
    name = stem.slice(0, max - suffix.length) + suffix
  }
  return name
}
export function eligible(d: GraphDraft, tables: Resource[], source: Endpoint): Endpoint[] {
  const from = columns(tables.find((t) => t.name === d.tables[source.table]?.tableRef.name)).find(
    (c) => c.name === source.column,
  )
  if (!from || from.semanticType !== 'Id') return []
  return Object.entries(d.tables).flatMap(([alias, ref]) => {
    const pk = primary(tables.find((t) => t.name === ref.tableRef.name))
    return pk && pk.physicalType === from.physicalType ? [{ table: alias, column: pk.name }] : []
  })
}
export function relation(d: GraphDraft, source: Endpoint, destination: Endpoint): Relation {
  return {
    name: uniqueName(
      `${source.table}-${source.column}-${destination.table}`,
      d.relations.map((r) => r.name),
    ),
    source: { ...source },
    destination: { ...destination },
    missingDestination: 'Error',
  }
}
export function tableFor(d: GraphDraft, tables: Resource[], alias: string) {
  return tables.find((t) => t.name === d.tables[alias]?.tableRef.name)
}
export function likelyKey(name: string) {
  return /^id$/i.test(name) || /_id$/i.test(name) || /[a-z0-9](?:Id|ID)$/.test(name)
}
export function displayedColumns(
  d: GraphDraft,
  tables: Resource[],
  alias: string,
  expanded = false,
) {
  const table = tableFor(d, tables, alias)
  const types = new Set(
    Object.keys(d.tables)
      .map((a) => primary(tableFor(d, tables, a))?.physicalType)
      .filter(Boolean),
  )
  return columns(table).filter(
    (c) =>
      c.name === table?.spec?.primaryKey ||
      c.semanticType === 'Id' ||
      (types.has(c.physicalType) && (expanded || likelyKey(c.name))),
  )
}
export function endpointIssue(d: GraphDraft, tables: Resource[], endpoint: Endpoint) {
  const column = columns(tableFor(d, tables, endpoint.table)).find(
    (c) => c.name === endpoint.column,
  )
  if (!column) return 'Select a source column.'
  if (column.semanticType !== 'Id')
    return 'Requires Id role. Edit the Table definition explicitly before linking.'
  if (!eligible(d, tables, endpoint).length)
    return 'No destination primary key has the same physical type.'
  return ''
}
function canonical(value: string) {
  return value
    .replace(/([a-z0-9])([A-Z])/g, '$1_$2')
    .toLowerCase()
    .replace(/[- ]/g, '_')
}
function singular(value: string) {
  return value.replace(/ies$/, 'y').replace(/(?<!s)s$/, '')
}
function entityNames(table?: Resource) {
  if (!table) return []
  const name = canonical(table.name)
  const pk = canonical(primary(table)?.name || '')
  const sourceEntity = canonical(sourceTableName(table))
  // Exact bounded names or a declared named PK; never guess a suffix of a generated resource name.
  return [
    ...new Set([
      ...(sourceEntity && sourceEntity.length <= 40 && sourceEntity.split('_').length <= 3
        ? [singular(sourceEntity)]
        : []),
      ...(name.length <= 40 && name.split('_').length <= 3 ? [singular(name)] : []),
      ...(pk.endsWith('_id') && pk !== '_id' ? [singular(pk.slice(0, -3))] : []),
    ]),
  ].filter(Boolean)
}
export function suggestions(d: GraphDraft, tables: Resource[]) {
  const seen = new Set(
    d.relations.map((r) =>
      [JSON.stringify(r.source), JSON.stringify(r.destination)].sort().join('|'),
    ),
  )
  const result: {
    source: Endpoint
    destination: Endpoint
    reason: string
    requiresIdRole: boolean
    score: number
  }[] = []
  for (const [alias] of Object.entries(d.tables)) {
    const table = tableFor(d, tables, alias)
    for (const c of columns(table)) {
      const key = canonical(c.name)
      if (
        !key.endsWith('_id') ||
        key === '_id' ||
        c.name === table?.spec?.primaryKey ||
        d.relations.some((r) => r.source.table === alias && r.source.column === c.name)
      )
        continue
      const entity = singular(key.slice(0, -3))
      const candidates = Object.keys(d.tables)
        .flatMap((target) => {
          if (target === alias) return []
          const destinationTable = tableFor(d, tables, target),
            pk = primary(destinationTable)
          if (!pk || !c.physicalType || pk.physicalType !== c.physicalType) return []
          const scores = entityNames(destinationTable).flatMap((name) =>
            entity === name ? [100] : entity.endsWith('_' + name) ? [80] : [],
          )
          return scores.length
            ? [{ destination: { table: target, column: pk.name }, score: Math.max(...scores) }]
            : []
        })
        .sort((a, b) => b.score - a.score)
      const best = candidates[0]
      if (!best || candidates.filter((x) => x.score === best.score).length !== 1) continue
      const source = { table: alias, column: c.name },
        edge = [JSON.stringify(source), JSON.stringify(best.destination)].sort().join('|')
      if (seen.has(edge)) continue
      seen.add(edge)
      result.push({
        source,
        destination: best.destination,
        score: best.score,
        requiresIdRole: c.semanticType !== 'Id',
        reason: `Named foreign key ${c.name} matches the destination entity and its ${c.physicalType} primary key.${c.semanticType !== 'Id' ? ' Requires Id role on the source column.' : ''}`,
      })
    }
  }
  return result.sort(
    (a, b) => b.score - a.score || JSON.stringify(a.source).localeCompare(JSON.stringify(b.source)),
  )
}
export function applyRelationship(
  d: GraphDraft,
  tables: Resource[],
  source: Endpoint,
  destination: Endpoint,
  index?: number,
): string[] {
  if (index !== undefined && !d.relations[index]) return ['Relationship no longer exists.']
  const next = relation(d, source, destination),
    old = index === undefined ? undefined : d.relations[index]
  const row = old
    ? {
        ...old,
        source: { ...old.source, ...source },
        destination: { ...old.destination, ...destination },
      }
    : next
  const candidate = { ...d, relations: [...d.relations] }
  if (index === undefined) candidate.relations.push(row)
  else candidate.relations.splice(index, 1, row)
  const errors = validate(candidate, tables)
  if (!errors.length) d.relations = candidate.relations
  return errors
}
export function validate(d: GraphDraft, tables: Resource[]): string[] {
  const errors: string[] = []
  const names = new Set<string>(),
    sources = new Set<string>()
  if (!Object.keys(d.tables).length) errors.push('Select at least one table.')
  for (const [alias, ref] of Object.entries(d.tables)) {
    if (!identifier.test(alias)) errors.push(`Invalid table alias: ${alias}.`)
    if (!tables.some((t) => t.name === ref.tableRef.name))
      errors.push(`Table ${ref.tableRef.name} is unavailable. Reload tables.`)
  }
  for (const r of d.relations) {
    if (!identifier.test(r.name) || names.has(r.name))
      errors.push('Relationship names must be valid and unique.')
    names.add(r.name)
    const source = `${r.source.table}\0${r.source.column}`
    if (sources.has(source))
      errors.push(`Source ${r.source.table}.${r.source.column} already has a link.`)
    sources.add(source)
    if (
      !eligible(d, tables, r.source).some(
        (e) => e.table === r.destination.table && e.column === r.destination.column,
      )
    )
      errors.push(`Incompatible keys in ${r.name}.`)
    if (!['Error', 'Warning'].includes(r.missingDestination))
      errors.push(`Invalid unmatched-key policy in ${r.name}.`)
  }
  if (d.relations.some((r) => names.has(r.name + '-reverse')))
    errors.push('Relationship name collides with a generated reverse name.')
  return [...new Set(errors)]
}
