import { describe, expect, it } from 'vitest'
import { resource } from './mock-api'
import {
  applyRelationship,
  displayedColumns,
  endpointIssue,
  suggestions,
  type GraphDraft,
} from '../src/relationships'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
function table(
  name: string,
  names: string[],
  physicalType = 'Int64',
  numerical: string[] = [],
  path?: string,
) {
  return resource(name, {
    primaryKey: 'id',
    source: {
      connectionRef: {
        apiVersion: 'google.sources.prokrust.ai/v1beta1',
        kind: 'BigQueryConnection',
        name: 'public-data',
      },
      selector: {
        schemaVersion: 'v1',
        config: {
          kind: 'table',
          dataset: 'thelook_ecommerce',
          table: (path || name).split('.').at(-1),
        },
      },
    },
    columns: names.map((name) => ({
      name,
      physicalType,
      semanticType: numerical.includes(name) ? 'Numerical' : 'Id',
    })),
  }) as unknown as Resource
}
function draft(tables: Resource[]): GraphDraft {
  return {
    tables: Object.fromEntries(tables.map((t) => [t.name, { tableRef: { name: t.name } }])),
    relations: [],
  }
}
describe('Graph key visibility and explicit repair', () => {
  it('always shows PK/Id; shows typed likely keys, with compatible non-id escape hatch', () => {
    const a = table(
        'orders',
        ['id', 'customer_id', 'billingId', 'sku', 'quantity', 'grid'],
        'Int64',
        ['customer_id', 'billingId', 'sku', 'quantity', 'grid'],
      ),
      b = table('customers', ['id']),
      text = table('strings', ['id'], 'Utf8')
    ;(a.spec!.columns as any[]).push(
      { name: 'email', physicalType: 'Utf8', semanticType: 'Categorical' },
      { name: 'opaque', physicalType: 'Float64', semanticType: 'Id' },
      { name: 'bad_id', physicalType: 'Float64', semanticType: 'Numerical' },
    )
    const tables = [a, b, text],
      d = draft(tables)
    expect(displayedColumns(d, tables, 'orders').map((c) => c.name)).toEqual([
      'id',
      'customer_id',
      'billingId',
      'opaque',
    ])
    expect(displayedColumns(d, tables, 'orders', true).map((c) => c.name)).toContain('email')
    expect(displayedColumns(d, tables, 'orders', true).map((c) => c.name)).toContain('sku')
    expect(displayedColumns(d, tables, 'orders', true).map((c) => c.name)).not.toContain('bad_id')
    expect(endpointIssue(d, tables, { table: 'orders', column: 'customer_id' })).toContain(
      'Requires Id role',
    )
    expect((a.spec!.columns as any[])[1].semanticType).toBe('Numerical')
  })
  it('keeps a declared PK visible even when malformed, never infers its Id role', () => {
    const a = table('orders', ['id'], 'Int64', ['id']),
      d = draft([a])
    expect(displayedColumns(d, [a], 'orders').map((c) => c.name)).toEqual(['id'])
    expect(endpointIssue(d, [a], { table: 'orders', column: 'id' })).toContain('Requires Id role')
  })
})
describe('conservative concrete entity suggestions', () => {
  it('does not form generic primary id meshes', () => {
    const ts = ['orders', 'customers', 'products', 'inventory_items'].map((n) => table(n, ['id']))
    expect(suggestions(draft(ts), ts)).toEqual([])
  })
  it('uses actual BQ dataset.table identity across generated screenshot-style names', () => {
    const ts = [
      'orders',
      'order_items',
      'products',
      'inventory_items',
      'users',
      'distribution_centers',
      'events',
    ].map((n, i) =>
      table(
        `thelook-ecommerce-${n.replaceAll('_', '-')}-${i + 1}`,
        n === 'order_items' ? ['id', 'product_id', 'user_id', 'inventory_item_id'] : ['id'],
        'Int64',
        n === 'order_items' ? ['inventory_item_id'] : [],
        `thelook_ecommerce.${n}`,
      ),
    )
    const d = draft(ts),
      hints = suggestions(d, ts)
    expect(hints).toHaveLength(3)
    expect(hints.find((h) => h.source.column === 'product_id')?.destination.table).toBe(ts[2]!.name)
    expect(hints.find((h) => h.source.column === 'inventory_item_id')?.requiresIdRole).toBe(true)
    expect(d.relations).toEqual([])
  })
  it('does not infer entities from arbitrary generated-name suffixes or untrusted path shape', () => {
    const a = table('lines', ['id', 'product_id']),
      b = table('a-long-generated-prefix-products-6', ['id'])
    b.spec!.path = 'arbitrary/path/products'
    expect(suggestions(draft([a, b]), [a, b])).toEqual([])
    b.spec!.path = 'dataset.products'
    b.spec!.connectionRef = { kind: 'S3Connection', name: 'source' }
    expect(suggestions(draft([a, b]), [a, b])).toEqual([])
  })
  it('ranks exact entities before role-qualified matches, preserves distinct FK roles', () => {
    const a = table('orders', ['id', 'customer_id', 'billing_customer_id', 'shipping_customer_id']),
      b = table('customers', ['id']),
      ts = [a, b]
    const hints = suggestions(draft(ts), ts)
    expect(hints.map((h) => h.source.column)).toEqual([
      'customer_id',
      'billing_customer_id',
      'shipping_customer_id',
    ])
  })
  it('returns no ambiguous match and respects physical types', () => {
    const ts = [
      table('orders', ['id', 'customer_id']),
      table('customers', ['id']),
      table('copy-customers', ['id'], 'Int64', [], 'other.customers'),
    ]
    expect(suggestions(draft(ts), ts)).toEqual([])
    ts[2]!.spec!.columns = [{ name: 'id', semanticType: 'Id', physicalType: 'Utf8' }]
    expect(suggestions(draft(ts), ts)).toHaveLength(1)
  })
  it('uses actual named primary keys and never proposes reciprocal PK links', () => {
    const a = table('items', ['id', 'order_id']),
      b = table('orders', ['order_id'])
    b.spec!.primaryKey = 'order_id'
    const ts = [a, b]
    expect(suggestions(draft(ts), ts).map((h) => h.destination)).toEqual([
      { table: 'orders', column: 'order_id' },
    ])
  })
})
describe('one Graph mutation contract', () => {
  it('allows legitimate manual Id PK joins while rejecting duplicate sources without mutation', () => {
    const ts = [table('a', ['id']), table('b', ['id'])],
      d = draft(ts)
    expect(
      applyRelationship(d, ts, { table: 'a', column: 'id' }, { table: 'b', column: 'id' }),
    ).toEqual([])
    const old = JSON.stringify(d)
    expect(
      applyRelationship(d, ts, { table: 'a', column: 'id' }, { table: 'a', column: 'id' }).join(),
    ).toContain('already has a link')
    expect(JSON.stringify(d)).toBe(old)
  })
  it('rejects non-Id/incompatible links and preserves advanced relation fields when editing', () => {
    const ts = [table('a', ['id', 'fk'], 'Int64', ['fk']), table('b', ['id'])],
      d = draft(ts)
    expect(
      applyRelationship(d, ts, { table: 'a', column: 'fk' }, { table: 'b', column: 'id' }).join(),
    ).toContain('Incompatible')
    expect(d.relations).toEqual([])
    applyRelationship(d, ts, { table: 'a', column: 'id' }, { table: 'b', column: 'id' })
    Object.assign(d.relations[0]!, { custom: { retained: true }, missingDestination: 'Warning' })
    const name = d.relations[0]!.name
    expect(
      applyRelationship(d, ts, { table: 'a', column: 'id' }, { table: 'a', column: 'id' }, 0),
    ).toEqual([])
    expect(d.relations[0]).toMatchObject({
      name,
      missingDestination: 'Warning',
      custom: { retained: true },
    })
  })
})
