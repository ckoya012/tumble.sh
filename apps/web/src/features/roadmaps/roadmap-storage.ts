import { roadmapCatalog, roadmapTopics, roadmapPrompt } from "./definitions/catalog"
import type { Roadmap } from "./definitions/schema"

interface TopicProgress {
  status: "started" | "completed"
  explorationId?: string
  nodeId?: string
}
export const roadmapChangedEvent = "tumble:roadmap-changed"
const fallback = new Map<string, TopicProgress>()
const topicIds = new Map(
  roadmapCatalog.map((roadmap) => [
    roadmap.id,
    new Set(roadmapTopics(roadmap).map((topic) => topic.id)),
  ]),
)
const progressKey = (roadmap: Roadmap, id: string) =>
  `tumble:roadmap:${roadmap.progressId}:v${roadmap.version}:${id}`
export function hasVolatileRoadmapProgress() {
  return fallback.size > 0
}

export function readTopicProgress(roadmap: Roadmap, id: string): TopicProgress | undefined {
  if (!topicIds.get(roadmap.id)?.has(id)) return
  const key = progressKey(roadmap, id)
  if (fallback.has(key)) return fallback.get(key)
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "null")
    if (!value || typeof value !== "object") return
    const row = value as Record<string, unknown>
    if (row.status !== "started" && row.status !== "completed") return
    const link =
      typeof row.explorationId === "string" &&
      row.explorationId.length > 0 &&
      typeof row.nodeId === "string" &&
      row.nodeId.length > 0
        ? { explorationId: row.explorationId, nodeId: row.nodeId }
        : {}
    return { status: row.status, ...link }
  } catch {
    return
  }
}

/** False means only this tab's memory retained the change. No capabilities are stored here. */
export function saveTopicProgress(roadmap: Roadmap, id: string, progress: TopicProgress): boolean {
  if (!topicIds.get(roadmap.id)?.has(id)) return false
  const key = progressKey(roadmap, id)
  let persisted = true
  try {
    localStorage.setItem(key, JSON.stringify(progress))
    fallback.delete(key)
  } catch {
    fallback.set(key, progress)
    persisted = false
  }
  window.dispatchEvent(new Event(roadmapChangedEvent))
  return persisted
}

export function linkedRoadmapTopic(explorationId: string) {
  for (const roadmap of roadmapCatalog)
    for (const section of roadmap.sections)
      for (const topic of section.topics) {
        if (readTopicProgress(roadmap, topic.id)?.explorationId === explorationId)
          return { roadmap, section, topic }
      }
}

/** Called only after the existing saved-chat removal flow succeeds. */
export function unlinkRoadmapExploration(explorationId: string) {
  for (const roadmap of roadmapCatalog)
    for (const topic of roadmapTopics(roadmap)) {
      const row = readTopicProgress(roadmap, topic.id)
      if (row?.explorationId === explorationId)
        saveTopicProgress(roadmap, topic.id, { status: row.status })
    }
}

/** Recover the right curriculum context for an owned empty root after reload. */
export function roadmapInitialPrompt(explorationId: string): string | undefined {
  const linked = linkedRoadmapTopic(explorationId)
  return linked ? roadmapPrompt(linked.roadmap, linked.topic) : undefined
}
