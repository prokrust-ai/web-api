import type { JsonObject } from '@bufbuild/protobuf'

export const temporalObjectives = [
  { key: 'ValidationRepeatRecallAtK', label: 'Repeat recall@K', group: 'repeat', rate: 'recall' },
  {
    key: 'ValidationDiscoveryRecallAtK',
    label: 'Discovery recall@K',
    group: 'discovery',
    rate: 'recall',
  },
  {
    key: 'ValidationRepeatPrecisionAtK',
    label: 'Repeat precision@K',
    group: 'repeat',
    rate: 'precision',
  },
  {
    key: 'ValidationDiscoveryPrecisionAtK',
    label: 'Discovery precision@K',
    group: 'discovery',
    rate: 'precision',
  },
  { key: 'ValidationRepeatShareAtK', label: 'Repeat share@K', group: 'repeat', rate: 'share' },
  {
    key: 'ValidationDiscoveryShareAtK',
    label: 'Discovery share@K',
    group: 'discovery',
    rate: 'share',
  },
] as const

export const constraintMetrics = [
  { key: 'ValidationNdcgAtK', label: 'NDCG@K' },
  ...temporalObjectives,
]
export const maxConstraints = 8

export function newConstraint() {
  return { metric: 'ValidationNdcgAtK', relative: false, min: '', max: '', minRatio: '' }
}
export type ConstraintInput = ReturnType<typeof newConstraint>

export function constraintSettings(rows: ConstraintInput[]): JsonObject {
  if (!rows.length) return {}
  if (rows.length > maxConstraints) throw new Error('A study supports up to eight constraints.')
  const constraints = rows.map(({ metric, relative, min, max, minRatio }, index): JsonObject => {
    const name = 'Constraint ' + (index + 1)
    if (!constraintMetrics.some((m) => m.key === metric))
      throw new Error(name + ' requires a validation metric.')
    function bound(raw: string) {
      const value = Number(raw)
      if (
        !/^(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(raw.trim()) ||
        !Number.isFinite(value) ||
        (!relative && value > 1)
      )
        throw new Error(
          name +
            (relative
              ? ' requires a finite, nonnegative ratio.'
              : ' requires bounds between 0 and 1.'),
        )
      return value
    }
    if (relative) return { metric, baseline: 'PersonalFrequency', minRatio: bound(minRatio) }
    const result: JsonObject = { metric }
    if (min.trim()) result.min = bound(min)
    if (max.trim()) result.max = bound(max)
    if (result.min === undefined && result.max === undefined)
      throw new Error(name + ' requires a minimum, a maximum, or both.')
    if (typeof result.min === 'number' && typeof result.max === 'number' && result.min > result.max)
      throw new Error(name + ' requires a minimum no greater than the maximum.')
    return result
  })
  return { constraints }
}
