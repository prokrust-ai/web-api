import { temporalObjectives } from './study-constraints'
import type { JsonObject } from '@bufbuild/protobuf'

export function supportsRanking(task: string) {
  return ['CategoryRanking', 'StaticLinkPrediction', 'TemporalLinkPrediction'].includes(task)
}

const rankingObjectives = ['ValidationNdcgAtK', 'ValidationRecallAtK']

export function objectiveLabel(value: string) {
  if (value === 'ValidationNdcgAtK') return 'NDCG@K'
  if (value === 'ValidationRecallAtK') return 'Recall@K'
  return temporalObjectives.find((m) => m.key === value)?.label ?? value
}

/** Study objectives accepted by the operator for each resolved prediction task. */
export function objectivesForTask(task: string, historicalLinks = false): string[] {
  if (task === 'TemporalLinkPrediction' && historicalLinks)
    return ['ValidationLoss', ...rankingObjectives, ...temporalObjectives.map((m) => m.key)]
  if (task === 'Regression' || task === 'Forecast')
    return ['ValidationLoss', 'ValidationMae', 'ValidationMse']
  if (task === 'BinaryClassification' || task === 'MulticlassClassification')
    return ['ValidationLoss', 'ValidationAccuracy']
  return supportsRanking(task) ? ['ValidationLoss', ...rankingObjectives] : ['ValidationLoss']
}

export function objectivesForRun(task: string): string[] {
  if (supportsRanking(task)) return ['ValidationLoss', ...rankingObjectives]
  return task === 'Regression' ? ['ValidationLoss', 'ValidationMae'] : ['ValidationLoss']
}

/** Model MAE remains regression-only even when a forecast Study selects MAE. */
export function modelValidationMetric(task: string, objective: string): string {
  if (supportsRanking(task) && rankingObjectives.includes(objective))
    return objective.slice('Validation'.length)
  return task === 'Regression' && objective === 'ValidationMae' ? 'Mae' : 'TaskLoss'
}

function optionalCount(raw: string, label: string, maximum: number): number | undefined {
  const input = raw.trim()
  if (!input) return undefined
  if (!/^\d+$/.test(input)) throw new Error(`${label} must be a whole number.`)
  const value = Number(input)
  if (!Number.isSafeInteger(value) || value < 1 || value > maximum)
    throw new Error(`${label} must be between 1 and ${maximum}.`)
  return value
}

export type NegativeSampling = 'Uniform' | 'MixedHard' | 'UniformEligible' | 'Stratified'
export function samplesPriorLinks(sampling: NegativeSampling) {
  return sampling === 'UniformEligible' || sampling === 'Stratified'
}

export const expertScales = {
  repeatWeight: 'Repeat weight',
  discoveryWeight: 'Discovery weight',
  contextWeight: 'Context weight',
  peerWeight: 'Peer weight',
  recencyScale: 'Recency scale',
} as const
export const expertSignals = {
  repeat: 'Repeat',
  discovery: 'Discovery',
  seasonality: 'Seasonality',
} as const
export type Signal = keyof typeof expertSignals
export type Strengths = Partial<Record<Signal, number>>
export type ExpertProfile = Record<keyof typeof expertScales, number> & Strengths
export const signalKeys = Object.keys(expertSignals) as Signal[]
export function hasStrengths(profile: Strengths) {
  return signalKeys.some((k) => profile[k] !== undefined)
}
export function restrictedPopulation(profile: Strengths) {
  return profile.repeat === 0 || profile.discovery === 0
}
export function validateStrengths(profile: Strengths) {
  for (const k of signalKeys) {
    const strength = profile[k]
    if (
      strength !== undefined &&
      (!Number.isFinite(strength) ||
        strength < 0 ||
        strength > 1 ||
        (strength > 0 && Math.fround(strength) === 0))
    )
      throw new Error(`${expertSignals[k]} must be a number from zero to one.`)
  }
  if (profile.repeat === 0 && profile.discovery === 0)
    throw new Error('Keep either Repeat or Discovery above zero.')
}
export function mixtureProfile(): ExpertProfile {
  return { ...neutralExpertProfile(), repeat: 1, discovery: 1, seasonality: 1 }
}
export function neutralExpertProfile(): ExpertProfile {
  return {
    repeatWeight: 1000,
    discoveryWeight: 1000,
    contextWeight: 1000,
    peerWeight: 1000,
    recencyScale: 1000,
  }
}

/** The study planner always retains its template and removes duplicate models. */
export function expertSettings(
  task: string,
  study: boolean,
  settings: {
    pairHistory: boolean
    useExperts: boolean
    compareHistory: boolean
    expertProfiles: ExpertProfile[]
  },
): { template?: ExpertProfile; grid: ExpertProfile[]; count: number } {
  if (
    task !== 'TemporalLinkPrediction' ||
    !settings.useExperts ||
    (!settings.pairHistory && !settings.expertProfiles.some(hasStrengths))
  )
    return { grid: [], count: 1 }
  const profiles = study ? settings.expertProfiles : settings.expertProfiles.slice(0, 1)
  if (!profiles.length || profiles.length > 16) throw new Error('Choose 1 to 16 expert profiles.')
  const keys = Object.keys(expertScales) as (keyof typeof expertScales)[]
  const baseline = profiles[0]!
  const eligible = (profile: ExpertProfile) =>
    [profile.repeat !== 0, profile.discovery !== 0].join(',')
  const unique = new Map<string, ExpertProfile>()
  for (const profile of profiles) {
    validateStrengths(profile)
    if (eligible(profile) !== eligible(baseline))
      throw new Error(
        'Keep Repeat and Discovery enabled or disabled consistently in every profile.',
      )
    for (const k of keys) {
      const min = k === 'recencyScale' ? 1 : 0
      if (!Number.isInteger(profile[k]) || profile[k] < min || profile[k] > 4000)
        throw new Error(`${expertScales[k]} must be a whole number from ${min} to 4000.`)
    }
    if (!profile.repeatWeight && !profile.discoveryWeight)
      throw new Error('At least one of repeat weight and discovery weight must be positive.')
    const strengths = hasStrengths(profile) ? signalKeys.map((k) => profile[k] ?? 1) : []
    unique.set([...keys.map((k) => profile[k]), ...strengths].join(','), { ...profile })
  }
  const grid = [...unique.values()]
  const template =
    study && settings.compareHistory && !restrictedPopulation(baseline) ? undefined : grid.shift()
  return { template, grid, count: 1 + grid.length }
}

