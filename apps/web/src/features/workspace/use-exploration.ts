import { freshExploration, forgetFreshExploration } from "./fresh-exploration"
import { useCallback, useRef, useState, useSyncExternalStore } from "react"
import { fetchExploration, type ExplorationData } from "../../shared/lib/api"

type Loadable =
  | { status: "loading"; data: null; error: null }
  | { status: "ready"; data: ExplorationData; error: null }
  | { status: "error"; data: null; error: string }

const loading: Loadable = { status: "loading", data: null, error: null }

export function useExploration(id: string, token: string | null, share: string | null): Loadable {
  const key = `${id}:${share ?? "private"}:${token ?? "anonymous"}`
  const [seed] = useState(() => ({ key, data: freshExploration(id, token, share) }))
  const seedValid = useRef(true)
  if (key !== seed.key) seedValid.current = false
  const [store] = useState<{ result: { key: string; value: Loadable } }>(() => ({
    result: { key, value: seed.data ? { status: "ready", data: seed.data, error: null } : loading },
  }))

  // Each capability key is one read: subscribing starts it, unsubscribing aborts it.
  const subscribe = useCallback(
    (notify: () => void) => {
      if (seedValid.current && seed.key === key && seed.data) {
        forgetFreshExploration(id)
        return () => {}
      }
      const controller = new AbortController()
      fetchExploration(id, token, share, controller.signal, true).then(
        (data) => {
          store.result = { key, value: { status: "ready", data, error: null } }
          notify()
        },
        (error: unknown) => {
          if (controller.signal.aborted) return
          store.result = {
            key,
            value: {
              status: "error",
              data: null,
              error:
                error instanceof Error ? error.message : "This expedition could not be opened.",
            },
          }
          notify()
        },
      )
      return () => controller.abort()
    },
    [store, id, key, share, token, seed],
  )
  const result = useSyncExternalStore(subscribe, () => store.result)

  return result.key === key ? result.value : loading
}
