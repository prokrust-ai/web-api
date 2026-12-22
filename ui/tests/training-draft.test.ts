import { describe, test, expect } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  workspaceDraftPrefix,
  readTrainingDraft,
  writeTrainingDraft,
  selectionPin,
  matchesSelectionPin,
  type DraftStorage,
} from '../src/training-draft'
function store(): DraftStorage {
  const values = new Map<string, string>()
  return {
    getItem: (key) => values.get(key) || null,
    setItem: (key, value) => {
      values.set(key, value)
    },
    removeItem: (key) => {
      values.delete(key)
    },
  }
}
const digest = 'sha256:' + 'a'.repeat(64)
describe('noncredential namespace training drafts', () => {
  test('roundtrips typed settings and exact identity pins without persisting credential fields', () => {
    const storage = store(),
      query = create(ResourceSchema, {
        name: 'query',
        uid: 'query-uid',
        status: { semanticDigest: digest, graphDigest: digest },
      })
    expect(
      writeTrainingDraft(
        'team-a',
        {
          mode: 'TrainingStudy',
          form: {
            name: 'pending-study',
            learningRate: 0.004,
            checkpoint: 'ValidationRecallAtK',
            validationInterval: '200',
            minDelta: '0',
            reportRanking: true,
            anchorMode: 'Event',
            eventTable: 'orders',
            entityRelation: 'orders-user_id-users',
            historicalLinks: true,
            excludeSeen: false,
            negativeSampling: 'Stratified',
            pairwise: true,
            pairHistory: true,
            useExperts: true,
            compareHistory: false,
            expertProfiles: [
              {
                discoveryWeight: 1700,
                peerWeight: 0,
                repeat: 0,
                seasonality: 0.35,
                secret: 'DO_NOT_STORE',
              },
            ],
            hardPoolSize: '4',
            query: 'query',
            forecastLength: '12',
            lagTimesteps: '4',
            yearOverYear: 'Disabled',
            token: 'DO_NOT_STORE',
            resources: {
              requests: { cpu: '750m', memory: '3Gi' },
              secretRef: { name: 'DO_NOT_STORE' },
            },
          },
          queryPin: selectionPin(query, 'query'),
        },
        storage,
      ),
    ).toBe(true)
    const raw = storage.getItem(workspaceDraftPrefix + 'train.team-a')!
    expect(raw).not.toContain('DO_NOT_STORE')
    expect(readTrainingDraft('team-a', storage)).toMatchObject({
      mode: 'TrainingStudy',
      form: {
        name: 'pending-study',
        learningRate: 0.004,
        checkpoint: 'ValidationRecallAtK',
        validationInterval: '200',
        minDelta: '0',
        reportRanking: true,
        anchorMode: 'Event',
        eventTable: 'orders',
        entityRelation: 'orders-user_id-users',
        historicalLinks: true,
        excludeSeen: false,
        negativeSampling: 'Stratified',
        pairwise: true,
        pairHistory: true,
        useExperts: true,
        compareHistory: false,
        expertProfiles: [
          {
            discoveryWeight: 1700,
            peerWeight: 0,
            repeat: 0,
            seasonality: 0.35,
            recencyScale: 1000,
          },
        ],
        hardPoolSize: '4',
        query: 'query',
        forecastLength: '12',
        lagTimesteps: '4',
        yearOverYear: 'Disabled',
      },
      queryPin: { uid: 'query-uid', semanticDigest: digest },
    })
    expect(readTrainingDraft('team-b', storage)).toBeUndefined()
  })
  test('preserves explicit versions and restores pre-selector independent drafts as V1', () => {
    const storage = store()
    for (const independentFamily of [
      'IndependentTemporalV1',
      'IndependentTemporalV2',
      undefined,
      'unknown',
    ]) {
      writeTrainingDraft(
        'team-a',
        {
          mode: 'TrainingRun',
          form: { independentTemporal: true, independentFamily },
        },
        storage,
      )
      const form = readTrainingDraft('team-a', storage)?.form
      expect(form?.independentTemporal).toBe(true)
      expect(form?.independentFamily).toBe(
        independentFamily === 'IndependentTemporalV2' ? independentFamily : 'IndependentTemporalV1',
      )
    }
    writeTrainingDraft(
      'team-a',
      { mode: 'TrainingStudy', form: { independentTemporal: false } },
      storage,
    )
    expect(readTrainingDraft('team-a', storage)?.form.independentFamily).toBeUndefined()
  })
  test('same names are insufficient when restored query UID or digest changed', () => {
    const original = create(ResourceSchema, {
        name: 'query',
        uid: 'original',
        status: { semanticDigest: digest, graphDigest: digest },
      }),
      pin = selectionPin(original, 'query')
    expect(matchesSelectionPin(original, pin, 'query')).toBe(true)
    expect(matchesSelectionPin({ ...original, uid: 'replacement' }, pin, 'query')).toBe(false)
    expect(
      matchesSelectionPin(
        { ...original, status: { ...original.status, semanticDigest: 'sha256:' + 'b'.repeat(64) } },
        pin,
        'query',
      ),
    ).toBe(false)
    expect(matchesSelectionPin(original, undefined, 'query')).toBe(false)
  })
  test('snapshot pin requires immutable identity and graph digest after re-fetch', () => {
    const original = create(ResourceSchema, {
        name: 'snapshot',
        uid: 'snapshot-uid',
        spec: { data: { expectedGraphDigest: digest } },
      }),
      pin = selectionPin(original, 'snapshot')
    expect(matchesSelectionPin(original, pin, 'snapshot')).toBe(true)
    expect(
      matchesSelectionPin(
        { ...original, spec: { data: { expectedGraphDigest: 'sha256:' + 'b'.repeat(64) } } },
        pin,
        'snapshot',
      ),
    ).toBe(false)
  })
  test('blocked storage, invalid JSON and foreign namespace never break the form', () => {
    const denied: DraftStorage = {
      getItem() {
        throw Error('blocked')
      },
      setItem() {
        throw Error('quota')
      },
      removeItem() {
        throw Error('blocked')
      },
    }
    expect(readTrainingDraft('team-a', denied)).toBeUndefined()
    expect(
      writeTrainingDraft('team-a', { mode: 'TrainingRun', form: { name: 'kept' } }, denied),
    ).toBe(false)
    const memory = store()
    memory.setItem(workspaceDraftPrefix + 'train.team-a', 'invalid')
    expect(readTrainingDraft('team-a', memory)).toBeUndefined()
    memory.setItem(
      workspaceDraftPrefix + 'train.team-a',
      JSON.stringify({
        version: 1,
        namespace: 'team-b',
        mode: 'TrainingRun',
        form: { name: 'wrong' },
      }),
    )
    expect(readTrainingDraft('team-a', memory)).toBeUndefined()
  })
})

test('study constraints survive a draft round trip using only form fields', () => {
  const memory = store()
  const rule = {
    metric: 'ValidationRepeatShareAtK',
    relative: false,
    min: '0.4',
    max: '',
    minRatio: '',
  }
  writeTrainingDraft(
    'team-a',
    {
      mode: 'TrainingStudy',
      form: { constraints: [{ ...rule, unknownField: 'discarded' }] },
    },
    memory,
  )
  expect(readTrainingDraft('team-a', memory)?.form.constraints).toEqual([rule])
})
