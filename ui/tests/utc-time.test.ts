import { describe, expect, test } from 'vitest'
import { utcCalendarValue, coverageRange } from '../src/utc-time'
describe('explicit UTC calendar controls', () => {
  test('serializes UTC regardless of local timezone and fills optional seconds', () => {
    expect(utcCalendarValue('2026-10-21T18:53')).toBe('2026-10-21T18:53:00.000Z')
    expect(utcCalendarValue('2026-10-21T18:53:12.125')).toBe('2026-10-21T18:53:12.125Z')
    expect(utcCalendarValue('')).toBe('')
  })
  test('rejects impossible dates and incomplete input', () => {
    for (const value of ['2026-02-30T12:00', '2026-10-21', '2026-10-21T25:00', '2026-10-21T18:00Z'])
      expect(() => utcCalendarValue(value)).toThrow()
  })
  test('requires canonical UTC and orders chronologically', () => {
    expect(coverageRange('', '2026-10-21T18:00:00.000Z')).toEqual({
      completeFrom: null,
      completeThrough: '2026-10-21T18:00:00Z',
    })
    expect(() => coverageRange('2026-10-21T18:00:00.000Z', '2026-10-21T18:00:00Z')).toThrow(
      'must precede',
    )
    expect(
      coverageRange('2026-11-01T00:00:00.120000000Z', '2026-11-01T00:00:00.120000001Z'),
    ).toEqual({
      completeFrom: '2026-11-01T00:00:00.12Z',
      completeThrough: '2026-11-01T00:00:00.120000001Z',
    })
    expect(() => coverageRange('2026-02-30T00:00:00Z', '2026-11-01T00:00:00Z')).toThrow(
      'Complete from',
    )
    expect(() => coverageRange('', '2026-10-21')).toThrow('UTC')
    expect(() => coverageRange('', '2026-10-21T18:00:00+02:00')).toThrow('UTC')
  })
})
