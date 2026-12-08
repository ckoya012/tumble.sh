import { systemDesignRoadmap } from "./system-design"
import { devopsRoadmap } from "./devops"
import { projectRoadmap } from "./end-to-end-project"
import { defineCatalog, type Roadmap, type RoadmapTopic } from "./schema"

export const roadmapCatalog = defineCatalog([projectRoadmap, devopsRoadmap, systemDesignRoadmap])
export function getRoadmap(id: string) {
  return roadmapCatalog.find((roadmap) => roadmap.id === id)
}
export function roadmapPath(roadmap: Roadmap) {
  return `/roadmaps/${roadmap.id}`
}
export function roadmapTopics(roadmap: Roadmap) {
  return roadmap.sections.flatMap((section) => section.topics)
}
export function roadmapPrompt(roadmap: Roadmap, topic: RoadmapTopic) {
  return roadmap.kind === "knowledge"
    ? `Explain "${topic.title}".`
    : `Help me with "${topic.title}".`
}

// Fail clearly on an authored curriculum error instead of creating an unusable conversation.
for (const roadmap of roadmapCatalog)
  for (const section of roadmap.sections)
    for (const topic of section.topics) {
      if (roadmapPrompt(roadmap, topic).length > 500) {
        throw new Error(
          `Roadmap prompt exceeds the 500-character API limit: ${roadmap.id}/${topic.id}`,
        )
      }
    }
