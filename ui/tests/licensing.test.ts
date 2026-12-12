import { expect, test } from 'vitest'
import { create, fromJson } from '@bufbuild/protobuf'
import {
  LicenseCapacitySchema,
  LicenseReportState,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/licensing_pb'
import { capacityText, cpuCores, timestampText, stateText } from '../src/licensing'

test('license capacities preserve exact uint64 values and distinguish unknown from zero', () => {
  expect(cpuCores(9007199254740991n)).toBe('9007199254740.991')
  expect(cpuCores(18446744073709551615n)).toBe('18446744073709551.615')
  expect(cpuCores(1010n)).toBe('1.01')
  expect(cpuCores(1n)).toBe('0.001')
  expect(capacityText(create(LicenseCapacitySchema))).toBe('0 CPU · 0 GPU')
  expect(capacityText()).toBe('Unknown')
  const decoded = fromJson(LicenseCapacitySchema, { cpuMillis: '9007199254740991', gpus: 8 })
  expect(capacityText(decoded)).toBe('9007199254740.991 CPU · 8 GPU')
  expect(timestampText(18446744073709551615n)).toBe('Unknown')
  expect(stateText(LicenseReportState.PENDING)).toBe('Awaiting activation')
})
