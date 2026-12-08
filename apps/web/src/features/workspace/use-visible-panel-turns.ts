import { requestErrorMessage } from "../../shared/lib/request-error-message"
import {
  useCallback,
  useRef,
  useState,
  useSyncExternalStore,
  type Dispatch,
  type SetStateAction,
} from "react"
import { fetchNodeTurns, type ConversationNode, type ExplorationData } from "../../shared/lib/api"

const unchanged = () => 0

export function useVisiblePanelTurns(
  explorationId: string,
  nodes: ConversationNode[],
  visibleIds: string[],
  token: string | null,
  share: string | null,
  setData: Dispatch<SetStateAction<ExplorationData>>,
) {
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [retry, setRetry] = useState(0)
  const requests = useRef(
    new Map<string, { controller: AbortController; pending: boolean; retry: number }>(),
  )
  const visibleKey = JSON.stringify(visibleIds)
  const missingKey = JSON.stringify(
    visibleIds.filter((id) => nodes.find((node) => node.id === id)?.turns_loaded === false),
  )

  // Requests belong to one set of credentials; changing them aborts every request.
  const subscribeCredentials = useCallback(() => {
    const owned = requests.current
    return () => {
      for (const request of owned.values()) request.controller.abort()
      owned.clear()
    }
  }, [explorationId, token, share])
  useSyncExternalStore(subscribeCredentials, unchanged)

  // Each visible/missing set reconciles requests: hidden panels abort, missing panels load.
  const subscribePanels = useCallback(() => {
    const visible = new Set<string>(JSON.parse(visibleKey))
    const owned = requests.current
    for (const [id, request] of owned) {
      if (!visible.has(id)) {
        request.controller.abort()
        owned.delete(id)
      }
    }
    for (const id of JSON.parse(missingKey) as string[]) {
      // Keep settled attempts until retry or departure; sibling completion must not retry them.
      const previous = owned.get(id)
      if (previous && (previous.pending || previous.retry === retry)) continue
      const controller = new AbortController()
      const request = { controller, pending: true, retry }
      owned.set(id, request)
      setErrors((current) => {
        const next = { ...current }
        delete next[id]
        return next
      })
      void fetchNodeTurns(explorationId, id, token, share, controller.signal)
        .then((turns) => {
          if (controller.signal.aborted) return
          setData((current) => ({
            ...current,
            nodes: current.nodes.map((node) =>
              node.id === id && node.turns_loaded === false
                ? { ...node, turns, turn_count: turns.length, turns_loaded: true }
                : node,
            ),
          }))
        })
        .catch((error: unknown) => {
          if (!controller.signal.aborted)
            setErrors((current) => ({ ...current, [id]: requestErrorMessage(error) }))
        })
        .finally(() => {
          request.pending = false
        })
    }
    return () => {}
  }, [visibleKey, missingKey, explorationId, token, share, retry, setData])
  useSyncExternalStore(subscribePanels, unchanged)

  const retryPanels = useCallback(() => setRetry((value) => value + 1), [])
  return { errors, retry: retryPanels }
}
