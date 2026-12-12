import { test, expect, vi } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const get = vi.fn()
vi.mock('../src/api', () => ({
  resourceApi: {
    GraphSnapshot: { get },
    SnapshotPreparation: { get },
    Model: { get },
    TrainingRun: { get },
    TrainingStudy: { get },
  },
  options: () => ({}),
  session: { namespace: 'team-a' },
}))
const { sourceIntent, validateSourceIntent } = await import('../src/source-selection')
const digest = 'sha256:' + 'a'.repeat(64)
test('pending producers submit without output identities and missing producers need no read', async () => {
  for (const kind of ['SnapshotPreparation', 'TrainingRun', 'TrainingStudy'] as const) {
    expect(sourceIntent(kind, 'future')).toEqual({ kind, name: 'future' })
    await validateSourceIntent({ kind, name: 'future' })
  }
  expect(get).not.toHaveBeenCalled()
})
test('selected pending producer pins UID without requiring readiness or best-so-far output', async () => {
  const pending = create(ResourceSchema, {
    name: 'study',
    uid: 'study-uid',
    status: { phase: 'Running', winner: { modelRef: { name: 'intermediate' } } },
  })
  const source = sourceIntent('TrainingStudy', 'study', pending)
  expect(source).toEqual({
    kind: 'TrainingStudy',
    name: 'study',
    expected: { producerUid: 'study-uid' },
  })
  get.mockResolvedValue(pending)
  await validateSourceIntent(source)
  get.mockResolvedValue({ ...pending, uid: 'replacement' })
  await expect(validateSourceIntent(source)).rejects.toThrow('identity changed')
})
test('published snapshot selections preserve exact identity and reject publication changes', async () => {
  const snapshot = create(ResourceSchema, {
    name: 'data',
    uid: 'data-uid',
    generation: 1n,
    status: {
      observedGeneration: 1,
      conditions: [{ type: 'Ready', status: 'True', observedGeneration: 1 }],
      publication: { artifactDigest: digest },
      dataIdentity: digest,
    },
  })
  const source = sourceIntent('GraphSnapshot', 'data', snapshot)
  expect(source.expected).toEqual({
    producerUid: 'data-uid',
    output: { uid: 'data-uid', artifactDigest: digest, dataIdentity: digest },
  })
  get.mockResolvedValue(snapshot)
  await validateSourceIntent(source)
  get.mockResolvedValue({
    ...snapshot,
    status: { ...snapshot.status, dataIdentity: 'sha256:' + 'b'.repeat(64) },
  })
  await expect(validateSourceIntent(source)).rejects.toThrow('publication changed')
})
test('source name cannot accidentally reuse another selected resource UID', () => {
  const old = create(ResourceSchema, { name: 'old', uid: 'old-uid' })
  expect(() => sourceIntent('TrainingRun', 'new', old)).toThrow('Refresh')
})
