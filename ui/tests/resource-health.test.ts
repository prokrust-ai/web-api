import { describe, expect, test } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ResourceSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { healthSummary } from '../src/resource-health'
const resource = (status: Record<string, any>) =>
  create(ResourceSchema, { name: 'default', generation: 2n, status })
describe('readable current resource health', () => {
  test('deletion takes priority over stale generation and retains labelled diagnostic', () => {
    const value = resource({
      observedGeneration: 1,
      phase: 'Failed',
      failure: { code: 'CleanupBlocked', message: 'orphan removal denied' },
    })
    value.deletionTimestamp = '2026-10-30T12:00:00Z'
    const result = healthSummary(value)
    expect(result.label).toBe('Deleting')
    expect(result.severity).toBe('warn')
    expect(result.primary?.message).toContain('previous generation')
    expect(result.primary?.message).toContain('orphan removal denied')
  })
  test('successful setup resources show Ready instead of an empty diagnostic area', () => {
    const result = healthSummary(
      resource({
        observedGeneration: 2,
        conditions: [{ type: 'Ready', status: 'True', observedGeneration: 2 }],
      }),
    )
    expect(result.label).toBe('Ready')
    expect(result.severity).toBe('success')
  })
  test('old failures are not presented as current status', () => {
    const result = healthSummary(
      resource({
        observedGeneration: 1,
        phase: 'Failed',
        failure: { message: 'old failure' },
        conditions: [{ type: 'Ready', status: 'False', observedGeneration: 1 }],
      }),
    )
    expect(result.label).toBe('Reconciling')
    expect(result.primary).toBeUndefined()
  })
  test('deduplicates primary condition/failure and matching diagnostic', () => {
    const result = healthSummary(
      resource({
        observedGeneration: 2,
        phase: 'Degraded',
        failure: { code: 'Forbidden', message: 'ServiceAccount is unreadable' },
        conditions: [
          {
            type: 'Ready',
            status: 'False',
            observedGeneration: 2,
            message: 'ServiceAccount is unreadable',
          },
          {
            type: 'DependenciesReady',
            status: 'False',
            observedGeneration: 2,
            message: 'ServiceAccount is unreadable',
          },
        ],
        diagnostics: [{ message: 'ServiceAccount is unreadable' }],
      }),
    )
    expect(result.label).toBe('Failed')
    expect(result.primary?.message).toBe('ServiceAccount is unreadable')
    expect(result.diagnostics).toHaveLength(0)
  })
  test('keeps structured child diagnostics and history separate from the displayed phase', () => {
    const failure = {
      code: 'PodMutationRejected',
      message: 'Injected token mount does not match the approved identity.',
      stage: 'license startup',
      suggestedAction: 'Review the workload identity configuration.',
      retryable: false,
      relatedResource: { kind: 'TrainingRun', name: 'trial-1', uid: 'trial-uid' },
      details: { raw: 'must not render' },
    }
    const result = healthSummary(
      resource({
        observedGeneration: 2,
        phase: 'Running',
        failure,
        failureHistory: [{ code: 'ProviderUnavailable', message: 'Connection timed out.' }],
      }),
    )
    expect(result.label).toBe('Running')
    expect(result.failure).toMatchObject({
      code: failure.code,
      stage: failure.stage,
      suggestedAction: failure.suggestedAction,
      retryable: false,
      relatedResource: 'TrainingRun/trial-1',
    })
    expect(result.failure).not.toHaveProperty('details')
    expect(result.failureHistory).toMatchObject([{ code: 'ProviderUnavailable' }])
  })
})

test('shows intentional Ballista sleep and cold start without failure styling', () => {
  for (const phase of ['Idle', 'Starting', 'Draining']) {
    const value = resource({
      observedGeneration: 2,
      phase,
      capacity: { phase },
      conditions: [
        { type: 'Ready', status: 'False', observedGeneration: 2, message: 'Capacity transition' },
      ],
    })
    const health = healthSummary(value)
    expect(health.label).toBe(phase)
    expect(health.severity).toBe('info')
  }
})
