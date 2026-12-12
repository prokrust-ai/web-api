import { expect, test } from 'vitest'
import { statusIcon } from '../src/status-icon'

test('activity states remain distinct without color', () => {
  const states = [
    'Running',
    'Waiting for dependencies',
    'Ready',
    'Needs review',
    'Failed',
    'Blocked',
    'Pending',
    'Retrying',
  ]
  expect(new Set(states.map((state) => statusIcon(state))).size).toBe(states.length)
  expect(statusIcon('WaitingForDependencies')).toBe(statusIcon('Waiting for dependencies'))
})
test('unknown states have a safe fallback', () => {
  expect(statusIcon('Unknown (last known: Active)', 'warn')).toBe('unknown')
  expect(statusIcon('constructor')).toBe('unknown')
  expect(statusIcon('Read failed', 'danger')).toBe('failed')
})
