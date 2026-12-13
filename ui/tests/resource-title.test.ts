import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { expect, test } from 'vitest'
import { resourceLabel, resourceTitle, titleAnnotation } from '../src/resource-title'

const trainingRun = { name: 'ts-123-c00-s01', uid: 'run-uid' }
const modelRef = { name: 'model-xxxx', uid: 'model-uid' }
const model = create(ResourceSchema, { ...modelRef, spec: { trainingRunRef: trainingRun } })
const trial = { trainingRun, candidateIndex: 0, seed: '42', modelRef }
const study = create(ResourceSchema, { name: 'study', status: { trials: [trial] } })
const rows = { TrainingStudy: [study] }

test('titles are trimmed, optional and independent of identity', () => {
  for (const kind of ['PredictionQuery', 'TableSnapshot', 'GraphSnapshot', 'Model'] as const) {
    const titled = create(ResourceSchema, {
      name: 'technical',
      annotations: { [titleAnnotation]: '  July sales  ' },
    })
    expect(resourceLabel(kind, titled)).toBe('July sales (technical)')
    titled.annotations[titleAnnotation] = '    '
    expect(resourceTitle(kind, titled)).toBe('technical')
  }
})
test('a retained model uses its run pin and actual trial seed when available', () => {
  expect(resourceTitle('Model', model)).toBe(trainingRun.name)
  expect(resourceTitle('Model', model, rows)).toBe('study · Candidate 1 · Seed 42')
  expect(resourceTitle('TrainingRun', create(ResourceSchema, trainingRun), rows)).toBe(
    'study · Candidate 1 · Seed 42',
  )
  const renamed = create(ResourceSchema, {
    ...modelRef,
    spec: model.spec,
    annotations: { [titleAnnotation]: 'Champion' },
  })
  expect(resourceTitle('Model', renamed, rows)).toBe('Champion')
})
test('a reused name cannot inherit an unrelated trial label', () => {
  for (const value of [
    { ...trial, trainingRun: { ...trainingRun, uid: 'old' } },
    { ...trial, modelRef: { ...modelRef, uid: 'old' } },
    { ...trial, seed: '' },
  ]) {
    const other = create(ResourceSchema, { name: 'other', status: { trials: [value] } })
    expect(resourceTitle('Model', model, { TrainingStudy: [other] })).toBe(trainingRun.name)
  }
})
