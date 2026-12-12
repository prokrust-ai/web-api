export function utcCalendarValue(value: string): string {
  if (!value) return ''
  const match = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2})(?::(\d{2})(\.\d{1,3})?)?$/.exec(value)
  if (!match) throw new Error('Choose a complete UTC date and time.')
  const expanded = match[1] + ':' + (match[2] || '00') + (match[3] || '') + 'Z'
  const time = new Date(expanded)
  if (!Number.isFinite(time.getTime()) || time.toISOString().slice(0, 19) !== expanded.slice(0, 19))
    throw new Error('Choose a valid UTC calendar date and time.')
  return time.toISOString()
}
function coverageTimestamp(value: string, label: string): string {
  const match = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z$/.exec(value)
  if (match) {
    const seconds = match[1]!
    const time = new Date(seconds + 'Z')
    if (Number.isFinite(time.getTime()) && time.toISOString().slice(0, 19) === seconds) {
      const fraction = (match[2] || '').replace(/0+$/, '')
      return seconds + (fraction ? '.' + fraction : '') + 'Z'
    }
  }
  throw new Error(`Choose a valid ${label} time in UTC.`)
}

export function coverageRange(from: string, through: string) {
  const completeThrough = coverageTimestamp(through, 'Complete through')
  const completeFrom = from ? coverageTimestamp(from, 'Complete from') : null
  // Removing Z makes earlier whole seconds sort before their fractional instants.
  if (completeFrom && completeFrom.slice(0, -1) >= completeThrough.slice(0, -1))
    throw new Error('Complete from must precede Complete through.')
  return { completeFrom, completeThrough }
}
