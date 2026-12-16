import { expect, test } from 'vitest'
import { rankingPopulation } from '../src/report-metrics'

const counts = { k: 5, rows: 100, nonemptyRows: 20 }

test('ranking population uses the entity and cutoff counts from the same task metrics', () => {
  expect(rankingPopulation({ rankingDiagnostics: counts, ndcgAtK: 0.1 }, '5')).toEqual({
    ...counts,
    rate: 0.2,
    overall: 0.1,
    nonempty: 0.5,
  })
  expect(rankingPopulation({ rankingDiagnostics: counts, ndcgAtK: 0 })?.nonempty).toBe(0)
})

test('missing, incompatible and invalid populations have no derived rates', () => {
  expect(rankingPopulation({ count: 100, ndcgAtK: 0.1 })).toBeUndefined()
  expect(rankingPopulation({ rankingDiagnostics: counts }, '10')).toBeUndefined()
  for (const mismatch of [
    { k: 0 },
    { rows: 0 },
    { rows: Number.MAX_SAFE_INTEGER + 1 },
    { nonemptyRows: -1 },
    { nonemptyRows: 101 },
    { nonemptyRows: 3.5 },
    { nonemptyRows: null },
  ])
    expect(rankingPopulation({ rankingDiagnostics: { ...counts, ...mismatch } })).toBeUndefined()
})

test('empty populations and out-of-range NDCG never create a conditional score', () => {
  const empty = rankingPopulation({
    rankingDiagnostics: { ...counts, nonemptyRows: 0 },
    ndcgAtK: 0,
  })
  expect(empty?.rate).toBe(0)
  expect(empty?.nonempty).toBeUndefined()
  for (const ndcgAtK of [undefined, -1, 0.4, 2, NaN, Infinity])
    expect(rankingPopulation({ rankingDiagnostics: counts, ndcgAtK })?.nonempty).toBeUndefined()
})

test('temporal ranking keeps zero scores, missing rates and baseline lift distinct', () => {
  const temporal = {
    repeat: { relevant: 20, recommended: 30, hits: 5 },
    discovery: { relevant: 0, recommended: 10, hits: 0 },
    personalFrequency: {
      version: 1,
      ndcgAtK: 0.05,
      repeat: { relevant: 20, recommended: 30, hits: 6 },
      discovery: { relevant: 0, recommended: 0, hits: 0 },
    },
  }
  const read = () =>
    rankingPopulation({ rankingDiagnostics: { ...counts, temporal }, ndcgAtK: 0.1 })?.temporal
  expect(read()?.lift).toBe(1)
  expect(read()?.model.repeat.recall).toBe(0.25)
  expect(read()?.model.discovery).toMatchObject({ recall: undefined, precision: 0, share: 0.25 })
  expect(read()?.baseline.discovery).toMatchObject({
    recall: undefined,
    precision: undefined,
    share: 0,
  })
  temporal.personalFrequency.ndcgAtK = 0
  expect(read()?.lift).toBeUndefined()
  expect(read()?.difference).toBe(0.1)
  temporal.personalFrequency.version = 2
  expect(read()).toBeUndefined()
  temporal.personalFrequency.version = 1
  temporal.repeat.hits = 21
  expect(read()).toBeUndefined()
})
