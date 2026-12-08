import type { KnowledgeBase } from "../../shared/lib/api"
import { knowledgeSourceName } from "../../shared/lib/knowledge-catalog"

export const sourceName = knowledgeSourceName
export const selectedKnowledgeBases = (value: KnowledgeBase | null): string[] =>
  Array.isArray(value) ? value : value === "hacker_news" ? [value] : []
export const knowledgeBaseName = (value: KnowledgeBase) =>
  selectedKnowledgeBases(value).map(sourceName).join(", ") || "No additional sources"
export const knowledgeBasePolicy = (ids: string[]): KnowledgeBase =>
  ids.length === 0
    ? "general"
    : ids.length === 1 && ids[0] === "hacker_news"
      ? "hacker_news"
      : [...new Set(ids)].sort()
