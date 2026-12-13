import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { createMemoryHistory } from 'vue-router'
import { expect, it } from 'vitest'
import { queryHistory, queryLanding, linkedModel } from '../src/query-history'
import {
  queryWorkspaceLocation,
  studyTrialLocation,
  withComparison,
} from '../src/query-resource-navigation'
import { createUiRouter } from '../src/router'

function resource(name: string, day: number, phase = 'Succeeded') {
  return create(ResourceSchema, {
    name,
    uid: name + '-uid',
    namespace: 'one',
    creationTimestamp: '2026-12-0' + day + 'T00:00:00Z',
    status: { phase },
  })
}
it('combines runs and studies newest first, keeps orphaned trials, and selects active training before newer results', () => {
  const run = resource('run', 2)
  const study = resource('study', 1, 'Running')
  const trial = resource('trial', 3, 'Running')
  const replacement = { ...trial, uid: 'different' }
  const prediction = resource('prediction', 5)
  const model = resource('model', 4)
  study.status!.trials = [{ trainingRun: { name: trial.name, uid: trial.uid } }]
  const rows = {
    TrainingStudy: [study],
    TrainingRun: [trial, run],
    Model: [model],
    PredictionRun: [prediction],
  }
  const history = queryHistory(rows)
  expect(history[0].items.map((i) => i.resource.name)).toEqual(['run', 'study'])
  expect(queryLanding(history)?.resource).toBe(study)
  expect(queryLanding(queryHistory({ ...rows, TrainingStudy: [] }))?.resource).toBe(trial)
  expect(queryLanding(queryHistory({ ...rows, TrainingRun: [replacement] }))?.resource).toBe(
    replacement,
  )
  study.status!.phase = 'Completed'
  expect(queryLanding(queryHistory(rows))?.resource).toBe(prediction)
  prediction.deletionTimestamp = '2026-12-06T00:00:00Z'
  expect(queryLanding(queryHistory(rows))?.resource).toBe(model)
  expect(queryLanding(queryHistory({}))).toBeUndefined()
})
it('resolves a saved query named new without colliding with creation', () => {
  const router = createUiRouter(createMemoryHistory('/ui/'))
  for (const name of ['new', 'sales']) {
    const route = router.resolve(queryWorkspaceLocation({ name, uid: 'saved' }))
    expect(route.name).toBe('query-workspace')
    expect(route.params.queryName).toBe(name)
    expect(route.query.queryUid).toBe('saved')
  }
  expect(router.resolve('/queries/new').params.queryName).toBeUndefined()
})
it('keeps the original study comparison through the exact trial and model routes', () => {
  const router = createUiRouter(createMemoryHistory('/ui/'))
  const study = router.resolve('/train/study/study?uid=study-uid&metric=val&axis=epoch')
  const trial = router.resolve(studyTrialLocation({ name: 'trial', uid: 'trial-uid' }, study))
  expect(trial.query).toEqual({
    uid: 'trial-uid',
    study: 'study',
    studyUid: 'study-uid',
    studyMetric: 'val',
    studyAxis: 'epoch',
  })
  const model = router.resolve(
    withComparison({ path: '/model/model', query: { uid: 'model-uid' } }, trial),
  )
  expect(model.query).toEqual({ ...trial.query, uid: 'model-uid' })
})

it('uses a pinned model title in prediction history and ignores replaced or conflicting identities', () => {
  const prediction = resource('scoring', 1)
  const model = resource('model', 1)
  prediction.spec = {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  }
  expect(linkedModel(prediction, { Model: [model] })).toBe(model)
  expect(linkedModel(prediction, { Model: [{ ...model, uid: 'replacement' }] })).toBeUndefined()
  prediction.status!.resolved = { modelRef: { name: model.name, uid: 'conflict' } }
  expect(linkedModel(prediction, { Model: [model] })).toBeUndefined()
  prediction.spec = { modelSource: { kind: 'TrainingStudy', name: 'study' } }
  prediction.status!.resolved = { modelRef: { name: model.name, uid: model.uid } }
  expect(linkedModel(prediction, { Model: [model] })).toBe(model)
})
