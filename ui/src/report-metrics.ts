import { object } from './resources'

export const metricColumns = [
  { key: 'mae', wire: 'mae', label: 'MAE', unit: '' },
  { key: 'mse', wire: 'mse', label: 'MSE', unit: '' },
  { key: 'microF1', wire: 'micro_f1', label: 'Micro-F1', unit: 'fraction' },
  { key: 'precisionAtK', wire: 'precision_at_k', label: 'Precision@K', unit: 'fraction' },
  { key: 'recallAtK', wire: 'recall_at_k', label: 'Recall@K', unit: 'fraction' },
  { key: 'averagePrecisionAtK', wire: 'map_at_k', label: 'MAP@K', unit: 'fraction' },
  { key: 'ndcgAtK', wire: 'ndcg_at_k', label: 'NDCG@K', unit: 'fraction' },
]

export function rankingPopulation(taskMetrics: unknown, expectedK?: string) {
  const { rankingDiagnostics, ndcgAtK } = object(taskMetrics)
  const { k, rows, nonemptyRows } = object(rankingDiagnostics)
  if (
    typeof k !== 'number' ||
    !Number.isSafeInteger(k) ||
    k <= 0 ||
    (expectedK !== undefined && String(k) !== expectedK) ||
    typeof rows !== 'number' ||
    !Number.isSafeInteger(rows) ||
    rows <= 0 ||
    typeof nonemptyRows !== 'number' ||
    !Number.isSafeInteger(nonemptyRows) ||
    nonemptyRows < 0 ||
    nonemptyRows > rows
  )
    return undefined
  const overall = typeof ndcgAtK === 'number' && ndcgAtK >= 0 && ndcgAtK <= 1 ? ndcgAtK : undefined
  // Rows without future labels contribute zero to the full ranking mean.
  // The split's example count can describe a different sampled population.
  const adjusted =
    overall !== undefined && nonemptyRows > 0 ? (overall * rows) / nonemptyRows : undefined
  const nonempty = adjusted !== undefined && adjusted <= 1 ? adjusted : undefined
  const temporal = temporalRanking(object(rankingDiagnostics).temporal, overall)
  return { k, rows, nonemptyRows, rate: nonemptyRows / rows, overall, nonempty, temporal }
}

function validCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function counts(raw: unknown) {
  const { relevant, recommended, hits } = object(raw)
  if (
    !validCount(relevant) ||
    !validCount(recommended) ||
    !validCount(hits) ||
    hits > Math.min(relevant, recommended)
  )
    return
  return { relevant, recommended, hits }
}

// Sum counts across rows before dividing. A zero numerator is a real score
// only if the metric's denominator was observed.
function rankingGroups(raw: unknown) {
  const repeat = counts(object(raw).repeat)
  const discovery = counts(object(raw).discovery)
  if (!repeat || !discovery) return
  const total = repeat.recommended + discovery.recommended
  function rates(group: NonNullable<ReturnType<typeof counts>>) {
    const { recommended, relevant, hits } = group
    return {
      ...group,
      precision: recommended ? hits / recommended : undefined,
      recall: relevant ? hits / relevant : undefined,
      share: total ? recommended / total : undefined,
    }
  }
  return { repeat: rates(repeat), discovery: rates(discovery) }
}

function temporalRanking(raw: unknown, overall?: number) {
  const reference = object(object(raw).personalFrequency)
  const { version, ndcgAtK } = reference
  if (version !== 1 || typeof ndcgAtK !== 'number' || !(ndcgAtK >= 0 && ndcgAtK <= 1)) return
  const model = rankingGroups(raw)
  const baseline = rankingGroups(reference)
  if (
    !model ||
    !baseline ||
    model.repeat.relevant !== baseline.repeat.relevant ||
    model.discovery.relevant !== baseline.discovery.relevant
  )
    return
  const lift = ndcgAtK > 0 && overall !== undefined ? overall / ndcgAtK - 1 : undefined
  const difference = overall === undefined ? undefined : overall - ndcgAtK
  return { model, baseline, ndcgAtK, difference, lift: Number.isFinite(lift) ? lift : undefined }
}
export type TemporalRanking = NonNullable<ReturnType<typeof temporalRanking>>
