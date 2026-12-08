import { useCallback, useSyncExternalStore } from "react"
import {
  isTokenStorageEvent,
  readRecent,
  readWriteToken,
  recentChangedEvent,
  rememberExploration,
  type RecentExploration,
} from "./storage"

// Storage parsing creates arrays; retain the snapshot identity until its content changes.
let recentSnapshot: RecentExploration[] = []
function recentSnapshotValue() {
  const next = readRecent()
  if (JSON.stringify(next) !== JSON.stringify(recentSnapshot)) recentSnapshot = next
  return recentSnapshot
}
const emptyRecent: RecentExploration[] = []
function subscribeRecent(notify: () => void) {
  window.addEventListener(recentChangedEvent, notify)
  window.addEventListener("storage", notify)
  return () => {
    window.removeEventListener(recentChangedEvent, notify)
    window.removeEventListener("storage", notify)
  }
}
export function useRecentExplorations() {
  return useSyncExternalStore(subscribeRecent, recentSnapshotValue, () => emptyRecent)
}

export function useOwnerToken(explorationId: string) {
  const subscribe = useCallback(
    (notify: () => void) => {
      const storage = (event: StorageEvent) => {
        if (isTokenStorageEvent(event, explorationId)) notify()
      }
      window.addEventListener("focus", notify)
      window.addEventListener("storage", storage)
      return () => {
        window.removeEventListener("focus", notify)
        window.removeEventListener("storage", storage)
      }
    },
    [explorationId],
  )
  return useSyncExternalStore(
    subscribe,
    () => readWriteToken(explorationId),
    () => null,
  )
}

const unchanged = () => 0
export function useRememberedExploration(
  explorationId: string,
  nodeId: string,
  title: string,
  writable: boolean,
) {
  // A visit is recorded when it commits, not when it renders.
  const subscribe = useCallback(() => {
    if (writable) rememberExploration({ explorationId, nodeId, title })
    return () => {}
  }, [explorationId, nodeId, title, writable])
  useSyncExternalStore(subscribe, unchanged)
}
