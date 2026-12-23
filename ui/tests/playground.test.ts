import { expect, test } from 'vitest'
import {
  appendEventRow,
  entityAlias,
  eventTemplate,
  observationNs,
  observationUtc,
  predictionInput,
  ranking,
  type Description,
} from '../src/playground'

const description: Description = {
  entityDatatype: 'INT64',
  temporal: true,
  completeThroughNs: '1000000001',
  tables: [
    {
      alias: 'events',
      maxRows: 1,
      columns: [{ name: 'node', physicalType: 'Int64', role: 'relation', destination: 'nodes' }],
    },
  ],
}

test('UTC conversion round-trips exact nanoseconds and rejects impossible or ambiguous times', () => {
  for (const ns of ['-9223372036854775808', '-1', '0', '123456789123456789', '9223372036854775807'])
    expect(observationNs(observationUtc(ns))).toBe(ns)
  expect(observationNs('2011-11-23 15:01:59 UTC')).toBe('1322060519000000000')
  for (const invalid of [
    '2026-02-30T00:00:00Z',
    '1970-01-01T00:00:00.0000000001Z',
    '1990-01-01T00:00:00+01:00',
    '9223372036854775808',
  ])
    expect(() => observationNs(invalid)).toThrow()
})

test('event hints infer only an unambiguous root and preserve text keys', () => {
  const table = description.tables[0]
  expect(entityAlias('PREDICT targets.id FOR EACH nodes.id')).toBe('nodes')
  expect(entityAlias('FOR EACH x.id FOR EACH y.id')).toBeUndefined()
  expect(JSON.parse(eventTemplate(table, '0', '001', 'nodes'))).toEqual({ node: '001' })
  expect(JSON.parse(eventTemplate(table, '0', '001'))).toEqual({ node: '<nodes ID>' })
  expect(
    predictionInput({ ...description, entityDatatype: 'BYTES' }, ' 001 ', '1000000001'),
  ).toEqual({ entityId: ' 001 ', timestampNs: '1000000001' })
})

test('request limits reject invalid inputs without rounding integers or ignoring UTF-8 bytes', () => {
  const request = (row: string, alias = 'events', maxBytes = 1024) =>
    predictionInput({ ...description, maxBytes }, '1', '1000000000', { alias, row })
  expect(() => request('{}', 'unknown')).toThrow('allowed')
  for (const invalid of ['{}', 'null', '[]', '{"node":', '{"other":1}'])
    expect(() => request(invalid)).toThrow()
  const row = '{"node":"🚀"}'
  const bytes = new TextEncoder().encode(request(row).context).length
  expect(() => request(row, 'events', bytes - 1)).toThrow('byte')
  expect(request(row, 'events', bytes).context).toBe('{"events":[{"node":"🚀"}]}')
  expect(() => predictionInput(description, '1', '1000000002')).toThrow('coverage')
  expect(() => predictionInput(description, '9223372036854775808', '0')).toThrow('64-bit')
})

test('ranked labels compare typed identity and include missing targets on both sides', () => {
  const row = (type: string) => ({
    entityKey: { type: 'Int64', value: '1' },
    observationTimeNs: null,
    forecastWindows: [],
    prediction: {
      kind: 'labels' as const,
      value: [{ label: { type, value: '1' }, rank: 1, score: 1 }],
    },
  })
  const rows = ranking({ baseline: row('Int64'), withEvent: row('Utf8') })
  expect(rows?.map((r) => [r.target.type, r.baseline?.rank, r.withEvent?.rank])).toEqual([
    ['Utf8', undefined, 1],
    ['Int64', 1, undefined],
  ])
})

test('event hints distinguish numbers and missing links from quoted text', () => {
  const columns = [
    ...description.tables[0].columns!,
    { name: 'weight', role: 'feature' as const, physicalType: 'Float64' },
  ]
  const input = (row: string) =>
    predictionInput({ ...description, tables: [{ ...description.tables[0], columns }] }, '1', '0', {
      alias: 'events',
      row,
    })
  expect(() => input('{"node":"null","weight":3.75}')).toThrow('null without quotes')
  expect(() => input('{"node":null,"weight":"3.75"}')).toThrow('unquoted number')
  expect(input('{"node":null,"weight":3.75}').context).toContain('"weight":3.75')
})

const events: Description = {
  ...description,
  tables: [
    {
      alias: 'events',
      maxRows: 2,
      columns: [
        { name: 'id', role: 'key', physicalType: 'Int64' },
        { name: 'weight', role: 'feature', physicalType: 'Float64' },
      ],
    },
  ],
}

function predictRows(row: string, maxBytes?: number) {
  return predictionInput({ ...events, maxBytes }, '1', '0', { alias: 'events', row })
}

test('single rows and lists use exactly one array, preserving the input order and integer text', () => {
  const first = '{"id":9007199254740993,"weight":0.1}'
  const second = '{"id":"9007199254740994","weight":0.2}'
  const list = '[' + first + ',' + second + ']'
  expect(predictRows(first).context).toBe(predictRows('[' + first + ']').context)
  expect(predictRows(list).context).toBe('{"events":' + list + '}')
  expect(predictRows(appendEventRow(first, second)).context).toContain(first)
  expect(predictRows(appendEventRow('  [' + first + ']\n', second)).context).toContain(first)
  expect(JSON.parse(appendEventRow('[ ]', first))).toHaveLength(1)
  expect(() => predictionInput(description, '1', '0', { alias: 'events', row: list })).toThrow(
    '1 row',
  )
})

test('row validation rejects empty or malformed arrays, duplicate keys and bad later fields', () => {
  for (const invalid of ['[]', '[', '[{}]', '[[]]', '[null]', '[false]', '{"id":1},{"id":2}'])
    expect(() => predictRows(invalid)).toThrow()
  const first = '{"id":1,"weight":1}'
  for (const invalid of [
    'null',
    '[]',
    '{}',
    '{"id":2}',
    '{"id":2,"weight":"1"}',
    '{"id":null,"weight":1}',
  ])
    expect(() => predictRows('[' + first + ',' + invalid + ']')).toThrow('Row 2')
  expect(() => predictRows('[' + first + ',{"id":"1","weight":1}]')).toThrow('unique')
})

test('multiple rows share one UTF-8 byte limit even without schema hints', () => {
  const row = '[{"id":"☀"},{"id":"🌑"}]'
  const send = (maxBytes: number) =>
    predictionInput(
      { ...description, tables: [{ alias: 'events', maxRows: 2 }], maxBytes },
      '1',
      '0',
      { alias: 'events', row },
    )
  const context = '{"events":' + row + '}'
  const bytes = new TextEncoder().encode(context).length
  expect(send(bytes).context).toBe(context)
  expect(() => send(bytes - 1)).toThrow('byte')
})
