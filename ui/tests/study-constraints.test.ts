import { expect, test } from 'vitest'
import { constraintSettings, newConstraint, temporalObjectives } from '../src/study-constraints'
import { objectivesForRun, objectivesForTask } from '../src/training-options'

test('temporal metrics are available only to historical temporal studies', () => {
  for (const metric of temporalObjectives) {
    expect(objectivesForTask('TemporalLinkPrediction', true)).toContain(metric.key)
    expect(objectivesForTask('TemporalLinkPrediction')).not.toContain(metric.key)
    expect(objectivesForTask('StaticLinkPrediction', true)).not.toContain(metric.key)
    expect(objectivesForRun('TemporalLinkPrediction')).not.toContain(metric.key)
  }
})

test('constraints omit unused fields and preserve inclusive zero bounds', () => {
  expect(constraintSettings([])).toEqual({})
  const rule = { ...newConstraint(), min: '0', max: '0', minRatio: '1.05' }
  expect(constraintSettings([rule, { ...rule, relative: true }])).toEqual({
    constraints: [
      { metric: 'ValidationNdcgAtK', min: 0, max: 0 },
      { metric: 'ValidationNdcgAtK', baseline: 'PersonalFrequency', minRatio: 1.05 },
    ],
  })
  for (const input of [
    {},
    { min: '-1' },
    { max: '1.01' },
    { min: '0.99', max: '0.98' },
    { relative: true },
    { relative: true, minRatio: '-1' },
    { relative: true, minRatio: '1e999' },
    { metric: 'ValidationLoss', min: '0' },
  ])
    expect(() => constraintSettings([{ ...newConstraint(), ...input }])).toThrow('Constraint 1')
  expect(() => constraintSettings(Array(9).fill(rule))).toThrow('eight')
})
