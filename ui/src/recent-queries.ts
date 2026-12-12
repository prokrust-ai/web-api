import type { ListResourcesResponse } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { options, resourceApi, session } from './api'

const limit = 5
let pending: AbortController | undefined

// Reuse the Queries index's first page when available. The API owns ordering.
export async function refreshRecentQueries(firstPage?: ListResourcesResponse) {
  pending?.abort()
  const current = (pending = new AbortController())
  const { namespace, epoch } = session
  try {
    const page =
      firstPage ??
      (await resourceApi.PredictionQuery.list(
        { namespace, pageSize: limit },
        options(current.signal),
      ))
    if (current.signal.aborted || epoch !== session.epoch) return
    session.recentQueries = page.resources
      .slice(0, limit)
      .filter((query) => !query.deletionTimestamp && query.uid)
      .map(({ name, uid }) => ({ name, uid }))
  } catch {
    // Listing can be forbidden even when opening a known query is permitted.
    if (!current.signal.aborted && epoch === session.epoch) session.recentQueries = []
  }
}

export function forgetQuery(uid: string) {
  pending?.abort()
  session.recentQueries = session.recentQueries.filter((entry) => entry.uid !== uid)
}
