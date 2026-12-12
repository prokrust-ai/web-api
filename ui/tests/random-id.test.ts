import { describe, expect, it, vi } from 'vitest'
import { randomId } from '../src/random-id'
describe('workspace request identities', () => {
  it('uses the native secure-context UUID when available', () => {
    const randomUUID = vi.fn(() => '01234567-89ab-4cde-8fab-0123456789ab' as const)
    expect(randomId({ randomUUID, getRandomValues: crypto.getRandomValues.bind(crypto) })).toBe(
      '01234567-89ab-4cde-8fab-0123456789ab',
    )
    expect(randomUUID).toHaveBeenCalledOnce()
  })
  it('uses cryptographic randomness with v4/variant bits when randomUUID is unavailable', () => {
    let calls = 0
    const getRandomValues: Crypto['getRandomValues'] = (value) => {
      calls++
      new Uint8Array(value.buffer, value.byteOffset, value.byteLength).fill(255)
      return value
    }
    const id = randomId({ getRandomValues })
    expect(id).toBe('ffffffff-ffff-4fff-bfff-ffffffffffff')
    expect(calls).toBe(1)
    expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  })
})
