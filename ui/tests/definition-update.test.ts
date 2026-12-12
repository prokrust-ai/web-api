import { beforeEach, afterEach, describe, test, expect, vi } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { Code, ConnectError } from '@connectrpc/connect'
import { ResourceSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { catalog, connect, disconnect } from '../src/api'
import { updateWithBaseline, DefinitionConflict } from '../src/definition-update'
import { cloneObject, fieldChanges, sameObject } from '../src/object-draft'
const baseline = () =>
  create(ResourceSchema, {
    namespace: 'team-a',
    name: 'products',
    uid: 'table-uid',
    resourceVersion: '1',
    generation: 1n,
    spec: {
      columns: [
        { name: 'distribution_center_id', physicalType: 'Int64', semanticType: 'Numerical' },
      ],
      primaryKey: 'id',
      future: { preserve: true },
    },
  })
function fixture() {
  const original = baseline()
  const desired = cloneObject(original.spec!)
  ;(desired.columns as any[])[0].semanticType = 'Id'
  return {
    original,
    desired,
    get: vi.fn<typeof catalog.getTable>(),
    update: vi.fn<typeof catalog.updateTable>(),
  }
}
beforeEach(() => connect('team-a', 'unit-test-token'))
afterEach(() => disconnect())
describe('definition-aware atomic updates', () => {
  test('status-only versions and reordered object keys use latest CAS token without changing baseline', async () => {
    const f = fixture(),
      latest = {
        ...f.original,
        resourceVersion: '2',
        status: { phase: 'Ready' },
        spec: { future: { preserve: true }, primaryKey: 'id', columns: f.original.spec!.columns },
      }
    f.get.mockResolvedValue(latest)
    f.update.mockResolvedValue({ ...latest, spec: f.desired, resourceVersion: '3' })
    await updateWithBaseline({
      baseline: f.original,
      spec: f.desired,
      get: f.get,
      update: f.update,
    })
    expect(f.update.mock.calls[0]![0]).toMatchObject({
      uid: 'table-uid',
      resourceVersion: '2',
      spec: f.desired,
    })
    expect(f.original.resourceVersion).toBe('1')
    expect((f.original.spec!.columns as any[])[0].semanticType).toBe('Numerical')
  })
  test('actual definition changes and replacements retain draft and never write', async () => {
    for (const changed of [
      { ...baseline(), spec: { ...baseline().spec, primaryKey: 'new_key' } },
      { ...baseline(), uid: 'replacement' },
    ]) {
      const f = fixture()
      f.get.mockResolvedValue(changed)
      await expect(
        updateWithBaseline({ baseline: f.original, spec: f.desired, get: f.get, update: f.update }),
      ).rejects.toBeInstanceOf(DefinitionConflict)
      expect(f.update).not.toHaveBeenCalled()
      expect((f.desired.columns as any[])[0].semanticType).toBe('Id')
    }
  })
  test('CAS race re-reads baseline and retries only unchanged definitions', async () => {
    const f = fixture()
    f.get
      .mockResolvedValueOnce({ ...f.original, resourceVersion: '2' })
      .mockResolvedValueOnce({ ...f.original, resourceVersion: '3' })
    f.update
      .mockRejectedValueOnce(new ConnectError('Resource version changed', Code.Aborted))
      .mockResolvedValueOnce({ ...f.original, spec: f.desired, resourceVersion: '4' })
    await updateWithBaseline({
      baseline: f.original,
      spec: f.desired,
      get: f.get,
      update: f.update,
    })
    expect(f.get).toHaveBeenCalledTimes(2)
    expect(f.update.mock.calls.map((c) => c[0].resourceVersion)).toEqual(['2', '3'])
  })
  test('definition changed during CAS race stops before a second write', async () => {
    const f = fixture()
    f.get.mockResolvedValueOnce({ ...f.original, resourceVersion: '2' }).mockResolvedValueOnce({
      ...f.original,
      resourceVersion: '3',
      spec: { ...f.original.spec, primaryKey: 'other' },
    })
    f.update.mockRejectedValue(new ConnectError('Resource version changed', Code.Aborted))
    await expect(
      updateWithBaseline({ baseline: f.original, spec: f.desired, get: f.get, update: f.update }),
    ).rejects.toThrow('saved definition changed')
    expect(f.update).toHaveBeenCalledTimes(1)
  })
  test('permission errors never retry', async () => {
    const f = fixture()
    f.get.mockResolvedValue(f.original)
    f.update.mockRejectedValue(new ConnectError('Forbidden', Code.PermissionDenied))
    await expect(
      updateWithBaseline({ baseline: f.original, spec: f.desired, get: f.get, update: f.update }),
    ).rejects.toMatchObject({ code: Code.PermissionDenied })
    expect(f.get).toHaveBeenCalledTimes(1)
    expect(f.update).toHaveBeenCalledTimes(1)
  })
  test('status churn is bounded and managed ownership cannot be bypassed', async () => {
    const f = fixture()
    f.get.mockResolvedValue(f.original)
    f.update.mockRejectedValue(new ConnectError('Resource version changed', Code.Aborted))
    const failure = await updateWithBaseline({
      baseline: f.original,
      spec: f.desired,
      get: f.get,
      update: f.update,
    }).catch((error) => error)
    expect(failure.message).toContain('updating too quickly')
    expect(failure.latest).toBeUndefined()
    expect(f.update).toHaveBeenCalledTimes(3)
    const owned = fixture()
    owned.get.mockResolvedValue({
      ...owned.original,
      labels: { 'app.kubernetes.io/managed-by': 'Helm' },
    })
    await expect(
      updateWithBaseline({
        baseline: owned.original,
        spec: owned.desired,
        get: owned.get,
        update: owned.update,
      }),
    ).rejects.toThrow('managed by GitOps or Helm')
    expect(owned.update).not.toHaveBeenCalled()
  })
  test('baseline identity is captured before asynchronous reads', async () => {
    const f = fixture()
    const latest = { ...f.original }
    f.get.mockImplementation(async () => {
      f.original.uid = 'mutated-uid'
      return latest
    })
    f.update.mockResolvedValue(latest)
    await updateWithBaseline({
      baseline: f.original,
      spec: f.desired,
      get: f.get,
      update: f.update,
    })
    expect(f.update.mock.calls[0]![0].uid).toBe(latest.uid)
  })
  test('reviewed desired object is captured before asynchronous reads', async () => {
    const f = fixture()
    f.get.mockImplementation(async () => {
      ;(f.desired.columns as any[])[0].semanticType = 'Ignored'
      return f.original
    })
    f.update.mockResolvedValue(f.original)
    await updateWithBaseline({
      baseline: f.original,
      spec: f.desired,
      get: f.get,
      update: f.update,
    })
    expect((f.update.mock.calls[0]![0].spec!.columns as any[])[0].semanticType).toBe('Id')
  })
})
test('structured comparison ignores key order but preserves ordered arrays and field differences', () => {
  expect(sameObject({ x: 1, y: { a: 2, b: 3 } }, { y: { b: 3, a: 2 }, x: 1 })).toBe(true)
  expect(sameObject([1, 2], [2, 1])).toBe(false)
  expect(
    fieldChanges(
      { columns: [{ semanticType: 'Numerical' }] },
      { columns: [{ semanticType: 'Id' }] },
    ),
  ).toEqual([
    { path: 'columns[1].semanticType', before: 'Numerical', after: 'Id', kind: 'Changed' },
  ])
})
