import { coverageRange } from './utc-time'

type Column = {
  name: string
  physicalType: string
  role: 'key' | 'time' | 'relation' | 'feature'
  destination?: string
}
export type EventTable = { alias: string; maxRows: number; columns?: Column[] }
export type Description = {
  entityDatatype: 'INT64' | 'BYTES'
  temporal: boolean
  completeThroughNs?: string
  tables: EventTable[]
  maxBytes?: number
}

export function entityAlias(pql: unknown) {
  if (typeof pql !== 'string') return
  const matches = [...pql.matchAll(/\bFOR\s+EACH\s+([a-z0-9_-]{1,63})\.[a-z0-9_-]{1,63}(?=\s|$)/g)]
  if (matches.length === 1) return matches[0][1]
}

function int64(text: string, field: string) {
  if (!/^(0|-?[1-9]\d{0,18})$/.test(text) || String(BigInt.asIntN(64, BigInt(text))) !== text)
    throw new Error(field + ' must be a signed 64-bit integer.')
  return text
}

const second = 1_000_000_000n

export function observationNs(input: string) {
  const text = input.trim()
  if (/^-?\d+$/.test(text)) return int64(text, 'Unix nanoseconds')
  const utc = text.replace(/ UTC$/, 'Z').replace(' ', 'T')
  let completeThrough
  try {
    completeThrough = coverageRange('', utc.endsWith('Z') ? utc : utc + 'Z').completeThrough
  } catch {
    throw new Error('Enter a UTC date and time with seconds or Unix nanoseconds.')
  }
  const [whole, fraction = ''] = completeThrough.slice(0, -1).split('.')
  return int64(
    String(BigInt(Date.parse(whole + 'Z')) * 1_000_000n + BigInt(fraction.padEnd(9, '0'))),
    'Unix nanoseconds',
  )
}

export function observationUtc(ns: string) {
  const n = BigInt(int64(ns, 'Unix nanoseconds'))
  const fraction = ((n % second) + second) % second
  const time = new Date(Number((n - fraction) / second) * 1000).toISOString().slice(0, 19)
  return time + (fraction ? '.' + String(fraction).padStart(9, '0').replace(/0+$/, '') : '') + 'Z'
}

function placeholder(col: Column) {
  if (col.role === 'key') return '<new ' + col.physicalType + ' key>'
  if (col.role === 'time') return '<Unix nanoseconds>'
  if (col.role === 'relation' && col.destination) return '<' + col.destination + ' ID>'
  return '<' + col.physicalType + '>'
}

export function eventTemplate(
  table: EventTable,
  time: string,
  entityId: string,
  entityAlias?: string,
) {
  const fields = table.columns?.map((col) => {
    let value = placeholder(col)
    if (col.role === 'time' && time) {
      try {
        value = observationNs(time)
      } catch {
        /* Show the placeholder while the time is incomplete. */
      }
    }
    if (col.role === 'relation' && entityAlias && col.destination === entityAlias && entityId)
      value = entityId
    return [col.name, value]
  })
  return JSON.stringify(Object.fromEntries(fields ?? []), null, 2)
}

export function predictionInput(
  description: Description,
  entityId: string,
  time: string,
  event?: { alias: string; row: string },
) {
  if (!entityId) throw new Error('Enter an entity ID from the graph.')
  if (description.entityDatatype === 'INT64') int64(entityId, 'Entity ID')
  const timestampNs = description.temporal ? observationNs(time) : undefined
  if (
    timestampNs &&
    description.completeThroughNs &&
    BigInt(timestampNs) > BigInt(description.completeThroughNs)
  )
    throw new Error('Choose a time within snapshot coverage so the baseline can run.')
  if (!event) return { entityId, timestampNs }
  const table = description.tables.find((t) => t.alias === event.alias)
  if (!table || table.maxRows < 1) throw new Error('Choose an allowed event table.')
  // Only parse for validation. Re-encoding JSON numbers can silently round 64-bit IDs.
  const context = '{' + JSON.stringify(table.alias) + ':[' + event.row + ']}'
  if (description.maxBytes && new TextEncoder().encode(context).length > description.maxBytes)
    throw new Error('Event context exceeds the ' + description.maxBytes + '-byte limit.')
  let row
  try {
    row = JSON.parse(event.row)
  } catch {
    throw new Error('Enter valid JSON for the event row.')
  }
  if (!row || typeof row !== 'object' || Array.isArray(row) || !Object.keys(row).length)
    throw new Error('Enter one event row as a JSON object.')
  for (const col of table.columns ?? []) {
    if (!Object.hasOwn(row, col.name) || row[col.name] === placeholder(col))
      throw new Error('Enter a value for ' + col.name + ' in the event row.')
    const value = row[col.name]
    if (value === null) continue
    if (col.physicalType === 'Float64' && !Number.isFinite(value))
      throw new Error('Enter an unquoted number for ' + col.name + '.')
    if (col.physicalType === 'Boolean' && typeof value !== 'boolean')
      throw new Error('Enter true or false without quotes for ' + col.name + '.')
    if (col.physicalType === 'Int64' && value === 'null' && col.role === 'relation')
      throw new Error('Use null without quotes for an absent link in ' + col.name + '.')
  }
  return { entityId, timestampNs, context }
}

type Value = { type: string; value: string | boolean | number }
type Ranked = ({ key: Value } | { label: Value }) & { rank: number; score: number }
type Prediction =
  | { kind: 'links' | 'labels'; value: Ranked[] }
  | { kind: 'class'; value: { label: Value; probabilities: number[] } }
  | { kind: 'regression'; value: number }
  | { kind: 'forecast'; value: number[] }
type Row = {
  entityKey: Value
  observationTimeNs: string | null
  prediction: Prediction
  forecastWindows: { horizonIndex: number; startNs: string; endNs: string }[]
}
export type Predictions = { baseline: Row; withEvent?: Row }

export function ranking(result: Predictions) {
  const rows = new Map<string, { target: Value; baseline?: Ranked; withEvent?: Ranked }>()
  // Show event order first and append targets that left the returned ranking.
  for (const side of ['withEvent', 'baseline'] as const) {
    const prediction = result[side]?.prediction
    if (!prediction) continue
    if (prediction.kind !== 'links' && prediction.kind !== 'labels') return
    for (const item of prediction.value) {
      const target = 'key' in item ? item.key : item.label
      const key = JSON.stringify([target.type, target.value])
      const entry = rows.get(key) ?? { target }
      entry[side] = item
      rows.set(key, entry)
    }
  }
  return Array.from(rows.values())
}
