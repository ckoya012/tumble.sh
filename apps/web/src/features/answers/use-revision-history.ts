import { useCallback, useMemo, useState, useSyncExternalStore } from "react"
import { fetchHistory, type Turn } from "../../shared/lib/api"

type HistoryResult = { key: string; turns: Turn[]; error: boolean }
const noTurns: Turn[] = []

export function useRevisionHistory({
  explorationId,
  nodeId,
  token,
  share,
  revisionKey,
  enabled,
}: {
  explorationId: string
  nodeId: string
  token: string | null
  share: string | null
  revisionKey: string
  enabled: boolean
}) {
  const [retry, setRetry] = useState(0)
  const key = JSON.stringify([explorationId, nodeId, token, share, revisionKey, retry])
  const [store] = useState<{ result: HistoryResult | null }>(() => ({ result: null }))
  // Each key is one history request: subscribing starts it, unsubscribing aborts it.
  const subscribe = useCallback(
    (notify: () => void) => {
      if (!enabled) return () => {}
      const controller = new AbortController()
      const settle = (result: HistoryResult) => {
        if (!controller.signal.aborted) {
          store.result = result
          notify()
        }
      }
      void fetchHistory(explorationId, nodeId, token, share, controller.signal)
        .then((turns) => {
          if (controller.signal.aborted) return
          if (!Array.isArray(turns)) throw new Error("Invalid history response")
          settle({ key, turns, error: false })
        })
        .catch(() => settle({ key, turns: [], error: true }))
      return () => controller.abort()
    },
    [store, enabled, explorationId, nodeId, token, share, key],
  )
  const result = useSyncExternalStore(subscribe, () => store.result)
  const retryHistory = useCallback(() => setRetry((value) => value + 1), [])
  const settled = enabled && result?.key === key ? result : null
  return useMemo(
    () => ({
      turns: settled?.turns ?? noTurns,
      loading: enabled && !settled,
      error: settled?.error ?? false,
      retry: retryHistory,
    }),
    [settled, enabled, retryHistory],
  )
}
