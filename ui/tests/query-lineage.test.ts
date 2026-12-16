import { create, type JsonObject } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { expect, test } from 'vitest'
import { queryResources } from '../src/query-lineage'

const before = '2026-11-08T00:00:00Z'
const queryCreated = '2026-11-09T00:00:00Z'
const after = '2026-11-10T00:00:00Z'
const later = '2026-11-11T00:00:00Z'
const queryDigest = 'sha256:' + 'c'.repeat(64)
const graphDigest = 'sha256:graph'
const artifactDigest = 'sha256:model'

function resource(name: string, spec: JsonObject = {}, status: JsonObject = {}, date = after) {
  return create(ResourceSchema, {
    name,
    uid: `${name}-uid`,
    namespace: 'workspace',
    creationTimestamp: date,
    spec,
    status,
  })
}

const query = resource('revenue', {}, { semanticDigest: queryDigest, graphDigest }, queryCreated)
const queryRef = { name: query.name }
const studyTemplate = { template: { queryRef } }
const queryPin = { ...queryRef, uid: query.uid, generation: 1, semanticDigest: queryDigest }
const mainRun = resource('current-run', { queryRef }, { phase: 'Succeeded' })
const mainRunRef = { name: mainRun.name, uid: mainRun.uid }
const modelSpec = {
  trainingRunRef: mainRunRef,
  queryDigest,
  graphSnapshotDigest: graphDigest,
  artifact: { digest: artifactDigest },
}
const model = resource('revenue-model', modelSpec)
const modelPin = { name: model.name, uid: model.uid, artifactDigest }

test('name-only run intent uses creation order, namespace, and the query name', () => {
  const oldRun = resource('old-run', { queryRef }, { phase: 'Succeeded' }, before)
  const ambiguousRun = resource('same-second', { queryRef }, {}, queryCreated)
  const unknownDate = resource('no-date', { queryRef }, {}, '')
  const wrongQuery = resource('other-run', { queryRef: { name: 'other-query' } })
  const wrongNamespace = { ...mainRun, namespace: 'other-workspace' }
  const scoped = queryResources(query, {
    TrainingRun: [oldRun, mainRun, ambiguousRun, unknownDate, wrongQuery, wrongNamespace],
  })
  expect(scoped.TrainingRun).toEqual([mainRun])
})

test('study pins override same-name intent and carry exact trial identity to models', () => {
  const study = resource('study', studyTemplate, {
    pinnedInputs: { query: queryPin },
    trials: [{ trainingRun: mainRunRef }],
  })
  const replacementTrial = { ...mainRun, uid: 'replacement', creationTimestamp: before }
  const orphanModel = resource('orphan-model', {
    ...modelSpec,
    trainingRunRef: { name: mainRun.name, uid: 'replacement' },
  })
  const pending = resource('pending-study', studyTemplate, { phase: 'Pending' })
  const oldPending = resource('older-pending', studyTemplate, { phase: 'Pending' }, before)
  const oldQueryStudy = resource('previous-query-study', studyTemplate, {
    pinnedInputs: { query: { ...queryPin, uid: 'previous-query' } },
    trials: [{ trainingRun: mainRunRef }],
  })
  const oldDigestStudy = resource('previous-revision-study', studyTemplate, {
    pinnedInputs: { query: { ...queryPin, semanticDigest: 'sha256:older' } },
  })

  expect(
    queryResources(query, {
      TrainingStudy: [study, pending, oldPending, oldDigestStudy],
      TrainingRun: [mainRun],
      Model: [model, orphanModel],
    }),
  ).toMatchObject({
    TrainingStudy: [study, pending, oldDigestStudy],
    TrainingRun: [mainRun],
    Model: [model],
  })
  expect(
    queryResources(query, {
      TrainingStudy: [oldQueryStudy],
      TrainingRun: [mainRun],
      Model: [model],
    }),
  ).toMatchObject({ TrainingStudy: [], TrainingRun: [], Model: [] })
  expect(
    queryResources(query, {
      TrainingStudy: [study],
      TrainingRun: [replacementTrial],
      Model: [model, orphanModel],
    }),
  ).toMatchObject({ TrainingStudy: [study], TrainingRun: [], Model: [] })
})

