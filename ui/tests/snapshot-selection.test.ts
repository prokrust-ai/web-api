import { expect, test } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  compatibleSnapshot,
  publishedSnapshotPin,
  assertPublishedSnapshotPin,
} from '../src/snapshot-selection'
const digest = 'sha256:' + 'a'.repeat(64)
const query = create(ResourceSchema, {
  generation: 1n,
  spec: { graphRef: { name: 'commerce' } },
  status: { graphDigest: digest },
})
const snapshot = () =>
  create(ResourceSchema, {
    generation: 1n,
    spec: { data: { graphRef: { name: 'commerce' }, expectedGraphDigest: digest } },
    status: {
      observedGeneration: 1,
      conditions: [{ type: 'Ready', status: 'True', observedGeneration: 1 }],
    },
  })
test('auto-selection requires graph and validated graph digest, not just Ready', () => {
  const data = snapshot()
  const spec = data.spec!.data as Record<string, unknown>
  expect(compatibleSnapshot(query, data)).toBe(true)
  spec.graphRef = { name: 'other' }
  expect(compatibleSnapshot(query, data)).toBe(false)
  spec.graphRef = { name: 'commerce' }
  spec.expectedGraphDigest = 'sha256:' + 'b'.repeat(64)
  expect(compatibleSnapshot(query, data)).toBe(false)
})
test('missing query and stale snapshot generation cannot be selected', () => {
  const data = snapshot()
  expect(compatibleSnapshot(undefined, data)).toBe(false)
  data.generation = 2n
  expect(compatibleSnapshot(query, data)).toBe(false)
})

test('selected publication pins reject replacement and changed artifact or data identity', () => {
  const value = snapshot()
  value.name = 'captured'
  value.uid = 'snapshot-uid'
  value.status!.dataIdentity = digest
  value.status!.publication = { artifactDigest: digest }
  const pin = publishedSnapshotPin(value)
  expect(pin).toEqual({
    name: 'captured',
    uid: 'snapshot-uid',
    artifactDigest: digest,
    dataIdentity: digest,
  })
  for (const key of ['uid', 'artifactDigest', 'dataIdentity'])
    expect(() => assertPublishedSnapshotPin(value, { ...pin, [key]: 'changed' })).toThrow(
      'publication changed',
    )
  value.status!.publication = {}
  expect(() => publishedSnapshotPin(value)).toThrow('no current verified publication')
})
