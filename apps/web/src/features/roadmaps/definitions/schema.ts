export interface RoadmapTopic {
  id: string
  title: string
  objective: string
  description: string
}
export interface RoadmapSection {
  id: string
  title: string
  objective: string
  guidance: string
  practice: string
  topics: RoadmapTopic[]
}
export interface Roadmap {
  id: string
  /** Independent of public name/URL so a rename can preserve existing progress. */
  progressId: string
  version: number
  kind: "project" | "knowledge"
  title: string
  description: string
  sections: RoadmapSection[]
}
export type TopicSeed = readonly [
  key: string,
  title: string,
  objective: string,
  description: string,
]
export function section(
  id: string,
  title: string,
  objective: string,
  guidance: string,
  practice: string,
  topics: TopicSeed[],
): RoadmapSection {
  return {
    id,
    title,
    objective,
    guidance,
    practice,
    topics: topics.map(([key, title, objective, description]) => ({
      id: `${id}/${key}`,
      title,
      objective,
      description,
    })),
  }
}

function requireText(value: string, field: string) {
  if (typeof value !== "string" || !value.trim())
    throw new Error(`Roadmap ${field} must not be empty.`)
}
function requireId(value: string, field: string) {
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(value))
    throw new Error(`Roadmap ${field} must be a stable lowercase ID.`)
}

/** Validate authored definitions, not model output. Runs once when a definition is imported. */
export function defineRoadmap(roadmap: Roadmap): Roadmap {
  requireId(roadmap.id, "id")
  requireId(roadmap.progressId, "progressId")
  if (!Number.isSafeInteger(roadmap.version) || roadmap.version < 1)
    throw new Error("Roadmap version must be a positive integer.")
  if (roadmap.kind !== "project" && roadmap.kind !== "knowledge")
    throw new Error("Roadmap kind must be project or knowledge.")
  requireText(roadmap.title, "title")
  requireText(roadmap.description, "description")
  if (!roadmap.sections.length) throw new Error("Roadmap must contain a section.")
  const sections = new Set<string>()
  const topics = new Set<string>()
  for (const section of roadmap.sections) {
    requireId(section.id, "section id")
    if (sections.has(section.id)) throw new Error(`Duplicate roadmap section ID: ${section.id}`)
    sections.add(section.id)
    requireText(section.title, "section title")
    requireText(section.objective, "section objective")
    requireText(section.guidance, "section guidance")
    if (roadmap.kind === "project") requireText(section.practice, "section practice")
    if (!section.topics.length)
      throw new Error(`Roadmap section ${section.id} must contain a topic.`)
    for (const topic of section.topics) {
      const [parent, key, extra] = topic.id.split("/")
      if (parent !== section.id || !key || extra !== undefined)
        throw new Error(`Topic ID must belong to its section: ${topic.id}`)
      requireId(key, "topic key")
      if (topics.has(topic.id)) throw new Error(`Duplicate roadmap topic ID: ${topic.id}`)
      topics.add(topic.id)
      requireText(topic.title, "topic title")
      requireText(topic.objective, "topic objective")
      requireText(topic.description, "topic description")
      const descriptionWords = topic.description.trim().split(/\s+/).length
      if (descriptionWords < 4 || descriptionWords > 5)
        throw new Error(`Roadmap topic description must contain 4–5 words: ${topic.id}`)
    }
  }
  return roadmap
}

export function defineCatalog(roadmaps: Roadmap[]): readonly Roadmap[] {
  const ids = new Set<string>()
  const namespaces = new Set<string>()
  for (const roadmap of roadmaps) {
    defineRoadmap(roadmap)
    if (ids.has(roadmap.id)) throw new Error(`Duplicate roadmap ID: ${roadmap.id}`)
    const namespace = `${roadmap.progressId}:v${roadmap.version}`
    if (namespaces.has(namespace))
      throw new Error(`Duplicate roadmap progress namespace: ${namespace}`)
    ids.add(roadmap.id)
    namespaces.add(namespace)
  }
  return roadmaps
}
