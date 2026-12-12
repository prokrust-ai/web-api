import { describe, expect, it } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { sameSource } from '../src/source-connection'

const selected = create(ResourceSchema, {
  namespace: 'team-a',
  name: 'source',
  uid: 'uid',
  generation: 1n,
  resourceVersion: '1',
  spec: { bucket: 'a', auth: { name: 'secret' } },
})
describe('inspection connector identity', () => {
  it('accepts resourceVersion/status changes and key reordering', () => {
    expect(
      sameSource(
        selected,
        create(ResourceSchema, {
          ...selected,
          resourceVersion: '2',
          status: { ready: true },
          spec: { auth: { name: 'secret' }, bucket: 'a' },
        }),
      ),
    ).toBe(true)
  })
  it('rejects source changes, generation changes and replacement identities', () => {
    for (const change of [
      { uid: 'new' },
      { generation: 2n },
      { spec: { bucket: 'b' } },
      { namespace: 'other' },
    ])
      expect(sameSource(selected, create(ResourceSchema, { ...selected, ...change }))).toBe(false)
  })
})
