import { create, type JsonObject } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { expect, test } from 'vitest'
import { endpointRequest } from '../src/endpoint-request'

function endpoint() {
  return create(ResourceSchema, {
    name: 'rank',
    namespace: 'science',
    uid: 'rank-uid',
    generation: 2n,
    spec: { deploymentMode: 'Standard' },
    status: {
      observedGeneration: 2,
      conditions: [{ type: 'Ready', status: 'True', observedGeneration: 2 }],
      desiredRevisionDigest: 'new',
      availableRevisionDigest: 'new',
      inferenceServiceRef: { kind: 'InferenceService', name: 'serving', uid: 'child' },
    },
  })
}

test('uses the KServe child for DNS and the endpoint name for prediction', () => {
  const r = endpoint()
  const request = endpointRequest(r, 'Static')!
  expect(request.url).toBe('http://serving-predictor.science.svc/v2/models/rank/infer')
  expect(request.example).toContain('model + "/infer"')
  expect(request.example).not.toMatch(/timestamp_ns|event_row/)
  r.spec!.requestContext = { tables: [{ alias: 'events' }, { alias: 'details' }] }
  const temporal = endpointRequest(r, 'Temporal')!
  expect(temporal.example).toContain('values["timestamp_ns"]')
  expect(temporal.example).toContain('json.dumps({"events": [event_row]})')
  expect(temporal.aliases).toEqual(['events', 'details'])
})

test('withholds stale, missing, or unsafe targets', () => {
  const r = endpoint()
  const changes: JsonObject[] = [
    { observedGeneration: 1 },
    { conditions: [] },
    { availableRevisionDigest: 'old' },
    { inferenceServiceRef: {} },
    { inferenceServiceRef: { kind: 'InferenceService', name: 'x@other.service', uid: 'a' } },
  ]
  for (const change of changes)
    expect(endpointRequest({ ...r, status: { ...r.status, ...change } })).toBeUndefined()
  expect(endpointRequest({ ...r, name: 'x"\nprint()' })).toBeUndefined()
  expect(endpointRequest({ ...r, namespace: 'bad/path' })).toBeUndefined()
  expect(endpointRequest({ ...r, deletionTimestamp: 'now' })).toBeUndefined()
})
