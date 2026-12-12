import { describe, expect, it } from 'vitest'
import { create } from '@bufbuild/protobuf'
import { ConnectorProviderSchema } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import {
  ResourceSchema,
  type Resource,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import {
  destinationReference,
  destinationTypes,
  verifyDestinationConnection,
} from '../src/prediction-destination'

const type = { apiVersion: 'aws.sources.prokrust.ai/v1beta1', kind: 'S3Connection' }
const selected = create(ResourceSchema, {
  namespace: 'team',
  name: 'export',
  uid: 'connection-uid',
  generation: 2n,
  spec: { bucket: 'results' },
  status: {
    configDigest: 'sha256:' + 'a'.repeat(64),
    observedGeneration: 2,
    conditions: ['RuntimeReady', 'AcceptingNewScans'].map((type) => ({
      type,
      status: 'True',
      observedGeneration: 2,
    })),
  },
})

describe('provider prediction destinations', () => {
  it('selects registered enabled provider identities without legacy aliases', () => {
    const providers = [
      create(ConnectorProviderSchema, { id: 's3', enabled: true, connections: [{ type }] }),
      create(ConnectorProviderSchema, { id: 'disabled', enabled: false, connections: [{ type }] }),
      create(ConnectorProviderSchema, {
        id: 'gcs',
        enabled: true,
        connections: [
          {
            type: {
              apiVersion: 'google.sources.prokrust.ai/v1beta1',
              kind: 'GCSConnection',
            },
          },
        ],
      }),
    ]
    expect(destinationTypes(providers, 'S3').map((item) => item.form.type?.apiVersion)).toEqual([
      type.apiVersion,
    ])
    expect(destinationTypes(providers, 'Working storage')).toEqual([])
    expect(destinationReference({ ...type, name: 'export' }, selected)).toEqual({
      ...type,
      name: 'export',
    })
  })
  it('requires a current Ready selection and rejects replacement or configuration changes', () => {
    expect(() => destinationReference(undefined, selected)).toThrow('Select a Ready')
    expect(() => destinationReference({ ...type, name: 'other' }, selected)).toThrow(
      'Select a Ready',
    )
    expect(() =>
      verifyDestinationConnection(
        selected,
        create(ResourceSchema, { ...selected, resourceVersion: 'new' }),
      ),
    ).not.toThrow()
    const changes: Partial<Resource>[] = [
      { uid: 'replacement' },
      { status: { ...selected.status, configDigest: 'sha256:' + 'b'.repeat(64) } },
      { generation: 3n },
      { spec: { bucket: 'other' } },
      { status: { observedGeneration: 2, conditions: [] } },
    ]
    for (const change of changes)
      expect(() =>
        verifyDestinationConnection(selected, create(ResourceSchema, { ...selected, ...change })),
      ).toThrow('changed or is not Ready')
  })
})
