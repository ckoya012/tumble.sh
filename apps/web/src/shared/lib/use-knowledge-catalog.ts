import { useSyncExternalStore } from "react"
import {
  knowledgeCatalogSnapshot,
  subscribeKnowledgeCatalog,
  type KnowledgeBaseOption,
} from "./knowledge-catalog"

export function useKnowledgeCatalog(): readonly KnowledgeBaseOption[] {
  return useSyncExternalStore(
    subscribeKnowledgeCatalog,
    knowledgeCatalogSnapshot,
    knowledgeCatalogSnapshot,
  )
}
