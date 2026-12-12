import { describe, expect, test } from 'vitest'
import {
  forecastOverrides,
  expertSettings,
  neutralExpertProfile,
  mixtureProfile,
  validateStrengths,
  linkTrainingSettings,
  modelValidationMetric,
  validationSettings,
  objectivesForRun,
  objectivesForTask,
} from '../src/training-options'

describe('task-aware training settings', () => {
  const base = {
    negativeSampling: 'Uniform',
    hardPoolSize: '8',
    pairwise: false,
    pairHistory: false,
    historicalLinks: false,
  } as const
  const hard = { ...base, negativeSampling: 'MixedHard' } as const
  test('first-time links require historical visibility and a compatible sampler', () => {
    const task = 'TemporalLinkPrediction'
    const only = {
      ...base,
      historicalLinks: true,
      negativeSampling: 'UniformEligible' as const,
      excludeSeen: true,
    }
    expect(linkTrainingSettings(task, only, 'ValidationLoss')).toEqual({
      linkTraining: { negativeSampling: 'UniformEligible', excludeSeen: true },
    })
    expect(linkTrainingSettings(task, { ...only, excludeSeen: false }, 'ValidationLoss')).toEqual({
      linkTraining: { negativeSampling: 'UniformEligible' },
    })
    expect(
      linkTrainingSettings(task, { ...only, negativeSampling: 'Uniform' }, 'ValidationLoss'),
    ).toEqual({ linkTraining: { excludeSeen: true } })
    expect(() =>
      linkTrainingSettings(
        task,
        { ...only, negativeSampling: 'Uniform', pairHistory: true },
        'ValidationLoss',
      ),
    ).toThrow(/Pair history/)
    for (const negativeSampling of ['MixedHard', 'Stratified'] as const) {
      expect(() =>
        linkTrainingSettings(task, { ...only, negativeSampling }, 'ValidationLoss'),
      ).toThrow(/First-time/)
    }
    expect(() =>
      linkTrainingSettings(task, { ...only, historicalLinks: false }, 'ValidationLoss'),
    ).toThrow(/First-time/)
    expect(linkTrainingSettings('StaticLinkPrediction', only, 'ValidationLoss')).toEqual({})
  })
  test('fractional experts support simple profiles and compare only identical populations', () => {
    const task = 'TemporalLinkPrediction'
    const profile = mixtureProfile()
    const settings = {
      ...base,
      historicalLinks: true,
      useExperts: true,
      compareHistory: true,
      expertProfiles: [profile, { ...profile, discovery: 0.4 }],
    }
    expect(expertSettings(task, true, settings).count).toBe(3)
    expect(linkTrainingSettings(task, settings, 'ValidationLoss', profile)).toEqual({
      linkTraining: { experts: profile },
    })
    expect(() =>
      linkTrainingSettings(
        task,
        { ...settings, historicalLinks: false },
        'ValidationLoss',
        profile,
      ),
    ).toThrow()
    expect(() =>
      linkTrainingSettings(
        task,
        { ...settings, negativeSampling: 'Stratified' },
        'ValidationLoss',
        profile,
      ),
    ).toThrow()
    for (const value of [-0.1, 1.01, Number.NaN, Number.POSITIVE_INFINITY, 1e-90]) {
      expect(() => validateStrengths({ seasonality: value })).toThrow()
    }
    expect(() => validateStrengths({ repeat: 0, discovery: 0 })).toThrow()
    settings.expertProfiles[0]!.repeat = 0
    expect(() => expertSettings(task, true, settings)).toThrow(/every profile/)
    settings.expertProfiles[1]!.repeat = 0
    expect(expertSettings(task, true, settings)).toEqual({
      template: profile,
      grid: [settings.expertProfiles[1]],
      count: 2,
    })
  })
  test('expert grids preserve the control and deduplicate complete profiles', () => {
    const task = 'TemporalLinkPrediction'
    const profile = neutralExpertProfile()
    const variant = { ...profile, recencyScale: 450, peerWeight: 0, discoveryWeight: 2200 }
    const settings = {
      ...base,
      historicalLinks: true,
      negativeSampling: 'UniformEligible' as const,
      pairHistory: true,
      useExperts: true,
      compareHistory: true,
      expertProfiles: [profile, variant, variant],
    }
    expect(expertSettings(task, true, settings)).toEqual({
      template: undefined,
      grid: [profile, variant],
      count: 3,
    })
    expect(expertSettings(task, true, { ...settings, compareHistory: false })).toEqual({
      template: profile,
      grid: [variant],
      count: 2,
    })
    expect(expertSettings(task, false, settings)).toEqual({ template: profile, grid: [], count: 1 })
    expect(expertSettings('StaticLinkPrediction', true, settings)).toEqual({ grid: [], count: 1 })
    expect(expertSettings(task, true, { ...settings, pairHistory: false })).toEqual({
      grid: [],
      count: 1,
    })
    expect(linkTrainingSettings(task, settings, 'ValidationLoss', variant)).toEqual({
      linkTraining: {
        pairFeatures: 'HistoryV1',
        negativeSampling: 'UniformEligible',
        experts: variant,
      },
    })
    for (const bad of [
      { discoveryWeight: 0, repeatWeight: 0 },
      { contextWeight: 1.3 },
      { peerWeight: 4001 },
      { recencyScale: 0 },
      { repeatWeight: -1 },
    ])
      expect(() =>
        expertSettings(task, true, { ...settings, expertProfiles: [{ ...profile, ...bad }] }),
      ).toThrow()
  })
  test('emits mixed hard negatives only for opted-in temporal links', () => {
    const task = 'TemporalLinkPrediction'
    expect(linkTrainingSettings(task, base, 'ValidationLoss')).toEqual({})
    expect(
      linkTrainingSettings('StaticLinkPrediction', { ...hard, pairwise: true }, 'ValidationLoss'),
    ).toEqual({})
    for (const n of [2, 32]) {
      expect(
        linkTrainingSettings(task, { ...hard, hardPoolSize: String(n) }, 'ValidationLoss'),
      ).toEqual({
        linkTraining: { negativeSampling: 'MixedHard', hardPoolSize: n },
      })
    }
    for (const value of ['', '1', '3.5', '33'])
      expect(() =>
        linkTrainingSettings(task, { ...hard, hardPoolSize: value }, 'ValidationLoss'),
      ).toThrow(/pool size/)
  })
  test('pairwise loss needs a ranking checkpoint and works with either sampler', () => {
    const task = 'TemporalLinkPrediction'
    expect(() => linkTrainingSettings(task, { ...base, pairwise: true }, 'ValidationLoss')).toThrow(
      /checkpoint/,
    )
    for (const metric of ['ValidationNdcgAtK', 'ValidationRecallAtK']) {
      expect(linkTrainingSettings(task, { ...base, pairwise: true }, metric)).toEqual({
        linkTraining: { loss: 'BprWithBce' },
      })
      expect(linkTrainingSettings(task, { ...hard, pairwise: true }, metric)).toEqual({
        linkTraining: { loss: 'BprWithBce', negativeSampling: 'MixedHard', hardPoolSize: 8 },
      })
    }
  })

  test('samples past pairs only when visible and omits unused pair features and hard-pool fields', () => {
    const task = 'TemporalLinkPrediction'
    for (const negativeSampling of ['UniformEligible', 'Stratified'] as const) {
      const settings = { ...base, negativeSampling, historicalLinks: true }
      expect(() =>
        linkTrainingSettings(task, { ...settings, historicalLinks: false }, 'ValidationLoss'),
      ).toThrow(/historical/)
      expect(linkTrainingSettings(task, settings, 'ValidationLoss')).toEqual({
        linkTraining: { negativeSampling },
      })
      expect(
        linkTrainingSettings(
          task,
          { ...settings, pairHistory: true, pairwise: true },
          'ValidationNdcgAtK',
        ),
      ).toEqual({
        linkTraining: { negativeSampling, loss: 'BprWithBce', pairFeatures: 'HistoryV1' },
      })
    }
    for (const settings of [base, hard]) {
      expect(() =>
        linkTrainingSettings(
          task,
          { ...settings, historicalLinks: true, pairHistory: true },
          'ValidationLoss',
        ),
      ).toThrow(/Pair history/)
    }
  })

  test('offers only objectives accepted by the operator for each PQL task', () => {
    for (const task of ['Regression', 'Forecast'])
      expect(objectivesForTask(task)).toEqual(['ValidationLoss', 'ValidationMae', 'ValidationMse'])
    for (const task of ['BinaryClassification', 'MulticlassClassification'])
      expect(objectivesForTask(task)).toEqual(['ValidationLoss', 'ValidationAccuracy'])
    expect(objectivesForTask('MultilabelClassification')).toEqual(['ValidationLoss'])
    for (const task of ['CategoryRanking', 'StaticLinkPrediction', 'TemporalLinkPrediction']) {
      const choices = ['ValidationLoss', 'ValidationNdcgAtK', 'ValidationRecallAtK']
      expect(objectivesForTask(task)).toEqual(choices)
      expect(objectivesForRun(task)).toEqual(choices)
      expect(modelValidationMetric(task, 'ValidationNdcgAtK')).toBe('NdcgAtK')
      expect(modelValidationMetric(task, 'ValidationRecallAtK')).toBe('RecallAtK')
    }
    expect(modelValidationMetric('Regression', 'ValidationMae')).toBe('Mae')
    expect(modelValidationMetric('Forecast', 'ValidationMae')).toBe('TaskLoss')
    expect(objectivesForRun('Regression')).toEqual(['ValidationLoss', 'ValidationMae'])
    expect(objectivesForRun('Forecast')).toEqual(['ValidationLoss'])
  })

  test('keeps validation defaults sparse and prevents incompatible selection', () => {
    expect(validationSettings('Regression', 'ValidationLoss', '', '', false)).toEqual({
      validationMetric: 'TaskLoss',
    })
    expect(
      validationSettings('TemporalLinkPrediction', 'ValidationLoss', '250', '0', true),
    ).toEqual({
      validationMetric: 'TaskLoss',
      validationIntervalSteps: 250,
      earlyStoppingMinDelta: 0,
      reportRankingMetrics: true,
    })
    for (const task of [
      'Forecast',
      'MultilabelClassification',
      'BinaryClassification',
      'Regression',
    ]) {
      expect(validationSettings(task, 'ValidationLoss', '', '', true)).toEqual({
        validationMetric: 'TaskLoss',
      })
      expect(() => validationSettings(task, 'ValidationRecallAtK', '', '', false)).toThrow()
    }
    for (const n of ['0', '1.2', 'NaN', '-1', '9007199254740992'])
      expect(() => validationSettings('Regression', 'ValidationLoss', n, '', false)).toThrow()
    for (const d of ['-1', 'NaN', 'Infinity', '1e999', '0x5'])
      expect(() => validationSettings('Regression', 'ValidationLoss', '', d, false)).toThrow()
  })

  test('omits defaults, preserves explicit false and never applies forecast inputs to other tasks', () => {
    expect(forecastOverrides('Forecast', '', '', 'Default')).toBeUndefined()
    expect(forecastOverrides('Forecast', '12', '4', 'Disabled')).toEqual({
      forecastLength: 12,
      lagTimesteps: 4,
      yearOverYear: false,
    })
    expect(forecastOverrides('Forecast', '', '', 'Enabled')).toEqual({ yearOverYear: true })
    expect(forecastOverrides('Regression', '12', '4', 'Enabled')).toBeUndefined()
  })

  test('validates optional integer overrides against API ranges', () => {
    for (const value of ['0', '10001', '-1', '1.5', '1e2'])
      expect(() => forecastOverrides('Forecast', value, '', 'Default')).toThrow()
    for (const value of ['0', '4294967296', '-1', '2.5'])
      expect(() => forecastOverrides('Forecast', '', value, 'Default')).toThrow()
    expect(forecastOverrides('Forecast', '10000', '4294967295', 'Default')).toEqual({
      forecastLength: 10000,
      lagTimesteps: 4294967295,
    })
  })
})
