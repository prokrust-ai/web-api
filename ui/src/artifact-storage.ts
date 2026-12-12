import type { JsonObject } from '@bufbuild/protobuf'
import { field, text } from './resources'

export const keyLayouts = {
  aws: {
    accessKeyIdKey: 'AWS_ACCESS_KEY_ID',
    secretAccessKeyKey: 'AWS_SECRET_ACCESS_KEY',
    sessionTokenKey: 'AWS_SESSION_TOKEN',
  },
  camel: {
    accessKeyIdKey: 'accessKeyId',
    secretAccessKeyKey: 'secretAccessKey',
    sessionTokenKey: 'sessionToken',
  },
}
export function secretAuth(
  name = '',
  layout: keyof typeof keyLayouts = 'aws',
  includeToken = false,
): JsonObject {
  const { accessKeyIdKey, secretAccessKeyKey, sessionTokenKey } = keyLayouts[layout]
  return {
    type: 'Secret',
    secretRef: {
      name,
      accessKeyIdKey,
      secretAccessKeyKey,
      ...(includeToken && { sessionTokenKey }),
    },
  }
}

export function storageAuthComplete(backend: 'S3' | 'GCS', config: JsonObject) {
  const present = (path: string) => !!text(field(config, path)).trim()
  if (backend === 'GCS') {
    return (
      !field(config, 'auth.federation') ||
      ['audience', 'configKey', 'configMapRef.name'].every((key) =>
        present('auth.federation.' + key),
      )
    )
  }
  if (field(config, 'auth.type') === 'Secret') return present('auth.secretRef.name')
  return (
    field(config, 'auth.type') === 'WorkloadIdentity' &&
    ['IRSA', 'EKSPodIdentity'].includes(text(field(config, 'auth.workloadIdentity.provider'))) &&
    present('auth.workloadIdentity.roleArn') &&
    present('serviceAccountName')
  )
}
