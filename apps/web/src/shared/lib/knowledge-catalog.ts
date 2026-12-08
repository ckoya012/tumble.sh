// The server owns allowed knowledge bases. Browser snapshots contain public metadata only.
export interface KnowledgeBaseOption {
  readonly id: string
  readonly name: string
  readonly description: string
  readonly available: boolean
  readonly unavailable_reason?: string | null
}

let snapshot: readonly KnowledgeBaseOption[] = []
const listeners = new Set<() => void>()

// Invalid responses never replace the last successfully loaded catalog.
export function parsePublicKnowledgeCatalog(value: unknown): KnowledgeBaseOption[] {
  if (!Array.isArray(value) || value.length > 32)
    throw new Error("Invalid knowledge-base catalog response.")
  const ids = new Set<string>()
  return value.map((entry: unknown) => {
    if (
      typeof entry !== "object" ||
      entry === null ||
      !("id" in entry) ||
      typeof entry.id !== "string" ||
      !/^[a-z0-9_]{1,64}$/.test(entry.id) ||
      ids.has(entry.id) ||
      !("name" in entry) ||
      typeof entry.name !== "string" ||
      !entry.name.trim() ||
      entry.name.length > 120 ||
      !("description" in entry) ||
      typeof entry.description !== "string" ||
      !entry.description.trim() ||
      entry.description.length > 1000 ||
      !("available" in entry) ||
      typeof entry.available !== "boolean"
    )
      throw new Error("Invalid knowledge-base catalog response.")
    const reason = "unavailable_reason" in entry ? entry.unavailable_reason : null
    if (reason !== null && (typeof reason !== "string" || reason.length > 500))
      throw new Error("Invalid knowledge-base catalog response.")
    ids.add(entry.id)
    return {
      id: entry.id,
      name: entry.name,
      description: entry.description,
      available: entry.available,
      unavailable_reason: reason,
    }
  })
}

export function publishKnowledgeCatalog(options: readonly KnowledgeBaseOption[]): void {
  snapshot = Object.freeze(options.map((option) => Object.freeze({ ...option })))
  for (const listener of listeners) listener()
}

export function knowledgeCatalogSnapshot(): readonly KnowledgeBaseOption[] {
  return snapshot
}
export function subscribeKnowledgeCatalog(listener: () => void): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
export function knowledgeSourceName(id: string): string {
  return snapshot.find((source) => source.id === id)?.name ?? id
}
export function knowledgeSourceDescription(id: string): string {
  return (
    snapshot.find((source) => source.id === id)?.description ??
    "Supporting sources returned by this knowledge base."
  )
}
