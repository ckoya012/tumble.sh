import { useSyncExternalStore } from "react"
import { linkedRoadmapTopic, roadmapChangedEvent } from "./roadmap-storage"
import { readWriteToken } from "../../shared/lib/storage"

function subscribe(refresh: () => void) {
  window.addEventListener(roadmapChangedEvent, refresh)
  window.addEventListener("storage", refresh)
  return () => {
    window.removeEventListener(roadmapChangedEvent, refresh)
    window.removeEventListener("storage", refresh)
  }
}

/** Pass null for shared/read-only routes; never reveal private local learning context there. */
export function useRoadmapConversation(explorationId: string | null) {
  return useSyncExternalStore(
    subscribe,
    () =>
      Boolean(explorationId && readWriteToken(explorationId) && linkedRoadmapTopic(explorationId)),
    () => false,
  )
}
