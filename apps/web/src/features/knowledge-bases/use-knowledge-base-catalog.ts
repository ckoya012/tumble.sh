import { useCallback, useSyncExternalStore } from "react"
import { fetchKnowledgeBases, type KnowledgeBaseOption } from "../../shared/lib/api"
import {
  knowledgeCatalogSnapshot,
  subscribeKnowledgeCatalog,
} from "../../shared/lib/knowledge-catalog"

export function useKnowledgeBaseCatalog(
  open: boolean,
  supplied?: KnowledgeBaseOption[],
): readonly KnowledgeBaseOption[] {
  const subscribe = useCallback(
    (notify: () => void) => {
      const unsubscribe = subscribeKnowledgeCatalog(notify)
      if (supplied || !open) return unsubscribe
      const controller = new AbortController()
      void fetchKnowledgeBases(controller.signal).catch(() => {
        /* Retain only previously fetched metadata when offline. */
      })
      return () => {
        controller.abort()
        unsubscribe()
      }
    },
    [supplied, open],
  )
  const catalog = useSyncExternalStore(
    subscribe,
    knowledgeCatalogSnapshot,
    knowledgeCatalogSnapshot,
  )
  return supplied ?? catalog
}
