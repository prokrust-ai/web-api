import { describe, it, expect } from 'vitest'
import { object } from '../src/resources'
import {
  editableColumn,
  suggestedColumns,
  tableColumns,
  buildColumnMapping,
  buildIngestion,
  addIdentity,
} from '../src/ingestion'

describe('accepted source interpretation', () => {
  it('keeps source spelling and identity separate from the canonical alias', () => {
    const [column] = suggestedColumns({
      columns: [
        { name: 'order_id', physicalType: 'Utf8', semanticType: 'Categorical', feature: false },
      ],
      ingestion: { columns: [{ name: 'order_id', source: { name: 'Order ID' } }] },
    })
    column!.name = 'business_id'
    expect(buildColumnMapping(column!)).toEqual({
      name: 'business_id',
      source: { name: 'Order ID' },
    })
    expect(tableColumns([column!])[0]).not.toHaveProperty('source')
  })
  it('does not turn empty or NA text into null without a choice', () => {
    const column = editableColumn({ name: 'id', physicalType: 'Utf8', semanticType: 'Id' })
    expect(buildColumnMapping(column)).not.toHaveProperty('nullTokens')
    expect(buildColumnMapping(column)).not.toHaveProperty('emptyIsNull')
    column.nullTokens = 'NA\n NULL '
    column.emptyIsNull = 'Preserve'
    expect(buildColumnMapping(column)).toMatchObject({
      nullTokens: ['NA', ' NULL '],
      emptyIsNull: false,
    })
  })
  it('requires disjoint boolean interpretations', () => {
    const column = editableColumn({ name: 'flag', physicalType: 'Boolean' })
    column.trueValues = 'yes\n1'
    column.falseValues = 'no\n0'
    expect(buildColumnMapping(column).boolean).toEqual({
      trueValues: ['yes', '1'],
      falseValues: ['no', '0'],
    })
    column.falseValues = 'yes'
    expect(() => buildColumnMapping(column)).toThrow('disjoint')
  })
  it('keeps explicit time and precision choices in the persisted recipe', () => {
    const column = editableColumn({ name: 'time', physicalType: 'TimestampNanosecondUtc' })
    column.timestampFormat = '%Y-%m-%d'
    column.timezone = 'America/Los_Angeles'
    expect(buildIngestion({}, [column], '', 8, '').columns).toEqual([
      {
        name: 'time',
        source: { name: 'time' },
        timestamp: { format: '%Y-%m-%d', naiveTimezone: 'America/Los_Angeles' },
      },
    ])
    expect(() => buildIngestion({}, [column], '', 0, '')).toThrow('workers')
    expect(() => buildIngestion({}, [column], '', 65, '')).toThrow('workers')
  })
  it('constructs matching typed composite input recipes and rejects floating components', () => {
    const a = editableColumn({ name: 'store', physicalType: 'Utf8' })
    const b = editableColumn({ name: 'order', physicalType: 'Int64' })
    const columns = addIdentity([a, b], 'Composite key', 'key', ['store', 'order'])
    expect(buildColumnMapping(columns[2]!).source).toEqual({
      composite: [
        { name: 'store', physicalType: 'Utf8' },
        { name: 'order', physicalType: 'Int64' },
      ],
    })
    b.physicalType = 'Float64'
    expect(() => addIdentity([a, b], 'Composite key', 'key', ['store', 'order'])).toThrow(
      'Int64 or Utf8',
    )
  })
  it('builds a foreign composite key from omitted typed source columns', () => {
    const at = editableColumn(
      { name: 'at', physicalType: 'TimestampNanosecondUtc' },
      { source: { name: 'local time' } },
    )
    at.timestampFormat = '%Y-%m-%d %H:%M:%S'
    at.timezone = 'America/Los_Angeles'
    at.included = false
    const active = editableColumn({ name: 'active', physicalType: 'Boolean' })
    active.trueValues = 'Y'
    active.falseValues = 'N'
    active.nullTokens = 'UNKNOWN'
    active.included = false
    const foreign = editableColumn(
      { name: 'parent_key', physicalType: 'Utf8', semanticType: 'Id' },
      { source: { composite: [] } },
    )
    foreign.compositeNames = ['at', 'active']
    const columns = [at, active, foreign]
    expect(tableColumns(columns)).toEqual([
      { name: 'parent_key', physicalType: 'Utf8', semanticType: 'Id', feature: false },
    ])
    expect(buildIngestion({}, columns, '', 4, '').columns).toEqual([
      {
        name: 'parent_key',
        source: {
          composite: [
            {
              name: 'local time',
              physicalType: 'TimestampNanosecondUtc',
              timestamp: { format: '%Y-%m-%d %H:%M:%S', naiveTimezone: 'America/Los_Angeles' },
            },
            {
              name: 'active',
              physicalType: 'Boolean',
              nullTokens: ['UNKNOWN'],
              boolean: { trueValues: ['Y'], falseValues: ['N'] },
            },
          ],
        },
      },
    ])
    foreign.compositeNames = []
    expect(() => buildIngestion({}, columns, '', 4, '')).toThrow('Choose components')
  })
  it('requires explicit generated identities and preserves selected-column accounting', () => {
    const column = editableColumn({ name: 'value', physicalType: 'Float64' })
    expect(addIdentity([column], 'Existing column', '', [])).toHaveLength(1)
    const generated = addIdentity([column], 'Generated row ID', 'row_id', [])
    expect(buildColumnMapping(generated[1]!).source).toEqual({ generatedRowId: true })
    column.included = false
    expect(tableColumns(generated)).toEqual([
      { name: 'row_id', physicalType: 'Utf8', semanticType: 'Id', feature: false },
    ])
    expect(() => addIdentity(generated, 'Generated row ID', 'row_id', [])).toThrow('unique')
  })
  it('persists each composite component interpretation and rejects missing partition roots', () => {
    const id = editableColumn({ name: 'code', physicalType: 'Utf8' })
    id.nullTokens = 'MISSING'
    id.emptyIsNull = 'Preserve'
    const store = editableColumn(
      { name: 'store', physicalType: 'Int64' },
      { source: { partition: 'store' } },
    )
    store.groupingSeparator = ','
    const columns = addIdentity([id, store], 'Composite key', 'key', ['code', 'store'])
    expect(object(buildColumnMapping(columns[2]!).source).composite).toEqual([
      { name: 'code', physicalType: 'Utf8', nullTokens: ['MISSING'], emptyIsNull: false },
      { partition: 'store', physicalType: 'Int64', number: { groupingSeparator: ',' } },
    ])
    expect(() => buildIngestion({}, columns, '', 4, '')).toThrow('partition root')
    expect(buildIngestion({}, columns, '', 4, 'source/orders/', true)).toMatchObject({
      partitionRoot: 'source/orders/',
      percentDecodePartitionValues: true,
    })
  })
})
