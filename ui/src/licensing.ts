import {
  LicenseReportState,
  type LicenseCapacity,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/licensing_pb'

/** Exact millicore formatting, including values beyond JavaScript's safe integer range. */
export function cpuCores(millis: bigint): string {
  const whole = millis / 1000n
  const fraction = (millis % 1000n).toString().padStart(3, '0').replace(/0+$/, '')
  return fraction ? `${whole}.${fraction}` : whole.toString()
}
export function capacityText(capacity?: LicenseCapacity): string {
  return capacity ? `${cpuCores(capacity.cpuMillis)} CPU · ${capacity.gpus} GPU` : 'Unknown'
}
export function stateText(state: LicenseReportState): string {
  switch (state) {
    case LicenseReportState.ACTIVE:
      return 'Active'
    case LicenseReportState.EXPIRED:
      return 'Expired'
    case LicenseReportState.PENDING:
      return 'Awaiting activation'
    default:
      return 'Unavailable'
  }
}
export function timestampText(seconds: bigint): string {
  if (seconds <= 0n || seconds > 8640000000000n) return 'Unknown'
  return new Date(Number(seconds) * 1000).toLocaleString()
}