/** Omit default link controls to preserve the submitted spec for existing jobs. */
export function linkTrainingSettings(
  task: string,
  settings: {
    negativeSampling: NegativeSampling
    hardPoolSize: string
    historicalLinks: boolean
    pairHistory: boolean
    pairwise: boolean
    excludeSeen?: boolean
  },
  checkpoint: string,
  experts?: ExpertProfile,
): JsonObject {
  if (task !== 'TemporalLinkPrediction') return {}
  const { negativeSampling, hardPoolSize: pool, historicalLinks, pairHistory, pairwise } = settings
  const mixture = experts && hasStrengths(experts)
  if (mixture) {
    validateStrengths(experts)
    if (
      !historicalLinks ||
      settings.excludeSeen ||
      !['Uniform', 'UniformEligible'].includes(negativeSampling)
    )
      throw new Error(
        'Temporal experts require historical links, uniform sampling and no legacy filter.',
      )
  }
  if (
    settings.excludeSeen &&
    (!historicalLinks || !['Uniform', 'UniformEligible'].includes(negativeSampling))
  )
    throw new Error(
      'First-time links require visible history and uniform or uniform eligible sampling.',
    )
  if (samplesPriorLinks(negativeSampling) && !historicalLinks)
    throw new Error('Include historical links to sample previously linked candidates.')
  if (pairHistory && !mixture && !samplesPriorLinks(negativeSampling))
    throw new Error('Pair history requires uniform eligible or stratified negative sampling.')
  if (negativeSampling === 'Uniform' && !pairwise && !settings.excludeSeen && !mixture) return {}
  const linkTraining: JsonObject = {}
  if (settings.excludeSeen) linkTraining.excludeSeen = true
  if (negativeSampling !== 'Uniform') linkTraining.negativeSampling = negativeSampling
  if (pairHistory) linkTraining.pairFeatures = 'HistoryV1'
  if (experts && (pairHistory || mixture)) linkTraining.experts = experts
  if (pairwise) {
    if (!rankingObjectives.includes(checkpoint))
      throw new Error('Pairwise ranking requires NDCG@K or Recall@K as the checkpoint metric.')
    linkTraining.loss = 'BprWithBce'
  }
  if (negativeSampling === 'MixedHard') {
    const hardPoolSize = Number(pool)
    if (
      !/^\d+$/.test(pool.trim()) ||
      !Number.isSafeInteger(hardPoolSize) ||
      hardPoolSize < 2 ||
      hardPoolSize > 32
    )
      throw new Error('Hard negative pool size must be a whole number between 2 and 32.')
    linkTraining.hardPoolSize = hardPoolSize
  }
  return { linkTraining }
}

export function validationSettings(
  task: string,
  checkpoint: string,
  interval: string,
  delta: string,
  report: boolean,
): JsonObject {
  if (!objectivesForRun(task).includes(checkpoint))
    throw new Error('Checkpoint metric is incompatible with the selected task.')
  const settings: JsonObject = { validationMetric: modelValidationMetric(task, checkpoint) }
  const steps = optionalCount(interval, 'Validation interval', Number.MAX_SAFE_INTEGER)
  if (steps !== undefined) settings.validationIntervalSteps = steps
  if (delta.trim()) {
    const value = Number(delta)
    if (
      !/^(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(delta.trim()) ||
      !Number.isFinite(value) ||
      value < 0
    )
      throw new Error('Minimum improvement must be a finite, nonnegative number.')
    settings.earlyStoppingMinDelta = value
  }
  if (report && supportsRanking(task)) settings.reportRankingMetrics = true
  return settings
}

export function forecastOverrides(
  task: string,
  length: string,
  lags: string,
  yearOverYear: string,
): JsonObject | undefined {
  if (task !== 'Forecast') return undefined
  const forecastLength = optionalCount(length, 'Forecast length', 10000)
  const lagTimesteps = optionalCount(lags, 'Lag timesteps', 4294967295)
  if (!['Default', 'Enabled', 'Disabled'].includes(yearOverYear))
    throw new Error('Select a valid year-over-year setting.')
  const forecast: JsonObject = {}
  if (forecastLength !== undefined) forecast.forecastLength = forecastLength
  if (lagTimesteps !== undefined) forecast.lagTimesteps = lagTimesteps
  if (yearOverYear !== 'Default') forecast.yearOverYear = yearOverYear === 'Enabled'
  return Object.keys(forecast).length ? forecast : undefined
}
