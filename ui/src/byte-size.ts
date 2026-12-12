const multipliers = new Map<string, bigint>([
  ['', 1n],
  ['b', 1n],
  ['byte', 1n],
  ['bytes', 1n],
])
const units = [
  ['k', 'kilo', 'kibi'],
  ['m', 'mega', 'mebi'],
  ['g', 'giga', 'gibi'],
  ['t', 'tera', 'tebi'],
  ['p', 'peta', 'pebi'],
  ['e', 'exa', 'exbi'],
] as const
for (const [i, [symbol, decimal, binary]] of units.entries()) {
  const power = BigInt(i + 1)
  for (const unit of [symbol + 'b', decimal + 'byte', decimal + 'bytes'])
    multipliers.set(unit, 1000n ** power)
  for (const unit of [symbol + 'ib', binary + 'byte', binary + 'bytes'])
    multipliers.set(unit, 1024n ** power)
}

export function parseByteLimit(input: string, label: string): string {
  const match = /^(\d+)(?:\.(\d+))?\s*([a-z]*)$/i.exec(input.trim())
  const multiplier = match && multipliers.get(match[3]!.toLowerCase())
  if (!match || !multiplier)
    throw new Error(`Enter a size for ${label}, such as 300 MB, 1 gigabyte, or 64 MiB.`)
  const whole = match[1]!.replace(/^0+/, '')
  const fraction = (match[2] || '').replace(/0+$/, '')
  if (whole.length > 20)
    throw new Error(`${label} exceeds the maximum of 18446744073709551615 bytes.`)
  // Even an exbibyte (2^60) cannot represent a smaller decimal place in whole bytes.
  if (fraction.length > 60) throw new Error(`${label} must resolve to a whole number of bytes.`)
  const numerator = BigInt('0' + whole + fraction) * multiplier
  const scale = 10n ** BigInt(fraction.length)
  if (numerator % scale) throw new Error(`${label} must resolve to a whole number of bytes.`)
  const bytes = numerator / scale
  if (bytes === 0n) throw new Error(`${label} must be at least 1 byte.`)
  if (bytes > 18446744073709551615n)
    throw new Error(`${label} exceeds the maximum of 18446744073709551615 bytes.`)
  return bytes.toString()
}
