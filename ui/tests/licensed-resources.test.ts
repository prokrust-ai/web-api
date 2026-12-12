import { describe, expect, test } from 'vitest'
import {
  cpuMillis,
  validateLicensedResources,
  validateResources,
  validateBuildResources,
} from '../src/forms'

describe('licensed CPU preflight', () => {
  test('requires an explicit limit without changing generic budgets', () => {
    const budget = { requests: { cpu: '1' }, limits: { memory: '4Gi' } }
    expect(validateResources(budget)).toBe(budget)
    expect(() => validateLicensedResources(budget)).toThrow('LicensedCpuLimitRequired')
  })
  test('compares exact millicpu, including optional and zero requests', () => {
    for (const limit of ['1', '1.000', '1000m']) {
      expect(
        validateLicensedResources({ requests: { cpu: '0' }, limits: { cpu: limit } }),
      ).toBeDefined()
      expect(validateLicensedResources({ requests: {}, limits: { cpu: limit } })).toBeDefined()
      expect(() =>
        validateLicensedResources({ requests: { cpu: '1001m' }, limits: { cpu: limit } }),
      ).toThrow('CpuRequestExceedsLimit')
    }
    expect(cpuMillis('18446744073709551615m')).toBe(18446744073709551615n)
  })
  test('rejects nonfinite, negative, imprecise and overflowing CPU values', () => {
    for (const invalid of [
      '',
      'NaN',
      'inf',
      '-1',
      '-1m',
      '0.0001',
      '1e3',
      '1Gi',
      '1.2.3',
      '18446744073709552',
      '18446744073709551616m',
    ]) {
      expect(cpuMillis(invalid)).toBeUndefined()
    }
    expect(() => validateLicensedResources({ requests: {}, limits: { cpu: '0' } })).toThrow(
      'InvalidCpuLimit',
    )
    expect(() =>
      validateLicensedResources({ requests: { cpu: '-1m' }, limits: { cpu: '1' } }),
    ).toThrow('InvalidCpuRequest')
  })
})

// Graph builds are not licensed executions; a CPU limit remains optional.
test('validates graph memory without promising fit or requiring a licensed CPU limit', () => {
  expect(() =>
    validateBuildResources({ requests: { cpu: '1', memory: '6Gi' }, limits: { memory: '8Gi' } }),
  ).not.toThrow()
  expect(() =>
    validateBuildResources({ requests: { memory: '9000M' }, limits: { memory: '8Gi' } }),
  ).toThrow('memory request must not exceed')
  expect(() => validateBuildResources({ requests: { memory: 'NaNGi' } })).toThrow(
    'memory resources',
  )
  expect(() =>
    validateBuildResources({ requests: { memory: '1e9' }, limits: { memory: '1Gi' } }),
  ).not.toThrow()
})
