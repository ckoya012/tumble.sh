import type { KnowledgeSource } from "../../shared/lib/api"

type CitationSupport = "extractive_match" | "needs_review" | "invalid_reference"
export function citationSource(number: number, url: string, sources: KnowledgeSource[]) {
  return sources.find((source) => source.number === number && source.article_url === url)
}
/** Conservative evaluation check, NOT semantic entailment or factual verification. */
export function assessCitation(
  claim: string,
  number: number,
  url: string,
  sources: KnowledgeSource[],
): CitationSupport {
  const source = citationSource(number, url, sources)
  if (!source) return "invalid_reference"
  const normalize = (value: string) => value.replace(/\s+/g, " ").trim()
  const text = normalize(claim)
  return text.length >= 20 && normalize(source.excerpt).includes(text)
    ? "extractive_match"
    : "needs_review"
}