test('models need an exact producer and retain earlier revisions of the same query UID', () => {
  const unrelated = resource('unrelated', { queryRef: { name: 'other-query' } })
  const digestOnly = resource('matching-content', {
    ...modelSpec,
    trainingRunRef: { name: unrelated.name, uid: unrelated.uid },
  })
  const changedQuery = resource('older-query-content', {
    ...modelSpec,
    queryDigest: 'sha256:older-query',
  })
  const changedGraph = resource('older-graph-snapshot', {
    ...modelSpec,
    graphSnapshotDigest: 'sha256:older-graph',
  })
  const wrongRun = resource('wrong-run', {
    ...modelSpec,
    trainingRunRef: { name: mainRun.name, uid: 'older-run' },
  })
  expect(
    queryResources(query, {
      TrainingRun: [unrelated, mainRun],
      Model: [model, digestOnly, changedQuery, changedGraph, wrongRun],
    }).Model,
  ).toEqual([model, changedQuery, changedGraph])
})

test('consumers follow exact bindings and only use chronological intent while pending', () => {
  const directSource = { modelSource: { kind: 'Model', name: model.name } }
  const runSource = { modelSource: { kind: 'TrainingRun', name: mainRun.name } }
  const fromRun = resource('prediction', runSource, {
    sourceBindings: {
      model: {
        producer: { kind: 'TrainingRun', ...mainRunRef },
        trainingRun: mainRunRef,
        output: modelPin,
      },
    },
  })
  const fromModel = resource('endpoint', directSource, {
    resolved: { modelRef: modelPin },
  })
  const pendingModel = resource('pending-model', directSource, {}, later)
  const pendingWithExactUid = resource('pending-pin', {
    modelSource: { kind: 'Model', name: model.name, expected: { producerUid: model.uid } },
  })
  const pendingOld = resource('older-pending', directSource, {}, before)
  const finishedNoBinding = resource(
    'finished-unbound',
    directSource,
    { phase: 'Succeeded' },
    later,
  )
  const staleProducer = resource('stale-producer', runSource, {
    sourceBindings: {
      model: {
        producer: { kind: 'TrainingRun', ...mainRunRef, uid: 'previous-run' },
        output: modelPin,
      },
    },
  })
  const staleOutput = resource('stale-output', directSource, {
    sourceBindings: {
      model: {
        producer: { kind: 'Model', ...modelPin },
        output: { ...modelPin, uid: 'previous-model' },
      },
    },
  })
  const changedArtifact = resource('changed-artifact', directSource, {
    sourceBindings: {
      model: {
        producer: { kind: 'Model', ...modelPin },
        output: { ...modelPin, artifactDigest: 'sha256:older' },
      },
    },
  })
  const scoped = queryResources(query, {
    TrainingRun: [mainRun],
    Model: [model],
    PredictionRun: [
      pendingOld,
      fromRun,
      staleProducer,
      pendingWithExactUid,
      finishedNoBinding,
      pendingModel,
    ],
    InferenceEndpoint: [staleOutput, fromModel, changedArtifact],
  })
  expect(scoped.PredictionRun).toEqual([fromRun, pendingWithExactUid, pendingModel])
  expect(scoped.InferenceEndpoint).toEqual([fromModel])
})

test('a study producer preserves its exact output and rejects a conflicting resolved endpoint', () => {
  const study = resource('study', studyTemplate, {
    pinnedInputs: { query: queryPin },
    trials: [{ trainingRun: mainRunRef }],
    winner: { trainingRun: mainRunRef },
    outputs: { model: modelPin },
  })
  const spec = { modelSource: { kind: 'TrainingStudy', name: study.name } }
  const sourceBindings = {
    model: {
      producer: { kind: 'TrainingStudy', name: study.name, uid: study.uid },
      trainingRun: mainRunRef,
      output: modelPin,
    },
  }
  const endpoint = resource('endpoint', spec, { sourceBindings, resolved: { modelRef: modelPin } })
  const conflicted = resource('conflicted', spec, {
    sourceBindings,
    resolved: { modelRef: { ...modelPin, uid: 'older-model' } },
  })
  const wrongWinner = resource('wrong-winner', spec, {
    sourceBindings: {
      model: { ...sourceBindings.model, output: { ...modelPin, uid: 'other-model' } },
    },
  })
  expect(
    queryResources(query, {
      TrainingStudy: [study],
      TrainingRun: [mainRun],
      InferenceEndpoint: [endpoint, conflicted, wrongWinner],
    }).InferenceEndpoint,
  ).toEqual([endpoint])
})

