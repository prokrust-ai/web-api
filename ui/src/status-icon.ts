import type { UiIconName } from './components/UiIcon.vue'

const states: Record<string, UiIconName> = {
  primarykey: 'key',
  relationship: 'link',
  eventtime: 'clock',
  endtime: 'endTime',
  feature: 'feature',
  ignored: 'blocked',
  reusedinput: 'link',
  originaldefinitionmissing: 'warning',
  definitionpinunavailable: 'unknown',
  matchescurrentdefinitioncontent: 'ready',
  earlierordifferentdefinitioncontent: 'clock',
  ready: 'ready',
  succeeded: 'ready',
  completed: 'ready',
  active: 'ready',
  enabled: 'ready',
  observed: 'ready',
  saved: 'ready',
  savedgraph: 'ready',
  recovered: 'ready',
  running: 'running',
  recording: 'running',
  live: 'running',
  pending: 'clock',
  queued: 'clock',
  planned: 'clock',
  waitingfordependencies: 'waiting',
  waitingforcapacity: 'waiting',
  waitingforproducercapacity: 'waiting',
  awaitingpublication: 'waiting',
  waitingfordata: 'waiting',
  reservationheld: 'waiting',
  needsreview: 'warning',
  notready: 'warning',
  missing: 'warning',
  expired: 'warning',
  partialhistory: 'warning',
  savedwithgaps: 'warning',
  failed: 'failed',
  corrupt: 'failed',
  error: 'failed',
  unavailable: 'failed',
  blocked: 'blocked',
  cancelled: 'blocked',
  disabled: 'blocked',
  providerdisabled: 'blocked',
  skipped: 'minus',
  cancelling: 'blocked',
  preparing: 'refresh',
  validating: 'refresh',
  verifying: 'refresh',
  provisioning: 'refresh',
  resolving: 'refresh',
  forbidden: 'blocked',
  notrecorded: 'blocked',
  unsupported: 'blocked',
  paused: 'pause',
  deleting: 'trash',
  retrying: 'refresh',
  reconciling: 'refresh',
  updating: 'refresh',
  unsaveddraft: 'draft',
  newgraphdraft: 'draft',
}

export function statusIcon(value: string, severity?: string): UiIconName {
  const key = value.toLowerCase().replace(/[^a-z0-9]/g, '')
  if (Object.hasOwn(states, key)) return states[key]!
  if (key.startsWith('unknown')) return 'unknown'
  if (severity === 'danger' || severity === 'error') return 'failed'
  if (severity === 'warn') return 'warning'
  if (severity === 'success') return 'ready'
  if (severity === 'info') return 'refresh'
  return 'unknown'
}
