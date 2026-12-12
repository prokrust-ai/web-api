import type { JsonObject } from '@bufbuild/protobuf'
import { resource } from './mock-api'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { describe, expect, it } from 'vitest'
import {
  cloneSpec,
  tableDefinitionIssues,
  changedSpecFields,
  frozenDefinition,
  makeIdSpec,
  patchTableColumn,
} from '../src/table-definition'
const table = {
  source: {
    connectionRef: {
      apiVersion: 'google.sources.prokrust.ai/v1beta1',
      kind: 'BigQueryConnection',
      name: 'source',
    },
    selector: { schemaVersion: 'v1', config: { kind: 'table', dataset: 'sales', table: 'orders' } },
  },
  columns: [
    { name: 'id', physicalType: 'Int64', semanticType: 'Id', feature: false },
    {
      name: 'at',
      physicalType: 'TimestampNanosecondUtc',
      semanticType: 'Timestamp',
      feature: false,
    },
  ],
  primaryKey: 'id',
  featureTimePolicy: 'Static',
  ingestion: {
    contractVersion: 'prokrust.ingestion/v1',
    columns: [{ name: 'at', timestamp: { naiveTimezone: 'UTC', format: '%Y' } }],
  },
  advanced: { untouched: [1, true, 'x'] },
}
describe('complete Table edits', () => {
  it('requires a physical table for the BigQuery v1 source selector', () => {
    const invalid: JsonObject[] = [
      {},
      { kind: 'dataset', dataset: 'sales' },
      { kind: 'table', dataset: 'sales', table: '' },
      { kind: 'table', dataset: 'sales', table: 'invalid/table' },
    ]
    for (const config of invalid) {
      expect(
        tableDefinitionIssues({
          ...table,
          source: { ...table.source, selector: { schemaVersion: 'v1', config } },
        }),
      ).toEqual([expect.stringContaining('BigQuery')])
    }
  })
  it('accepts supported v2 column types and candidate availability metadata', () => {
    const spec = {
      ...table,
      candidateEndTime: 'at',
      columns: [
        ...table.columns,
        { name: 'text', physicalType: 'Utf8', semanticType: 'Text', feature: false },
        {
          name: 'float_category',
          physicalType: 'Float64',
          semanticType: 'Categorical',
          feature: false,
        },
        ...['ListBoolean', 'ListInt64', 'ListUtf8'].map((physicalType, index) => ({
          name: `tags${index}`,
          physicalType,
          semanticType: 'Multicategorical',
          feature: false,
        })),
        {
          name: 'encoded',
          physicalType: 'ListUtf8',
          semanticType: 'Multicategorical',
          feature: false,
          multicategoricalDelimiter: ',',
        },
      ],
    }
    expect(tableDefinitionIssues(spec)).toEqual([])
    expect(cloneSpec(spec)).toEqual(spec)
  })
  it('rejects unsupported feature roles, delimiters, and candidate timestamps', () => {
    const column = {
      name: 'value',
      physicalType: 'ListUtf8',
      semanticType: 'Multicategorical',
      feature: false,
    }
    const issues = (value: object, overrides: object = {}) =>
      tableDefinitionIssues({
        ...table,
        ...overrides,
        columns: [...table.columns, { ...column, ...value }],
      }).join(' ')
    expect(
      issues({ name: 'latitude', physicalType: 'Float64', semanticType: 'Ignored', feature: true }),
    ).toContain('with role Ignored and type Float64. Change its semantic role to Numerical')
    expect(issues({ feature: true })).toContain('cannot be used as a model feature')
    expect(issues({ semanticType: 'Text', physicalType: 'Utf8', feature: true })).toContain(
      'cannot be used as a model feature',
    )
    expect(
      issues({ semanticType: 'Categorical', physicalType: 'Float64', feature: true }),
    ).toContain('cannot be used as a model feature')
    expect(issues({ multicategoricalDelimiter: '' })).toContain('nonempty delimiter')
    expect(issues({ multicategoricalDelimiter: '😀'.repeat(65) })).toContain('64 characters')
    expect(issues({ physicalType: 'ListInt64', multicategoricalDelimiter: ',' })).toContain(
      'nonempty delimiter',
    )
    expect(issues({ multicategoricalDelimiter: ',' }, { ingestion: undefined })).toContain(
      'explicit ingestion',
    )
    expect(issues({}, { candidateEndTime: 'id' })).toContain('Candidate end time')
    expect(issues({}, { candidateEndTime: 'missing' })).toContain('Candidate end time')
    expect(issues({ multicategoricalDelimiter: '😀'.repeat(64) })).toBe('')
  })
  it('clears only the optional delimiter and preserves other column metadata', () => {
    const before = {
      ...table,
      columns: [
        ...table.columns,
        {
          name: 'tags',
          physicalType: 'ListUtf8',
          semanticType: 'Multicategorical',
          feature: false,
          multicategoricalDelimiter: ',',
          future: { keep: true },
        },
      ],
    }
    const after = patchTableColumn(before, 2, 'multicategoricalDelimiter', undefined)
    expect(Array.isArray(after.columns) && after.columns[2]).toEqual({
      name: 'tags',
      physicalType: 'ListUtf8',
      semanticType: 'Multicategorical',
      feature: false,
      future: { keep: true },
    })
    expect(before.columns[2]).toMatchObject({ multicategoricalDelimiter: ',' })
  })
  it('preserves nested source/mappings and unrecognized fields during a policy-only correction', () => {
    const draft = cloneSpec(table)
    draft.featureTimePolicy = 'RowEventTime'
    draft.eventTime = 'at'
    expect(tableDefinitionIssues(draft)).toEqual([])
    expect(changedSpecFields(table, draft)).toEqual(['eventTime', 'featureTimePolicy'])
    expect(draft.ingestion).toEqual(table.ingestion)
    expect(draft.advanced).toEqual(table.advanced)
    expect(table.featureTimePolicy).toBe('Static')
  })
  it('rejects missing/incorrect event-time roles and Static event-time residue', () => {
    expect(tableDefinitionIssues({ ...table, featureTimePolicy: 'RowEventTime' }).join()).toContain(
      'requires an event-time',
    )
    expect(
      tableDefinitionIssues({
        ...table,
        featureTimePolicy: 'RowEventTime',
        eventTime: 'id',
      }).join(),
    ).toContain('requires an event-time')
    expect(tableDefinitionIssues({ ...table, eventTime: 'at' }).join()).toContain(
      'must omit eventTime',
    )
  })
  it('keeps Ignored as a retained semantic role and validates physical/role compatibility', () => {
    expect(
      tableDefinitionIssues({
        ...table,
        columns: [
          ...table.columns,
          { name: 'retained', semanticType: 'Ignored', physicalType: 'Utf8', feature: false },
        ],
      }),
    ).toEqual([])
    expect(
      tableDefinitionIssues({
        ...table,
        columns: [{ name: 'id', semanticType: 'Id', physicalType: 'Float64' }],
      }).join(),
    ).toContain('Int64 or Utf8')
  })
})

