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
  return { k, rows, nonemptyRows, rate: nonemptyRows / rows, overall, nonempty }
}
