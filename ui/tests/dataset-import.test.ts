import type { JsonObject } from '@bufbuild/protobuf'
import { expect, test } from 'vitest'
import {
  datasetDraft,
  inspectedColumns,
  importIssues,
  type DatasetImportSource,
} from '../src/dataset-import'
import { base64, jsonBytes } from '../src/connectors'

const encoded = (table?: string) => ({
  schemaVersion: 'v1',
  canonicalJson: base64(
    jsonBytes(
      table ? { kind: 'table', dataset: 'sales', table } : { kind: 'dataset', dataset: 'sales' },
    ),
  ),
})
const source: DatasetImportSource = {
  namespace: 'demo',
  datasetLabel: 'sales',
  sourceKind: 'bigquery-dataset',
  connection: {
    name: 'warehouse',
    uid: 'uid',
    type: { apiVersion: 'google.sources.prokrust.ai/v1beta1', kind: 'BigQueryConnection' },
  },
  parent: encoded(),
}
test('imports only eligible dataset members and starts without key or feature-time assumptions', () => {
  expect(datasetDraft({ selectable: false, selector: encoded('preview') }, source)).toBeUndefined()
  const row = datasetDraft({ selectable: true, selector: encoded('Order_Items') }, source)!
  expect(row.name).toBe('order-items')
  expect(row.spec).toEqual({
    source: {
      connectionRef: { ...source.connection.type, name: 'warehouse' },
      selector: {
        schemaVersion: 'v1',
        config: { kind: 'table', dataset: 'sales', table: 'Order_Items' },
      },
    },
    columns: [],
  })
  expect(importIssues(row, [row])).toEqual(
    expect.arrayContaining([
      expect.stringContaining('Primary key'),
      expect.stringContaining('feature-time policy'),
    ]),
  )
  expect(() =>
    datasetDraft(
      {
        selectable: true,
        selector: {
          schemaVersion: 'v1',
          canonicalJson: base64(jsonBytes({ kind: 'table', dataset: 'other', table: 'x' })),
        },
      },
      source,
    ),
  ).toThrow('outside')
})
test('maps lossless scalar and list types, leaving unsupported fields for explicit mapping', () => {
  const fields: JsonObject[] = [
    { name: 'id', type: { kind: 'TYPE_KIND_INT64' } },
    { name: 'when', type: { kind: 'TYPE_KIND_TIMESTAMP_MICROS_UTC' } },
    {
      name: 'tags',
      type: { kind: 'TYPE_KIND_LIST', listElement: { type: { kind: 'TYPE_KIND_UTF8' } } },
    },
    { name: 'date', type: { kind: 'TYPE_KIND_DATE32' } },
  ]
  const result = inspectedColumns({ schema: { fields } })
  expect(result.columns.map((c) => c.physicalType)).toEqual([
    'Int64',
    'TimestampNanosecondUtc',
    'ListUtf8',
    undefined,
  ])
  expect(result.columns.every((c) => c.semanticType === 'Ignored' && c.feature === false)).toBe(
    true,
  )
  expect(result.notices.join(' ')).toContain('TYPE_KIND_DATE32')
  const row = datasetDraft({ selectable: true, selector: encoded('orders') }, source)!
  row.spec.columns = result.columns
  const duplicate = { ...row, id: 'different', selected: true }
  expect(importIssues(row, [row, duplicate])).toEqual(
    expect.arrayContaining([
      expect.stringContaining('distinct names'),
      expect.stringContaining('physical type'),
    ]),
  )
})

test('generic imports distinguish selectors with the same display name across paths and schema versions', () => {
  const root: DatasetImportSource = {
    connection: {
      name: 'files',
      uid: 'files-uid',
      type: { apiVersion: 'aws.sources.prokrust.ai/v1beta1', kind: 'S3Connection' },
    },
    namespace: 'demo',
    datasetLabel: 'files',
  }
  const candidate = (path: string, version = 'v1') => ({
    displayName: 'customers',
    selectable: true,
    selector: {
      schemaVersion: version,
      canonicalJson: base64(jsonBytes({ kind: 'object', path })),
    },
  })
  const left = candidate('a/customers')
  const drafts = [left, candidate('b/customers'), candidate('a/customers', 'v2')].map((c) =>
    datasetDraft(c, root)!,
  )
  expect(new Set(drafts.map((d) => d.id)).size).toBe(3)
  expect(datasetDraft({ ...left, displayName: 'another label' }, root)?.id).toBe(drafts[0]!.id)
  expect(drafts.map((d) => d.name)).toEqual(['customers', 'customers', 'customers'])
  expect(datasetDraft({ ...left, selectable: false }, root)).toBeUndefined()
})
