import { create } from '@bufbuild/protobuf'
import { expect, test } from 'vitest'
import {
  ResourceSchema,
  TrainingDiagnosticsSummaryResponseSchema,
  TrainingMetricDescriptorSchema,
  TrainingMetricPointSchema,
  TrainingReportResponseSchema,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  chartBounds,
  compatible,
  studyAxes,
  studyMetrics,
  studySelection,
  validationDescriptors,
  validationScores,
  rankingComparisons,
} from '../src/study-comparison'
import {
  isActiveTraining,
  logPrefix,
  appendLog,
  tailLimit,
  type TrainingLine,
} from '../src/training-logs'

function trial(candidateIndex: number, seed: string, validationScore: number, phase = 'Succeeded') {
  const name = 'run-' + candidateIndex + '-' + seed
  return {
    candidateIndex,
    seed,
    validationScore,
    phase,
    trainingRun: { name, uid: name },
    modelRef: { name: 'model-' + name, uid: 'model-' + name },
  }
}
test('study displays the reported winner and first declared seed source rather than the highest individual score', () => {
  const seeds = ['44', '67']
  const first = trial(1, '44', 0.5)
  const study = create(ResourceSchema, {
    spec: { objective: 'ValidationAccuracy', seeds },
    status: {
      trials: [trial(1, '67', 0.9), trial(0, '44', 0.95), first, trial(0, '67', 0.05)],
      winner: { ...first, meanValidationScore: 0.7 },
    },
  })
  const result = studySelection(study)
  expect(result.model).toEqual(first.modelRef)
  expect(result.winningRun).toEqual(first.trainingRun)
  expect(result.candidates.map((row) => [row.name, row.selected, row.mean])).toEqual([
    ['Candidate 2', true, 0.7],
    ['Candidate 1', false, 0.5],
  ])
  expect(result.trials.map((row) => row.label)).toEqual([
    'Candidate 1 · Seed 44',
    'Candidate 1 · Seed 67',
    'Candidate 2 · Seed 44',
    'Candidate 2 · Seed 67',
  ])
})
test('study ranks only eligible means, retains planned trials and never invents a winner', () => {
  const missingModel = { ...trial(4, '67', 0), modelRef: null }
  const study = create(ResourceSchema, {
    spec: { objective: 'ValidationMae', seeds: ['44', '67'] },
    status: {
      trials: [
        trial(0, '67', 0.1),
        trial(1, '44', 0.2),
        trial(1, '67', 0.3),
        trial(2, '44', 0),
        trial(2, '67', 0, 'Failed'),
        trial(3, '44', 0),
        trial(3, '67', 0),
        trial(4, '44', 0),
        missingModel,
        trial(5, '44', 0),
        trial(5, '44', 0),
        trial(5, '67', 0),
      ],
      plannedTrials: [{ candidateIndex: 0, seed: '44' }],
    },
  })
  const result = studySelection(study)
  expect(result.candidates.some((c) => c.selected)).toBe(false)
  expect(result.candidates.map((c) => c.mean)).toEqual([
    0,
    0.25,
    undefined,
    undefined,
    undefined,
    undefined,
  ])
  expect(result.trials[0]).toMatchObject({ phase: 'Planned', run: undefined })
})
test('compare the study objective on the most common axis, preserving split, unit and K', () => {
  const validation = create(TrainingMetricDescriptorSchema, {
    key: 'validation/ndcg_at_k',
    unit: 'fraction',
    split: 'Validation',
    parameters: { k: '10' },
  })
  const summary = create(TrainingDiagnosticsSummaryResponseSchema, {
    descriptors: [
      { ...validation, key: 'training/loss', split: 'Train' },
      { ...validation, key: 'validation/objective' },
      { ...validation, key: 'final/validation/ndcg_at_k' },
      { ...validation, key: 'test/objective', split: 'Test' },
      validation,
    ],
    axes: ['epoch', 'elapsed'],
  })
  const second = { ...summary, axes: ['elapsed'] }
  const metrics = studyMetrics([summary, second], 'ValidationNdcgAtK')
  expect(metrics.map((m) => m.key)).toEqual([
    'validation/ndcg_at_k',
    'validation/objective',
    'training/loss',
  ])
  expect(studyAxes([summary, second], metrics[0]).map((a) => a.value)).toEqual(['elapsed', 'epoch'])
  for (const mismatch of [
    { unit: 'score' },
    { split: 'Train' },
    { parameters: { k: '5' } },
    { direction: 'minimize' },
    { reduction: 'sum' },
  ]) {
    expect(
      compatible({ ...summary, descriptors: [{ ...validation, ...mismatch }] }, validation),
    ).toBe(false)
  }
})
test('additional validation metrics need compatible pinned reports and exclude the study objective', () => {
  const key = 'final/validation/precision_at_k'
  const descriptor = create(TrainingMetricDescriptorSchema, {
    key,
    label: 'Precision@5',
    split: 'Validation',
    unit: 'fraction',
    direction: 'Maximize',
    parameters: { k: '5' },
  })
  const summary = create(TrainingDiagnosticsSummaryResponseSchema, {
    finalReportDigest: 'a',
    descriptors: [
      descriptor,
      { ...descriptor, key: 'final/validation/ndcg_at_k' },
      { ...descriptor, key: 'final/test/precision_at_k', split: 'Test' },
      { ...descriptor, key: 'validation/precision_at_k' },
    ],
  })
  const other = { ...summary, finalReportDigest: 'b' }
  const metrics = (second: typeof summary) =>
    validationDescriptors([summary, second], 'ValidationNdcgAtK')
  expect(metrics(other)).toEqual([descriptor])
  expect(metrics({ ...other, finalReportDigest: '' })).toEqual([])
  for (const mismatch of [
    { parameters: { k: '10' } },
    { direction: 'Minimize' },
    { unit: 'score' },
    { split: 'Train' },
    { reduction: 'sum' },
  ])
    expect(metrics({ ...other, descriptors: [{ ...descriptor, ...mismatch }] })).toEqual([])
})

