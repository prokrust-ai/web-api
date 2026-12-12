import type { JsonObject } from '@bufbuild/protobuf'
import type {
  ConnectionType,
  ConnectorProvider,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import type { Schema } from './config-schemas'

export function decodeJson<T>(bytes: Uint8Array): T {
  return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as T
}

export const jsonBytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value))

export function base64(bytes: Uint8Array): string {
  let binary = ''
  for (let start = 0; start < bytes.length; start += 8192)
    binary += String.fromCharCode(...bytes.subarray(start, start + 8192))
  return btoa(binary)
}

export const unbase64 = (value: string) => Uint8Array.from(atob(value), (c) => c.charCodeAt(0))

export const typeKey = (type: Pick<ConnectionType, 'apiVersion' | 'kind'>) =>
  `${type.apiVersion} ${type.kind}`

export function installedKinds(providers: ConnectorProvider[]) {
  return providers.flatMap((provider) =>
    provider.connections.flatMap((form) => {
      if (!form.type) return []
      return [
        {
          provider,
          form,
          key: typeKey(form.type),
          label: `${form.displayName || form.type.kind} · ${provider.displayName || provider.id}`,
        },
      ]
    }),
  )
}

export function simpleForm(schema: Schema): boolean {
  if (schema.$ref || schema.oneOf || Array.isArray(schema.type)) return false
  if (schema.items && !simpleForm(schema.items)) return false
  if (schema.type === 'object' && schema.additionalProperties !== false) return false
  return Object.values(schema.properties || {}).every(simpleForm)
}

export function parseObject(text: string): JsonObject {
  const value: unknown = JSON.parse(text)
  if (!value || typeof value !== 'object' || Array.isArray(value))
    throw new Error('Enter a JSON object.')
  return value as JsonObject
}

export type SourceEntry = {
  displayName?: string
  category?: string
  selector?: { schemaVersion: string; canonicalJson: string }
  selectable?: boolean
  canBrowseChildren?: boolean
}

export function canOpenSource(entry: SourceEntry): boolean {
  return !!entry.selector && (entry.canBrowseChildren ?? !entry.selectable)
}