it('keeps original UID/version and spec when an external resource object changes in place', () => {
  const live = resource('frozen', cloneSpec(table)) as unknown as Resource
  const frozen = frozenDefinition(live)
  live.uid = 'replacement'
  live.resourceVersion = 'newer'
  live.spec!.primaryKey = 'changed'
  expect(frozen.uid).toBe('frozen-uid')
  expect(frozen.resourceVersion).toBe('1')
  expect(frozen.spec!.primaryKey).toBe('id')
})

it('changes only the explicitly selected Id role and retains the existing primary key and source settings', () => {
  const before = {
    ...cloneSpec(table),
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'source',
      },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'sales', table: 'orders' },
      },
    },
    columns: [
      ...table.columns,
      {
        name: 'sku',
        semanticType: 'Categorical',
        physicalType: 'Utf8',
        feature: true,
        futureColumnSetting: { keep: true },
      },
    ],
  }
  const next = makeIdSpec(before, 'sku')
  expect(next.primaryKey).toBe('id')
  expect(next.columns).toEqual([
    ...before.columns.slice(0, 2),
    { ...before.columns[2], semanticType: 'Id' },
  ])
  expect(next.ingestion).toEqual(table.ingestion)
  expect(next.source).toEqual(before.source)
  expect(next.advanced).toEqual(table.advanced)
  expect(before.columns[2].semanticType).toBe('Categorical')
  expect(changedSpecFields(before, next)).toEqual(['columns'])
})
it('never coerces a physical type or primary key while applying an Id role', () => {
  expect(() => makeIdSpec(table, 'at')).toThrow('Int64 or Utf8')
  expect(() => makeIdSpec(table, 'missing')).toThrow('no longer present')
  const next = patchTableColumn(table, 0, 'name', 'renamed_id')
  expect(next.primaryKey).toBe('id')
  expect(next.ingestion).toEqual(table.ingestion)
  expect(tableDefinitionIssues(next).join()).toContain('Primary key')
})
it('ignores object ordering in semantic field diffs and preserves absent optional fields', () => {
  const before = {
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'source',
      },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'sales', table: 'orders' },
      },
    },
    columns: [{ name: 'id', semanticType: 'Id', physicalType: 'Int64', feature: false }],
    primaryKey: 'id',
    featureTimePolicy: 'Static',
  }
  const reordered = {
    featureTimePolicy: 'Static',
    primaryKey: 'id',
    columns: [{ feature: false, physicalType: 'Int64', semanticType: 'Id', name: 'id' }],
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'source',
      },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'sales', table: 'orders' },
      },
    },
  }
  expect(changedSpecFields(before, reordered)).toEqual([])
  expect(Object.keys(makeIdSpec(before, 'id')).sort()).toEqual(Object.keys(before).sort())
})
