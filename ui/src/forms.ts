import type { JsonObject } from '@bufbuild/protobuf'
export function validName(name: string) {
  if (name.length > 63 || !/^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/.test(name))
    throw new Error(
      'Use a name of 1–63 lowercase letters, numbers, or hyphens, starting and ending with a letter or number.',
    )
}
export function parseJson(source: string): unknown {
  const value: unknown = JSON.parse(source)
  function validate(v: unknown): void {
    if (
      typeof v === 'number' &&
      (!Number.isFinite(v) || (Number.isInteger(v) && !Number.isSafeInteger(v)))
    )
      throw new Error('JSON numbers must be finite and integers must be exactly representable.')
    if (v && typeof v === 'object') Object.values(v).forEach(validate)
  }
  validate(value)
  return value
}
export function parseObject(source: string): JsonObject {
  const value = parseJson(source)
  if (!value || Array.isArray(value) || typeof value !== 'object')
    throw new Error('Expected a JSON object.')
  return value as JsonObject
}
export const defaultResources = JSON.stringify(
  { requests: { cpu: '1', memory: '4Gi' }, limits: { cpu: '1', memory: '4Gi' } },
  null,
  2,
)
export function defaultResourceBudget(): JsonObject {
  return { requests: { cpu: '1', memory: '4Gi' }, limits: { cpu: '1', memory: '4Gi' } }
}
export function resources(source: string) {
  return validateResources(parseObject(source))
}
export function validateResources(r: JsonObject): JsonObject {
  if (!r.requests || typeof r.requests !== 'object' || Array.isArray(r.requests))
    throw new Error('Resource requests are required.')
  for (const section of ['requests', 'limits']) {
    const map = r[section]
    if (map === undefined) continue
    if (
      !map ||
      typeof map !== 'object' ||
      Array.isArray(map) ||
      Object.values(map).some((v) => typeof v !== 'string' || !v.trim())
    )
      throw new Error('Resource quantities must be non-empty strings.')
  }
  return r
}
// Match the shared licensed-execution parser exactly; never round a CPU budget.
export function cpuMillis(value: string): bigint | undefined {
  let result: bigint
  if (/^\+?\d+m$/.test(value)) result = BigInt(value.slice(0, -1))
  else if (/^\d+(\.\d{0,3})?$/.test(value)) {
    const [whole, fraction = ''] = value.split('.')
    result = BigInt(whole!) * 1000n + BigInt(fraction.padEnd(3, '0'))
  } else return undefined
  return result <= 18446744073709551615n ? result : undefined
}
export function validateLicensedResources(r: JsonObject): JsonObject {
  validateResources(r)
  const limits = r.limits as JsonObject | undefined
  if (limits?.cpu === undefined)
    throw new Error(
      'LicensedCpuLimitRequired: Set an explicit CPU limit. CPU request and cpuWorkers are not limits.',
    )
  const limit = cpuMillis(String(limits.cpu))
  if (limit === undefined || limit === 0n)
    throw new Error('InvalidCpuLimit: CPU limit must be positive with at most millicpu precision.')
  const request = (r.requests as JsonObject).cpu
  if (request !== undefined) {
    const value = cpuMillis(String(request))
    if (value === undefined)
      throw new Error(
        'InvalidCpuRequest: CPU request must be nonnegative with at most millicpu precision.',
      )
    if (value > limit)
      throw new Error('CpuRequestExceedsLimit: CPU request must not exceed the CPU limit.')
  }
  return r
}
// Resource preflight checks syntax and request/limit ordering, not cluster capacity.
function memoryQuantity(value: string): [bigint, bigint] | undefined {
  const match = /^(\d+)(?:\.(\d*))?((?:[eE][+-]?\d+)|(?:[KMGTPE]i)|[numkKMGTPE])?$/.exec(value)
  if (!match) return undefined
  let numerator = BigInt(match[1]! + (match[2] || ''))
  let denominator = 10n ** BigInt((match[2] || '').length)
  const suffix = match[3] || ''
  if (suffix.endsWith('i')) numerator *= 1024n ** BigInt('KMGTPE'.indexOf(suffix[0]!) + 1)
  else {
    const powers: Record<string, number> = {
      n: -9,
      u: -6,
      m: -3,
      k: 3,
      K: 3,
      M: 6,
      G: 9,
      T: 12,
      P: 15,
      E: 18,
    }
    const power =
      suffix.startsWith('e') || /^E[+-]?\d/.test(suffix)
        ? Number(suffix.slice(1))
        : powers[suffix] || 0
    if (!Number.isSafeInteger(power) || Math.abs(power) > 100) return undefined
    if (power >= 0) numerator *= 10n ** BigInt(power)
    else denominator *= 10n ** BigInt(-power)
  }
  return [numerator, denominator]
}
export function validateBuildResources(r: JsonObject): JsonObject {
  validateResources(r)
  const requests = r.requests as JsonObject,
    limits = (r.limits || {}) as JsonObject
  for (const name of ['cpu', 'memory']) {
    const parse = (value: unknown): [bigint, bigint] | undefined => {
      if (typeof value !== 'string') return undefined
      if (name === 'memory') return memoryQuantity(value)
      const millis = cpuMillis(value)
      return millis === undefined ? undefined : [millis, 1n]
    }
    const request = requests[name] === undefined ? undefined : parse(requests[name])
    const limit = limits[name] === undefined ? undefined : parse(limits[name])
    if (
      (requests[name] !== undefined && !request) ||
      (limits[name] !== undefined && (!limit || limit[0] === 0n))
    )
      throw new Error(`${name} resources need valid nonnegative requests and positive limits.`)
    if (request && limit && request[0] * limit[1] > limit[0] * request[1])
      throw new Error(`${name} request must not exceed its limit.`)
  }
  return r
}
export function integers(source: string, label: string, min = 1, max = 1024): number[] {
  const pieces = source.split(',').map((s) => s.trim())
  if (
    !pieces.length ||
    pieces.some(
      (s) =>
        !/^\d+$/.test(s) || !Number.isSafeInteger(Number(s)) || Number(s) < min || Number(s) > max,
    )
  )
    throw new Error(`${label} must be comma-separated integers between ${min} and ${max}.`)
  return pieces.map(Number)
}
export function seeds(source: string): string[] {
  const result = source.split(',').map((s) => s.trim())
  if (
    !result.length ||
    result.length > 16 ||
    result.some((s) => !/^(0|[1-9][0-9]*)$/.test(s) || BigInt(s) > 18446744073709551615n) ||
    new Set(result).size !== result.length
  )
    throw new Error('Enter 1–16 unique unsigned 64-bit seeds, separated by commas.')
  return result
}
export function timestamp(value: string, label: string) {
  if (
    !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z$/.test(value) ||
    !Number.isFinite(Date.parse(value))
  )
    throw new Error(`${label} must be a UTC timestamp, such as 2026-01-01T00:00:00Z.`)
  return value
}
