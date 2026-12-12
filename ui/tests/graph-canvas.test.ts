import { describe, expect, it } from 'vitest'
import {
  arrangeNodes,
  endpointFromHandle,
  handleId,
  liveCurve,
  tableTitle,
  stablePositions,
} from '../src/graph-canvas'
import { resource } from './mock-api'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const graph = {
  tables: { a: { tableRef: { name: 'orders' } }, b: { tableRef: { name: 'products' } } },
  relations: [
    {
      name: 'product',
      source: { table: 'a', column: 'product_id' },
      destination: { table: 'b', column: 'id' },
      missingDestination: 'Error' as const,
    },
  ],
}
describe('Graph canvas contract', () => {
  it('preserves moved positions and places added Tables beyond them without automatic rearrangement', () => {
    const previous = new Map([
      ['stored_alias', { x: 1400, y: 93 }],
      ['other', { x: 120, y: 10 }],
    ])
    const next = stablePositions(['stored_alias', 'other', 'added'], previous)
    expect(next.get('stored_alias')).toEqual({ x: 1400, y: 93 })
    expect(next.get('other')).toEqual({ x: 120, y: 10 })
    expect(next.get('added')!.x).toBeGreaterThan(1400)
  })
  it('uses real ELK for finite node positions without exposing edge routes', async () => {
    const result = await arrangeNodes(
      [
        { id: 'a', width: 240, height: 180 },
        { id: 'b', width: 240, height: 120 },
      ],
      graph,
    )
    expect(Object.keys(result).sort()).toEqual(['a', 'b'])
    expect(result.b!.x).toBeGreaterThan(result.a!.x)
    expect(Object.values(result).every((p) => Number.isFinite(p.x) && Number.isFinite(p.y))).toBe(
      true,
    )
    expect(Object.keys(result.a!).sort()).toEqual(['x', 'y'])
  })
  it('discards ELK bend sections; live drag coordinates always determine the curve', async () => {
    const result = await arrangeNodes(
      [
        { id: 'a', width: 240, height: 100 },
        { id: 'b', width: 240, height: 100 },
      ],
      graph,
      async () => ({
        id: 'graph',
        children: [
          { id: 'a', x: 10, y: 20 },
          { id: 'b', x: 500, y: 40 },
        ],
        edges: [
          {
            id: '0',
            sources: ['a'],
            targets: ['b'],
            sections: [
              {
                id: 'ignored',
                startPoint: { x: 999, y: 999 },
                endPoint: { x: 888, y: 888 },
                bendPoints: [{ x: 777, y: 777 }],
              },
            ],
          },
        ],
      }),
    )
    expect(result).toEqual({ a: { x: 10, y: 20 }, b: { x: 500, y: 40 } })
    const initial = liveCurve({ x: 250, y: 80 }, { x: 500, y: 100 }),
      dragged = liveCurve({ x: 270, y: 95 }, { x: 500, y: 100 })
    expect(initial).toContain(' C ')
    expect(dragged).not.toBe(initial)
    expect(dragged).not.toContain('999')
    expect(dragged).not.toContain(' L ')
  })
  it('rejects incomplete/invalid layout results instead of dropping or moving valid nodes', async () => {
    await expect(
      arrangeNodes([{ id: 'a', width: 1, height: 1 }], graph, async () => ({
        id: 'graph',
        children: [],
      })),
    ).rejects.toThrow('omitted')
    await expect(
      arrangeNodes([{ id: 'a', width: 1, height: 1 }], graph, async () => ({
        id: 'graph',
        children: [{ id: 'a', x: NaN, y: 0 }],
      })),
    ).rejects.toThrow('invalid')
  })
  it('keeps endpoint identity exact for punctuation and distinguishes source from PK targets', () => {
    const column = 'customer.code / Id'
    expect(endpointFromHandle('stored_alias', handleId('source', column), 'source')).toEqual({
      table: 'stored_alias',
      column,
    })
    expect(endpointFromHandle('stored_alias', handleId('target', column), 'source')).toBeUndefined()
    expect(endpointFromHandle('a', 'source:%ZZ', 'source')).toBeUndefined()
  })
  it('uses the registered provider selector table without rewriting aliases', () => {
    const table = resource('long-generated-products-123', {
      source: {
        connectionRef: {
          apiVersion: 'google.sources.prokrust.ai/v1beta1',
          kind: 'BigQueryConnection',
          name: 'warehouse',
        },
        selector: {
          schemaVersion: 'v1',
          config: { kind: 'table', dataset: 'public', table: 'products' },
        },
      },
    }) as unknown as Resource
    expect(tableTitle(table)).toBe('products')
    ;(table.spec!.source as any).selector.config.kind = 'dataset'
    expect(tableTitle(table)).toBe('long-generated-products-123')
    ;(table.spec!.source as any).selector.config.kind = 'table'
    ;(table.spec!.source as any).connectionRef.apiVersion = 'ml.prokrust.ai/v1alpha1'
    expect(tableTitle(table)).toBe('long-generated-products-123')
    delete table.spec!.source
    table.spec!.connectionRef = { kind: 'BigQueryConnection' }
    table.spec!.bigQuery = { table: 'retired' }
    expect(tableTitle(table)).toBe('long-generated-products-123')
  })
})