test('retained models remain in the frozen query after a producing run is removed or replaced', () => {
  const retained = resource(model.name, modelSpec, { trainingQueryRef: queryPin })
  const wrong = resource('wrong-query-model', modelSpec, {
    trainingQueryRef: { ...queryPin, uid: 'previous-query' },
  })
  const replaced = {
    ...mainRun,
    uid: 'replacement',
    status: { outputs: { model: { name: 'replacement-model' } } },
  }
  expect(queryResources(query, { Model: [retained, wrong] }).Model).toEqual([retained])
  expect(
    queryResources(query, { Model: [retained, wrong], TrainingRun: [replaced] }).Model,
  ).toEqual([retained])
})

test('controller pins override dates and reject replacements or conflicts', () => {
  const pinned = {
    ...mainRun,
    creationTimestamp: query.creationTimestamp,
    annotations: { 'ml.prokrust.ai/query-ref': JSON.stringify(queryPin) },
    labels: { 'ml.prokrust.ai/query-uid': query.uid },
  }
  const replaced = { ...query, uid: 'replacement', creationTimestamp: before }
  const detachedTrial = {
    ...pinned,
    uid: 'detached-uid',
    name: 'retained-trial',
    annotations: { ...pinned.annotations, 'ml.prokrust.ai/training-study-uid': 'removed-study' },
  }
  const conflicted = { ...pinned, labels: { 'ml.prokrust.ai/query-uid': 'another' } }
  const invalid = { ...mainRun, annotations: { 'ml.prokrust.ai/query-ref': '{' } }
  const labelOnly = { ...mainRun, labels: pinned.labels }
  const partial = { ...mainRun, annotations: pinned.annotations }
  const incomplete = {
    ...mainRun,
    labels: pinned.labels,
    annotations: { 'ml.prokrust.ai/query-ref': JSON.stringify({ ...queryPin, generation: 0 }) },
  }
  const earlierPin = { ...queryPin, uid: 'previous-query' }
  const study = {
    ...resource('study', studyTemplate, { pinnedInputs: { query: earlierPin } }),
    annotations: pinned.annotations,
    labels: pinned.labels,
  }
  const invalidModel = {
    ...resource('conflict', modelSpec, { trainingQueryRef: earlierPin }),
    annotations: pinned.annotations,
    labels: pinned.labels,
  }
  const rows = {
    TrainingRun: [pinned, detachedTrial, conflicted, invalid, labelOnly, partial, incomplete],
    TrainingStudy: [study],
    Model: [invalidModel],
  }
  expect(queryResources(query, rows)).toMatchObject({
    TrainingRun: [pinned, detachedTrial],
    TrainingStudy: [],
    Model: [],
  })
  expect(queryResources(replaced, rows).TrainingRun).toEqual([])
})

test('explicit scoring queries own predictions independently of the model and model replacements', () => {
  const scoring = resource('scoring', {}, {}, queryCreated)
  const scoringPin = {
    name: scoring.name,
    uid: scoring.uid,
    generation: 1,
    semanticDigest: queryDigest,
  }
  const modelSource = { kind: 'Model', name: model.name, expected: { producerUid: model.uid } }
  const scored = {
    ...resource('scored', { modelSource, queryRef: { name: scoring.name } }),
    annotations: { 'ml.prokrust.ai/query-ref': JSON.stringify(scoringPin) },
    labels: { 'ml.prokrust.ai/query-uid': scoring.uid },
  }
  const pending = resource('pending', { modelSource, queryRef: { name: scoring.name } })
  const inherited = resource('inherited', { modelSource })
  const retained = resource(model.name, modelSpec, { trainingQueryRef: queryPin })
  const rows = { Model: [retained], PredictionRun: [scored, pending, inherited] }
  expect(queryResources(query, rows).PredictionRun).toEqual([inherited])
  expect(queryResources(scoring, rows).PredictionRun).toEqual([scored, pending])
  expect(
    queryResources({ ...scoring, uid: 'replacement', creationTimestamp: later }, rows)
      .PredictionRun,
  ).toEqual([])
  expect(queryResources(scoring, { PredictionRun: [scored] }).PredictionRun).toEqual([scored])
})
