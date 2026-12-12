import type { JsonObject } from '@bufbuild/protobuf'

function graphIdentifier(input: string, label: string) {
  const value = input.trim()
  if (!/^[a-z0-9_-]{1,63}$/.test(value))
    throw new Error(`${label} must use 1–63 lowercase letters, digits, underscores or hyphens.`)
  return value
}

export function anchorSource(form: {
  anchorMode: string
  step: string
  eventTable: string
  entityRelation: string
}): JsonObject {
  if (form.anchorMode === 'Event') {
    const table = graphIdentifier(form.eventTable, 'Event table')
    const entityRelation = graphIdentifier(form.entityRelation, 'Entity relation')
    if (entityRelation.endsWith('__reverse'))
      throw new Error('Choose a forward relation from the event table to the query entity.')
    return { event: { table, entityRelation } }
  }
  const step = form.step.trim()
  const match = /^(\d+)(m|h|d|mo)$/.exec(step)
  if (form.anchorMode !== 'Schedule' || !match || +match[1]! < 1 || +match[1]! > 4294967295)
    throw new Error('Use a positive anchor step in minutes, hours, days or months, such as 30d.')
  return { step }
}

function bound(n: number, label: string, minimum: number, maximum: number) {
  if (!Number.isInteger(n) || n < minimum || n > maximum)
    throw new Error(`${label} must be a whole number from ${minimum} to ${maximum}.`)
  return n
}

export function requestContext(input: {
  enabled: boolean
  tables: { alias: string; maxRows: number }[]
  maxBytes: number
  maxStalenessSeconds: number
  excludeContextCandidates: boolean
}): JsonObject {
  if (!input.enabled) return {}
  bound(input.tables.length, 'Number of context tables', 1, 16)
  const aliases = new Set<string>()
  const tables = input.tables.map((row) => {
    const alias = graphIdentifier(row.alias, 'Context table alias')
    if (aliases.has(alias)) throw new Error('List each context table only once.')
    aliases.add(alias)
    return { alias, maxRows: bound(row.maxRows, 'Maximum rows', 1, 1024) }
  })
  const maxBytes = bound(input.maxBytes, 'Maximum context bytes', 1, 1048576)
  const age = bound(input.maxStalenessSeconds, 'Maximum staleness', 0, 2592000)
  return {
    requestContext: {
      tables,
      maxBytes,
      ...(age ? { maxStalenessSeconds: age } : {}),
      ...(input.excludeContextCandidates ? { excludeContextCandidates: true } : {}),
    },
  }
}
