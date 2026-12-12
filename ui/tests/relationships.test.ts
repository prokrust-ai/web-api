import { describe, it, expect } from 'vitest'
import { resource } from './mock-api'
import {
  draft,
  eligible,
  suggestions,
  relation,
  uniqueName,
  validate,
  type GraphDraft,
} from '../src/relationships'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const tables = [
  resource('orders', {
    primaryKey: 'order_id',
    columns: [
      { name: 'order_id', semanticType: 'Id', physicalType: 'Int64' },
      { name: 'customer_id', semanticType: 'Id', physicalType: 'Int64' },
      { name: 'billing_id', semanticType: 'Id', physicalType: 'Int64' },
    ],
  }),
  resource('customers', {
    primaryKey: 'customer_id',
    columns: [{ name: 'customer_id', semanticType: 'Id', physicalType: 'Int64' }],
  }),
  resource('text-keys', {
    primaryKey: 'customer_id',
    columns: [{ name: 'customer_id', semanticType: 'Id', physicalType: 'Utf8' }],
  }),
] as unknown as Resource[]
const empty = (): GraphDraft => ({
  tables: {
    orders: { tableRef: { name: 'orders' } },
    customers: { tableRef: { name: 'customers' } },
    text: { tableRef: { name: 'text-keys' } },
  },
  relations: [],
})
describe('graph draft contracts', () => {
  it('suggests matching Id names and physical destination PKs, requiring acceptance', () => {
    const d = empty()
    const hints = suggestions(d, tables)
    expect(hints).toHaveLength(1)
    expect(hints[0]!.destination).toEqual({ table: 'customers', column: 'customer_id' })
    expect(d.relations).toEqual([])
    d.relations.push(relation(d, hints[0]!.source, hints[0]!.destination))
    expect(suggestions(d, tables)).toHaveLength(0)
    expect(validate(d, tables)).toEqual([])
  })
  it('permits multiple source columns targeting one key, rejects ambiguous sources and reverse collisions', () => {
    const d = empty()
    const destination = { table: 'customers', column: 'customer_id' }
    d.relations.push(relation(d, { table: 'orders', column: 'customer_id' }, destination))
    d.relations.push(relation(d, { table: 'orders', column: 'billing_id' }, destination))
    expect(validate(d, tables)).toEqual([])
    d.relations[1]!.source = { column: 'customer_id', table: 'orders' }
    expect(validate(d, tables).join()).toContain('already has a link')
    d.relations[1]!.name = d.relations[0]!.name + '-reverse'
    expect(validate(d, tables).join()).toContain('reverse name')
  })
  it('restricts destinations to compatible Id primary keys and generates valid unique names', () => {
    expect(eligible(empty(), tables, { table: 'orders', column: 'billing_id' })).toEqual([
      { table: 'orders', column: 'order_id' },
      { table: 'customers', column: 'customer_id' },
    ])
    expect(uniqueName('Orders / CUSTOMER', ['orders-customer'])).toBe('orders-customer-2')
    expect(uniqueName('x'.repeat(100), [])).toHaveLength(55)
    expect(
      relation(
        empty(),
        { table: 'orders', column: 'billing_id' },
        { table: 'customers', column: 'customer_id' },
      ).missingDestination,
    ).toBe('Error')
  })
})

it('preserves unknown and advanced Graph fields when starting an edit draft', () => {
  const graph = resource('graph', {
    tables: { a: { tableRef: { name: 'orders' }, advanced: { keep: true } } },
    relations: [],
    advanced: { untouched: [1, 'x'] },
  })
  expect(draft(graph as unknown as Resource)).toEqual(graph.spec)
})
