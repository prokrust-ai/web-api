import type { JsonObject } from '@bufbuild/protobuf'
import { validName } from './forms'

export function namespaceParts(value: string | string[]): string[] {
  const parts = Array.isArray(value) ? value : value.split('/').map((s) => s.trim())
  if (!parts.length || parts.length > 32 || parts.some((s) => !s || /[\u0000-\u001f]/.test(s)))
    throw new Error('Enter a namespace with nonempty components separated by slashes.')
  return parts
}
export function lakehouseSource(
  format: string,
  mode: string,
  location: string,
  namespace: string | string[],
  table: string,
  catalog: string,
  selector: string,
  snapshot: string,
): JsonObject {
  if (!['Iceberg', 'Paimon'].includes(format)) throw new Error('Choose Iceberg or Paimon.')
  let source: JsonObject
  if (mode === 'RestCatalog') {
    validName(catalog)
    if (!table.trim()) throw new Error('Enter the catalog table name.')
    source = {
      type: mode,
      catalogRef: { name: catalog },
      namespace: namespaceParts(namespace),
      table,
    }
  } else {
    if (
      !/^(s3|gs):\/\/[^/]+\/.+/.test(location) ||
      /[?#@\\\u0000-\u001f]/.test(location) ||
      location.split('/').some((p) => p === '..' || p === '.')
    )
      throw new Error('Enter a full s3:// or gs:// location inside the storage connection.')
    if (format === 'Iceberg' && mode === 'MetadataFile')
      source = { type: mode, metadataLocation: location }
    else if (format === 'Paimon' && mode === 'Warehouse') {
      if (!table.trim()) throw new Error('Enter the warehouse table name.')
      source = { type: mode, warehouse: location, namespace: namespaceParts(namespace), table }
    } else throw new Error('Source mode is incompatible with the table format.')
  }
  let selection: JsonObject = { type: 'Current' }
  if (selector === 'SnapshotId') {
    if (!/^(0|[1-9][0-9]*)$/.test(snapshot) || BigInt(snapshot) > 18446744073709551615n)
      throw new Error('Snapshot ID must be an exact unsigned decimal string.')
    selection = { type: selector, id: snapshot }
  } else if (selector === 'Tag') {
    if (!snapshot.trim()) throw new Error('Enter a snapshot tag.')
    selection = { type: selector, name: snapshot }
  } else if (selector !== 'Current') throw new Error('Choose a supported snapshot selector.')
  return { format, source, selector: selection }
}
export function catalogSpec(
  endpoint: string,
  namespaces: string,
  secret: string,
  key: string,
  serviceAccount: string,
): JsonObject {
  const url = new URL(endpoint)
  if (
    url.protocol !== 'https:' ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    /[\\\s]/.test(endpoint)
  )
    throw new Error('Catalog endpoint must use HTTPS without credentials, query, or fragment.')
  const allowedNamespaces = namespaces
    .split('\n')
    .filter((s) => s.trim())
    .map(namespaceParts)
  if (!allowedNamespaces.length) throw new Error('Enter at least one allowed namespace.')
  if (serviceAccount) validName(serviceAccount)
  if (secret) {
    validName(secret)
    if (!key.trim() || !/^[A-Za-z0-9._-]+$/.test(key))
      throw new Error('Enter a valid token Secret key.')
  }
  return {
    endpoint,
    allowedNamespaces,
    auth: secret ? { type: 'BearerSecret', secretRef: { name: secret, key } } : { type: 'None' },
    ...(serviceAccount ? { serviceAccountName: serviceAccount } : {}),
  }
}

export function catalogNamespaceEntries(
  entries: string[],
  allowed: string[][],
): { label: string; value: string }[] {
  return entries.map((entry) => {
    const parsed: unknown = JSON.parse(entry)
    if (
      !Array.isArray(parsed) ||
      !parsed.length ||
      parsed.some((v) => typeof v !== 'string') ||
      !allowed.some((parts) => JSON.stringify(parts) === JSON.stringify(parsed))
    )
      throw new Error('Catalog returned a namespace outside the connection scope.')
    return { label: parsed.join('/'), value: JSON.stringify(parsed) }
  })
}
