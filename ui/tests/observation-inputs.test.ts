import { expect, test } from 'vitest'
import { anchorSource, requestContext } from '../src/observation-inputs'

test('only the selected observation source reaches the spec', () => {
  const form = {
    anchorMode: 'Schedule',
    step: '30d',
    eventTable: 'orders',
    entityRelation: 'orders-user_id-users',
  }
  expect(anchorSource(form)).toEqual({ step: '30d' })
  for (const step of ['0d', '1y', '1.5d', '4294967296h'])
    expect(() => anchorSource({ ...form, step })).toThrow()
  form.anchorMode = 'Event'
  expect(anchorSource(form)).toEqual({
    event: { table: 'orders', entityRelation: 'orders-user_id-users' },
  })
  expect(() => anchorSource({ ...form, entityRelation: 'orders__reverse' })).toThrow()
  expect(() => anchorSource({ ...form, eventTable: '' })).toThrow()
})

test('context stays disabled by default and limits cannot be bypassed by stale form state', () => {
  const settings = {
    enabled: false,
    tables: [{ alias: 'interactions', maxRows: 32 }],
    maxBytes: 65536,
    maxStalenessSeconds: 0,
    excludeContextCandidates: false,
  }
  expect(requestContext(settings)).toEqual({})
  settings.enabled = true
  expect(requestContext(settings)).toEqual({
    requestContext: { tables: settings.tables, maxBytes: 65536 },
  })
  for (const invalid of [
    { tables: [] },
    { tables: [...settings.tables, ...settings.tables] },
    { tables: [{ alias: 'invalid.alias', maxRows: 10 }] },
    { tables: [{ alias: 'events', maxRows: 1025 }] },
    { maxBytes: 0 },
    { maxBytes: 1048577 },
    { maxStalenessSeconds: 2592001 },
    { maxStalenessSeconds: 0.5 },
  ])
    expect(() => requestContext({ ...settings, ...invalid })).toThrow()
})
