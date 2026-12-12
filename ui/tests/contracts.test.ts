import { expect, test } from 'vitest'
import { create } from '@bufbuild/protobuf'
import {
  ResourceSchema,
  ArtifactFileSchema,
  DownloadArtifactFileResponseSchema,
  PreviewValueSchema,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { connect, disconnect, options, session } from '../src/api'
import { ready, phase, licenseAdmission, previewValue } from '../src/resources'
import { integers, seeds, parseObject, resources, timestamp } from '../src/forms'
import { collectDownload } from '../src/download'

test('credentials remain in memory and disconnect aborts old namespace work', () => {
  connect('team-a', 'token-one')
  const old = options()
  expect(old.headers).toEqual({ Authorization: 'Bearer token-one' })
  connect('team-b', 'token-two')
  expect(old.signal!.aborted).toBe(true)
  expect(session.namespace).toBe('team-b')
  expect(options().headers).toEqual({ Authorization: 'Bearer token-two' })
  disconnect()
  expect(session.token).toBe('')
  expect(() => options()).toThrow('Connect')
})
test('readiness never accepts a previous generation', () => {
  const r = create(ResourceSchema, {
    generation: 2n,
    status: {
      phase: 'Ready',
      observedGeneration: 1,
      conditions: [{ type: 'Ready', status: 'True', observedGeneration: 1 }],
    },
  })
  expect(ready(r)).toBe(false)
  expect(phase(r)).toBe('Reconciling')
  r.status!.observedGeneration = 2
  expect(ready(r)).toBe(false)
  r.status!.conditions = [{ type: 'Ready', status: 'True', observedGeneration: 2 }]
  expect(ready(r)).toBe(true)
})
test('form input preserves repeated fanout and exact seeds and rejects unsafe JSON', () => {
  expect(integers('16, 16', 'Fanout')).toEqual([16, 16])
  expect(seeds('18446744073709551615')).toEqual(['18446744073709551615'])
  expect(() => seeds('18446744073709551616')).toThrow()
  expect(() => seeds('42, 42')).toThrow()
  expect(() => parseObject('{"n":9007199254740993}')).toThrow()
  expect(() => resources('{"requests":{"cpu":1}}')).toThrow()
  expect(() => timestamp('tomorrow', 'Date')).toThrow()
})
test('preview displays null, empty list, int64 and nanosecond ticks without coercion', () => {
  expect(previewValue(create(PreviewValueSchema, { text: '9223372036854775807' }), 'int64')).toBe(
    '9223372036854775807',
  )
  expect(
    previewValue(create(PreviewValueSchema, { text: '1767225600000000001' }), 'timestamp_ns_utc'),
  ).toBe('1767225600000000001')
  expect(previewValue(create(PreviewValueSchema, {}), 'list<int64>')).toBe('[]')
  expect(previewValue(create(PreviewValueSchema, { isNull: true }), 'utf8')).toBe('null')
})
test('preview decodes typed prediction records without losing nested values or precision', () => {
  const scalar = (text: string) => create(PreviewValueSchema, { text })
  const nullValue = create(PreviewValueSchema, { isNull: true })
  const record = (...items: ReturnType<typeof scalar>[]) => create(PreviewValueSchema, { items })
  const list = (...items: ReturnType<typeof scalar>[]) => create(PreviewValueSchema, { items })
  const cases = [
    {
      type: 'list<struct<"label":utf8,"score":float32,"rank":uint32>>',
      value: list(record(scalar('silver'), scalar('0.75'), scalar('1'))),
      expected: [{ label: 'silver', score: '0.75', rank: '1' }],
    },
    {
      type: 'list<struct<"candidate_key":int64,"score":float32,"rank":uint32>>',
      value: list(record(scalar('9223372036854775807'), scalar('0.75'), scalar('1'))),
      expected: [{ candidate_key: '9223372036854775807', score: '0.75', rank: '1' }],
    },
    {
      type: 'list<struct<"horizon_index":uint32,"window_start":timestamp_ns_utc,"window_end":timestamp_ns_utc,"prediction":float64>>',
      value: list(
        record(
          scalar('0'),
          scalar('1767225600000000001'),
          scalar('1767225600000000002'),
          nullValue,
        ),
      ),
      expected: [
        {
          horizon_index: '0',
          window_start: '1767225600000000001',
          window_end: '1767225600000000002',
          prediction: null,
        },
      ],
    },
    {
      type: 'fixed_size_list<struct<"a\\\"b,c":utf8>,1>',
      value: list(record(scalar('quoted "value"'))),
      expected: [{ 'a"b,c': 'quoted "value"' }],
    },
  ]
  for (const item of cases)
    expect(JSON.parse(previewValue(item.value, item.type))).toEqual(item.expected)
  expect(previewValue(list(), 'list<struct<"label":utf8>>')).toBe('[]')
  expect(previewValue(nullValue, 'list<struct<"label":utf8>>')).toBe('null')
  expect(JSON.parse(previewValue(list(scalar('1'), nullValue), 'list<int64>'))).toEqual(['1', null])
  expect(JSON.parse(previewValue(list(record(scalar('x'))), 'future<struct>'))).toEqual([['x']])
})
test('download is saved only after full identity, byte sequence, size, and digest verification', async () => {
  const data = new TextEncoder().encode('parquet fixture')
  const digest =
    'sha256:' + Buffer.from(await crypto.subtle.digest('SHA-256', data)).toString('hex')
  const file = create(ArtifactFileSchema, { index: 0, sizeBytes: BigInt(data.length), digest })
  const chunk = create(DownloadArtifactFileResponseSchema, {
    file,
    manifestDigest: 'm',
    offset: 0n,
    data,
  })
  async function* stream(items: (typeof chunk)[]) {
    yield* items
  }
  expect(await collectDownload(stream([chunk]), file, 'm')).toEqual(data)
  await expect(collectDownload(stream([]), file, 'm')).rejects.toThrow('before the whole file')
  await expect(collectDownload(stream([{ ...chunk, offset: 1n }]), file, 'm')).rejects.toThrow(
    'identity or byte sequence',
  )
  await expect(
    collectDownload(stream([{ ...chunk, manifestDigest: 'other' }]), file, 'm'),
  ).rejects.toThrow()
  await expect(
    collectDownload(stream([{ ...chunk, data: new Uint8Array(data.length) }]), file, 'm'),
  ).rejects.toThrow('checksum')
  async function* interrupted() {
    yield chunk
    throw new Error('terminal error')
  }
  await expect(collectDownload(interrupted(), file, 'm')).rejects.toThrow('terminal error')
})

test('licensed capacity queue status follows current owner generation and distinguishes activation', () => {
  const r = create(ResourceSchema, {
    generation: 2n,
    status: {
      phase: 'Pending',
      observedGeneration: 2,
      conditions: [
        {
          type: 'Ready',
          status: 'False',
          observedGeneration: 2,
          reason: 'LicensePending',
          message: 'LicenseCapacityUnavailable: waiting for installation CPU/GPU allowance',
        },
      ],
    },
  })
  expect(phase(r)).toBe('Waiting for licensed capacity')
  expect(licenseAdmission(r)?.message).toContain('CPU/GPU')
  r.status!.conditions = [
    {
      type: 'Ready',
      status: 'False',
      observedGeneration: 2,
      reason: 'LicensePending',
      message: 'LicensePending: activate installation before licensed work',
    },
  ]
  expect(phase(r)).toBe('Waiting for license')
  r.status!.conditions = [
    {
      type: 'Ready',
      status: 'False',
      observedGeneration: 1,
      reason: 'LicensePending',
      message: 'LicenseCapacityUnavailable: old reservation',
    },
  ]
  expect(licenseAdmission(r)).toBeUndefined()
  r.status!.observedGeneration = 1
  expect(phase(r)).toBe('Reconciling')
})
