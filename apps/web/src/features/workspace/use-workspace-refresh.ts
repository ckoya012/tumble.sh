import {
  useCallback,
  useEffectEvent,
  useSyncExternalStore,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from "react"
import { fetchExploration, fetchNodeTurns, type ExplorationData } from "../../shared/lib/api"
import { mutationKey } from "../../shared/lib/storage"

const unchanged = () => 0

/** Revalidate in place: never remount a workspace or replace locally owned work. */
export function useWorkspaceRefresh(
  data: ExplorationData,
  token: string | null,
  share: string | null,
  visibleIds: string[],
  controllers: MutableRefObject<Map<string, AbortController>>,
  setData: Dispatch<SetStateAction<ExplorationData>>,
  onError: (message: string) => void,
) {
  const explorationId = data.exploration.id
  // Refreshes run after awaits; they must read the newest workspace, not the one that started them.
  const latest = useEffectEvent(() => ({ data, visibleIds, onError }))
  const subscribe = useCallback(() => {
    let request: AbortController | null = null
    const refresh = async () => {
      request?.abort()
      const controller = new AbortController()
      request = controller
      const before = latest().data
      const beforeById = new Map(before.nodes.map((node) => [node.id, node]))
      const canRefresh = (id: string) =>
        !controllers.current.has(id) &&
        !beforeById.get(id)?.turns.some((turn) => turn.id.startsWith("pending-"))
      try {
        const metadata = await fetchExploration(
          before.exploration.id,
          token,
          share,
          controller.signal,
          true,
        )
        if (controller.signal.aborted) return
        const expectedById = new Map(beforeById)
        const { visibleIds } = latest()
        setData((current) => {
          const nodes: ExplorationData["nodes"] = metadata.nodes.map((node) => {
            const local = current.nodes.find((candidate) => candidate.id === node.id)
            if (local && (!canRefresh(node.id) || local !== beforeById.get(node.id))) {
              return {
                ...local,
                knowledge_base:
                  current.exploration !== before.exploration
                    ? local.knowledge_base
                    : node.knowledge_base,
              }
            }
            const visible = visibleIds.includes(node.id)
            const next = {
              ...node,
              turns: visible ? (local?.turns ?? []) : [],
              turns_loaded: visible && local?.turns_loaded === true,
            }
            expectedById.set(node.id, next)
            return next
          })
          for (const node of current.nodes) {
            if (!beforeById.has(node.id) && !nodes.some((fresh) => fresh.id === node.id))
              nodes.push(node)
          }
          return {
            ...metadata,
            exploration:
              current.exploration !== before.exploration
                ? current.exploration
                : metadata.exploration,
            nodes,
          }
        })
        await Promise.all(
          metadata.nodes
            .filter((node) => latest().visibleIds.includes(node.id) && canRefresh(node.id))
            .map(async (node) => {
              const turns = await fetchNodeTurns(
                before.exploration.id,
                node.id,
                token,
                share,
                controller.signal,
              )
              if (controller.signal.aborted) return
              setData((current) => ({
                ...current,
                nodes: current.nodes.map((local) =>
                  local.id === node.id && local === expectedById.get(node.id) && canRefresh(node.id)
                    ? { ...local, turns, turns_loaded: true, turn_count: turns.length }
                    : local,
                ),
              }))
            }),
        )
      } catch (error) {
        if (!controller.signal.aborted)
          latest().onError(
            `Could not refresh saved conversation. ${error instanceof Error ? error.message : "Try switching back to this tab again."}`,
          )
      }
    }
    const onFocus = () => {
      void refresh()
    }
    const onStorage = (event: StorageEvent) => {
      if (event.key === mutationKey(explorationId)) void refresh()
    }
    window.addEventListener("focus", onFocus)
    window.addEventListener("storage", onStorage)
    return () => {
      request?.abort()
      window.removeEventListener("focus", onFocus)
      window.removeEventListener("storage", onStorage)
    }
  }, [explorationId, token, share, controllers, setData])
  useSyncExternalStore(subscribe, unchanged)
}
