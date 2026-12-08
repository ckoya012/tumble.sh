// Models often write flowchart labels such as A[Anode (oxidation)]. Mermaid reads the
// "(" as a new shape, rejects the diagram and the answer falls back to showing code.
const FLOWCHART = /^\s*(?:flowchart|graph)\b/i
const UNQUOTED_LABEL = /(\b[\w-]+)(\[|\{)(?!["([{/\\])([^"[\]{}\n]*[()|<>][^"[\]{}\n]*)(\]|\})/g

/** Quotes flowchart node labels that contain shape characters, so Mermaid draws them. */
export function quoteMermaidLabels(source: string): string {
  if (!FLOWCHART.test(source)) return source
  return source.replace(
    UNQUOTED_LABEL,
    (match, id: string, open: string, label: string, close: string) =>
      (open === "[") === (close === "]") ? `${id}${open}"${label}"${close}` : match,
  )
}
