import { sourceTableName } from './table-definition'
import type { ElkNode } from 'elkjs/lib/elk-api'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { ColumnInfo, Endpoint, GraphDraft } from './relationships'
export type Point = { x: number; y: number }
export type CanvasTable = {
  alias: string
  title: string
  resourceName: string
  columns: ColumnInfo[]
  columnCount: number
  previewOnlyColumns: string[]
  primaryKey?: string
  selectedSource?: string
  selectedTarget?: string
  expanded: boolean
  disabled: boolean
  link: (column: string) => void
  repair: (column: string) => void
  expand: () => void
}
export function tableTitle(table?: Resource) {
  return sourceTableName(table) || table?.name || ''
}

export function handleId(side: 'source' | 'target', column: string) {
  return side + ':' + encodeURIComponent(column)
}
export function endpointFromHandle(
  table: string,
  handle: string | null | undefined,
  side: 'source' | 'target',
): Endpoint | undefined {
  if (!handle?.startsWith(side + ':')) return
  try {
    return { table, column: decodeURIComponent(handle.slice(side.length + 1)) }
  } catch {
    return
  }
}
// Every edge and in-progress connection uses this function from current handle coordinates.
// ELK bends/sections are deliberately never retained or rendered.
export function liveCurve(source: Point, target: Point, self = false) {
  const bend = Math.max(50, Math.min(160, Math.abs(target.x - source.x) * 0.5))
  if (self) {
    const top = Math.min(source.y, target.y) - 72
    return `M ${source.x} ${source.y} C ${source.x + bend} ${source.y}, ${source.x + bend} ${top}, ${(source.x + target.x) / 2} ${top} S ${target.x - bend} ${target.y}, ${target.x} ${target.y}`
  }
  return `M ${source.x} ${source.y} C ${source.x + bend} ${source.y}, ${target.x - bend} ${target.y}, ${target.x} ${target.y}`
}
export function initialPosition(index: number): Point {
  return { x: 40 + (index % 3) * 320, y: 40 + Math.floor(index / 3) * 330 }
}
export function stablePositions(ids: string[], previous: Map<string, Point>): Map<string, Point> {
  const result = new Map<string, Point>()
  const right = previous.size ? Math.max(...[...previous.values()].map((p) => p.x)) + 320 : 0
  let added = 0
  for (const [index, id] of ids.entries()) {
    const existing = previous.get(id)
    result.set(
      id,
      existing
        ? { ...existing }
        : previous.size
          ? { x: right, y: added++ * 300 }
          : initialPosition(index),
    )
  }
  return result
}
async function elkLayout(graph: ElkNode): Promise<ElkNode> {
  const { default: ELK } = await import('elkjs/lib/elk.bundled.js')
  return new ELK().layout(graph)
}
export async function arrangeNodes(
  nodes: { id: string; width: number; height: number }[],
  draft: GraphDraft,
  layout: (graph: ElkNode) => Promise<ElkNode> = elkLayout,
): Promise<Record<string, Point>> {
  const ids = new Set(nodes.map((n) => n.id))
  const result = await layout({
    id: 'graph',
    layoutOptions: {
      'elk.algorithm': 'layered',
      'elk.direction': 'RIGHT',
      'elk.spacing.nodeNode': '50',
      'elk.layered.spacing.nodeNodeBetweenLayers': '120',
      'elk.padding': '[top=40,left=40,bottom=40,right=40]',
    },
    children: nodes.map((n) => ({ ...n })),
    edges: draft.relations
      .filter((r) => ids.has(r.source.table) && ids.has(r.destination.table))
      .map((r, i) => ({
        id: String(i),
        sources: [r.source.table],
        targets: [r.destination.table],
      })),
  })
  const positions: Record<string, Point> = Object.create(null)
  for (const child of result.children || []) {
    if (!ids.has(child.id) || !Number.isFinite(child.x) || !Number.isFinite(child.y))
      throw new Error('Automatic layout returned invalid node positions.')
    positions[child.id] = { x: child.x!, y: child.y! }
  }
  if (Object.keys(positions).length !== ids.size)
    throw new Error('Automatic layout omitted a table.')
  return positions
}