test('a study reads finite scores only from the validation split of the matching trial report', () => {
  const summary = create(TrainingDiagnosticsSummaryResponseSchema, {
    trainingRunUid: 'run',
    finalReportDigest: 'a',
  })
  const report = create(TrainingReportResponseSchema, {
    trainingRunUid: 'run',
    reportDigest: 'a',
    reportJson: JSON.stringify({
      test: { taskMetrics: { recallAtK: 1 } },
      train: { meanLoss: 10 },
      validation: {
        meanLoss: 0.1,
        taskMetrics: { averagePrecisionAtK: 0, precisionAtK: 0.4, recallAtK: 'missing' },
      },
    }),
  })
  expect(Object.fromEntries(validationScores(summary, report).scores)).toEqual({
    'final/validation/loss': 0.1,
    'final/validation/map_at_k': 0,
    'final/validation/precision_at_k': 0.4,
  })
  expect(validationScores(summary, { ...report, reportDigest: 'replacement' }).scores.size).toBe(0)
  expect(validationScores(summary, { ...report, trainingRunUid: 'replacement' }).scores.size).toBe(
    0,
  )
})

test('shared axes only include finite observations on the selected coordinate', () => {
  const point = (epoch?: number, value?: number) =>
    create(TrainingMetricPointSchema, { epoch, value })
  const curves = [
    { points: [point(2, 4), point(undefined, 100), point(1)] },
    { points: [point(6, 9), point(8, NaN)] },
  ]
  expect(chartBounds(curves, 'epoch')).toEqual({
    axisMin: 2,
    axisMax: 6,
    valueMin: 3.6,
    valueMax: 9.4,
  })
  expect(chartBounds(curves, 'step')).toEqual({})
})
test('log replay replaces only the matching pod tail and keeps memory bounded', () => {
  const lines: TrainingLine[] = []
  function line(pod: string, value: string, reconnect = false) {
    return appendLog(lines, { pod, prefix: logPrefix('run', pod), line: value }, reconnect)
  }
  line('run-fit-model-234', 'same')
  line('run-prepare-123', 'other')
  line('run-fit-model-234', 'same', true)
  line('run-fit-model-234', 'same')
  expect(lines.map((l) => l.line)).toEqual(['other', 'same', 'same'])
  expect(lines[1]!.prefix).toBe('[fit-model / run-fit-model-234]')
  expect(logPrefix('other', 'run-fit-model-234')).toBe('[main / run-fit-model-234]')
  for (let i = 0; i < tailLimit; i++) line('third', String(i))
  expect(lines).toHaveLength(tailLimit)
  expect(lines[0]!.line).toBe('0')
  expect(line('third', 'x'.repeat(1_000_000))).toBe(true)
  expect(lines).toHaveLength(1)
  expect(lines[0]!.line.length + lines[0]!.prefix.length).toBeLessThanOrEqual(200_000)
})
test('only live run identities can expose logs', () => {
  for (const phase of [
    'Failed',
    'Succeeded',
    'Cancelled',
    'Evicted',
    'Ready',
    'Error',
    'Terminated',
  ]) {
    expect(isActiveTraining(create(ResourceSchema, { uid: 'id', status: { phase } }))).toBe(false)
  }
  const run = create(ResourceSchema, { uid: 'id', status: { phase: 'Running' } })
  expect(isActiveTraining(run)).toBe(true)
  expect(isActiveTraining({ ...run, deletionTimestamp: '2026-12-13' })).toBe(false)
  expect(isActiveTraining({ ...run, uid: '' })).toBe(false)
})

