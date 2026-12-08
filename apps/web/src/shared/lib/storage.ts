import { unlinkRoadmapExploration } from "../../features/roadmaps/roadmap-storage"
export interface RecentExploration {
  explorationId: string
  nodeId: string
  title: string
  updatedAt: string
}

export const recentChangedEvent = "tumble:recent-changed"
const recentKey = "tumble:recent"
const sessionTokens = new Map<string, string>()
const tokenKey = (id: string) => `tumble:write:${id}`

export function readWriteToken(id: string): string | null {
  try {
    return sessionTokens.get(id) ?? window.localStorage.getItem(tokenKey(id))
  } catch {
    return sessionTokens.get(id) ?? null
  }
}

export function rememberToken(id: string, token: string) {
  sessionTokens.set(id, token)
  try {
    window.localStorage.setItem(tokenKey(id), token)
    sessionTokens.delete(id)
  } catch {
    // The current session continues even when storage is blocked.
  }
}

export function readRecent(): RecentExploration[] {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem(recentKey) ?? "[]")
    if (!Array.isArray(value)) return []
    return value.filter((item): item is RecentExploration => {
      if (!item || typeof item !== "object") return false
      const row = item as Record<string, unknown>
      return [row.explorationId, row.nodeId, row.title, row.updatedAt].every(
        (field) => typeof field === "string",
      )
    })
  } catch {
    return []
  }
}

export function rememberExploration(recent: Omit<RecentExploration, "updatedAt">) {
  try {
    const next = [
      { ...recent, updatedAt: new Date().toISOString() },
      ...readRecent().filter((item) => item.explorationId !== recent.explorationId),
    ].slice(0, 200)
    window.localStorage.setItem(recentKey, JSON.stringify(next))
  } catch {
    // Recent links are a convenience, not required for an active expedition.
  }
  window.dispatchEvent(new Event(recentChangedEvent))
}

/** Forget a successfully deleted conversation, or a local-only saved link. */
export function forgetExploration(id: string) {
  unlinkRoadmapExploration(id)
  sessionTokens.delete(id)
  try {
    window.localStorage.setItem(
      recentKey,
      JSON.stringify(readRecent().filter((item) => item.explorationId !== id)),
    )
    window.localStorage.removeItem(tokenKey(id))
  } catch {
    // Storage may be unavailable; the current UI still removes the saved link.
  }
  window.dispatchEvent(new Event(recentChangedEvent))
}

/** Cross-tab hints contain no capability or conversation data. Reads remain authoritative. */
export const mutationKey = (id: string) => `tumble:changed:${id}`
export function notifyExplorationChanged(id: string) {
  try {
    window.localStorage.setItem(mutationKey(id), crypto.randomUUID())
  } catch {
    /* Focus refresh still works when storage is unavailable. */
  }
}
export function isTokenStorageEvent(event: StorageEvent, id: string) {
  return event.key === null || event.key === tokenKey(id)
}
