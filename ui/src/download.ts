import type {
  ArtifactFile,
  DownloadArtifactFileResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
export async function collectDownload(
  stream: AsyncIterable<DownloadArtifactFileResponse>,
  file: ArtifactFile,
  manifest: string,
): Promise<Uint8Array<ArrayBuffer>> {
  if (file.sizeBytes > 16n * 1024n * 1024n)
    throw new Error('This file exceeds the 16 MiB download limit.')
  const bytes = new Uint8Array(Number(file.sizeBytes))
  let offset = 0
  for await (const chunk of stream) {
    if (
      chunk.manifestDigest !== manifest ||
      chunk.file?.digest !== file.digest ||
      chunk.file.index !== file.index ||
      chunk.file.sizeBytes !== file.sizeBytes ||
      chunk.offset !== BigInt(offset) ||
      offset + chunk.data.length > bytes.length
    )
      throw new Error('Download identity or byte sequence changed. Nothing was saved.')
    bytes.set(chunk.data, offset)
    offset += chunk.data.length
  }
  if (offset !== bytes.length)
    throw new Error('Download ended before the whole file arrived. Nothing was saved.')
  const digest =
    'sha256:' +
    [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))]
      .map((b) => b.toString(16).padStart(2, '0'))
      .join('')
  if (digest !== file.digest)
    throw new Error('Downloaded file checksum does not match. Nothing was saved.')
  return bytes
}
