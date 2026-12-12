import { describe, expect, it } from 'vitest'
import {
  catalogSpec,
  lakehouseSource,
  namespaceParts,
  catalogNamespaceEntries,
} from '../src/lakehouse'

describe('native table selection', () => {
  it('keeps large snapshot IDs exact and reuses storage connectors', () => {
    const source = lakehouseSource(
      'Iceberg',
      'MetadataFile',
      's3://data/tenant/v1.json',
      '',
      '',
      '',
      'SnapshotId',
      '9223372036854775807',
    )
    expect(source).toEqual({
      format: 'Iceberg',
      source: { type: 'MetadataFile', metadataLocation: 's3://data/tenant/v1.json' },
      selector: { type: 'SnapshotId', id: '9223372036854775807' },
    })
  })
  it('supports native Paimon warehouses and both REST catalog formats', () => {
    expect(
      lakehouseSource(
        'Paimon',
        'Warehouse',
        'gs://data/warehouse/',
        'sales',
        'orders',
        '',
        'Current',
        '',
      ).source,
    ).toEqual({
      type: 'Warehouse',
      warehouse: 'gs://data/warehouse/',
      namespace: ['sales'],
      table: 'orders',
    })
    for (const format of ['Iceberg', 'Paimon'])
      expect(
        lakehouseSource(format, 'RestCatalog', '', 'sales/eu', 'orders', 'lake', 'Tag', 'release')
          .source,
      ).toEqual({
        type: 'RestCatalog',
        catalogRef: { name: 'lake' },
        namespace: ['sales', 'eu'],
        table: 'orders',
      })
  })
  it('rejects incompatible modes, unsafe locations and lossy IDs', () => {
    for (const uri of ['https://data/table', 's3://data/a/../v1', 's3://data/a?token=x'])
      expect(() =>
        lakehouseSource('Iceberg', 'MetadataFile', uri, '', '', '', 'Current', ''),
      ).toThrow()
    for (const id of ['01', '-1', '1e3', '18446744073709551616'])
      expect(() =>
        lakehouseSource('Iceberg', 'MetadataFile', 's3://data/table', '', '', '', 'SnapshotId', id),
      ).toThrow()
    expect(() =>
      lakehouseSource('Paimon', 'MetadataFile', 's3://data/table', '', '', '', 'Current', ''),
    ).toThrow()
    expect(() => namespaceParts('sales//eu')).toThrow()
  })
  it('references an existing token Secret without inline credentials', () => {
    expect(
      catalogSpec(
        'https://catalog.example/api',
        'sales/eu\nfinance',
        'catalog-token',
        'token',
        'reader',
      ),
    ).toEqual({
      endpoint: 'https://catalog.example/api',
      allowedNamespaces: [['sales', 'eu'], ['finance']],
      auth: { type: 'BearerSecret', secretRef: { name: 'catalog-token', key: 'token' } },
      serviceAccountName: 'reader',
    })
    for (const uri of [
      'http://catalog.example',
      'https://user:pass@catalog.example',
      'https://catalog.example?token=x',
    ])
      expect(() => catalogSpec(uri, 'sales', '', '', '')).toThrow()
  })
})

describe('catalog browsing', () => {
  it('preserves exact namespace boundaries and denies out-of-scope entries', () => {
    expect(catalogNamespaceEntries(['["sales","eu"]'], [['sales', 'eu']])).toEqual([
      { label: 'sales/eu', value: '["sales","eu"]' },
    ])
    expect(namespaceParts(['sales/eu'])).toEqual(['sales/eu'])
    for (const entry of ['["private"]', '["sales",7]', '"sales"'])
      expect(() => catalogNamespaceEntries([entry], [['sales', 'eu']])).toThrow()
  })
})
