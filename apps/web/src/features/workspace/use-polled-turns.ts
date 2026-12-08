import { useCallback, useSyncExternalStore, type Dispatch, type SetStateAction } from "react"
import { fetchTurn, type ExplorationData, type Turn } from "../../shared/lib/api"

const unchanged = () => 0

/** Failed polls retain saved turns; rejected merges preserve workspace state identity. */
export function usePolledTurns(
  key: string,
  explorationId: string,
  token: string | null,
  share: string | null,
  setData: Dispatch<SetStateAction<ExplorationData>>,
  timeoutMs: number | null,
  merge: (old: Turn, fresh: Turn, nodeId: string) => Turn,
) {
  // Each set of polled turns is one subscription to saved state; it stops when the set changes.
  const subscribe = useCallback(() => {
    if (key === "[]") return () => {}
    const pending = JSON.parse(key) as { node: string; turn: string }[]
    const controller = new AbortController()
    let busy = false
    const deadline = timeoutMs === null ? Infinity : Date.now() + timeoutMs
    const timer = window.setInterval(() => {
      if (Date.now() >= deadline) {
        window.clearInterval(timer)
        return
      }
      if (busy || document.hidden || (!token && !share)) return
      busy = true
      void Promise.all(
        pending.map(async ({ node, turn }) => {
          try {
            const fresh = await fetchTurn(
              explorationId,
              node,
              turn,
              token,
              share,
              controller.signal,
            )
            if (controller.signal.aborted) return
            setData((current) => {
              const panel = current.nodes.find((candidate) => candidate.id === node)
              const old = panel?.turns.find((candidate) => candidate.id === turn)
              if (!panel || !old) return current
              const next = merge(old, fresh, node)
              if (next === old) return current
              return {
                ...current,
                nodes: current.nodes.map((candidate) =>
                  candidate === panel
                    ? {
                        ...panel,
                        turns: panel.turns.map((candidate) =>
                          candidate === old ? next : candidate,
                        ),
                      }
                    : candidate,
                ),
              }
            })
          } catch {
            /* Never replace or hide a saved answer because polling failed. */
          }
        }),
      ).finally(() => {
        busy = false
      })
    }, 2500)
    return () => {
      controller.abort()
      window.clearInterval(timer)
    }
  }, [key, explorationId, token, share, setData, timeoutMs, merge])
  useSyncExternalStore(subscribe, unchanged)
}