test('exclusions preserve mean scores without fabricating a winner', () => {
  const study = create(ResourceSchema, {
    spec: {
      seeds: ['44', '67'],
      objective: 'ValidationDiscoveryPrecisionAtK',
      constraints: [{ metric: 'ValidationNdcgAtK', baseline: 'PersonalFrequency', minRatio: 1 }],
    },
    status: {
      failure: { code: 'StudyNoQualifyingCandidate' },
      candidateExclusions: [{ candidateIndex: 0, reasons: ['NDCG below personal frequency'] }],
      trials: [
        { ...trial(0, '44', 0.8), constraintScores: [{ value: 0.1, baseline: 0.4 }] },
        { ...trial(0, '67', 0.4), constraintScores: [{ value: 0.3, baseline: 0.2 }] },
      ],
    },
  })
  const result = studySelection(study)
  expect(result.noQualifier).toBe(true)
  expect(result.objective).toMatchObject({ label: 'Discovery precision@K', maximize: true })
  expect(result.model).toBeUndefined()
  const group = result.candidates[0]!
  expect(group.selected).toBe(false)
  expect(group.mean).toBeCloseTo(0.6)
  expect(group.checks[0]?.value).toBeCloseTo(0.2)
  expect(group.checks[0]?.baseline).toBeCloseTo(0.3)
  expect(group.reasons).toEqual(['NDCG below personal frequency'])
})

test('temporal comparisons keep K values separate and omit undefined ratios', () => {
  const group = { relevant: 2, recommended: 2, hits: 1, precision: 0.5, recall: 0.5, share: 1 }
  const model = { repeat: group, discovery: { ...group, precision: undefined } }
  const ranking = {
    k: 5,
    rows: 2,
    nonemptyRows: 1,
    rate: 0.5,
    overall: 0.1,
    nonempty: 0.2,
    temporal: { model, baseline: model, ndcgAtK: 0, difference: 0.1, lift: undefined },
  }
  const reports = [
    { uid: 'a', ranking },
    { uid: 'b', ranking: { ...ranking, k: 10 } },
  ]
  const objective = 'ValidationRepeatRecallAtK'
  expect(rankingComparisons(reports, objective)).toEqual([])
  const options = rankingComparisons([...reports, { uid: 'c', ranking }], objective)
  const labels = options.map((item) => item.label)
  expect(labels).toContain('Repeat precision@5')
  expect(labels).not.toContain('Discovery precision@5')
  expect(labels).not.toContain('Repeat recall@5')
  expect(labels).toContain('NDCG@5 difference vs personal frequency')
  expect(labels.join(' ')).not.toContain('lift')
})
