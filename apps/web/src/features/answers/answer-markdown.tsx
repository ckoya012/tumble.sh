import { useMemo, useState } from "react"
import {
  Markdown,
  type CodeHighlighterPlugin,
  type MermaidPlugin,
  type ReactiveIslands,
} from "@pierre/words/react"
import { conceptsToMarkdown, createConceptRenderer } from "./concepts"
import { externalLinks } from "./markdown-links"

// External images are blocked by the CSP anyway; drop them instead of showing broken boxes.
const blockedElements = ["img"]

export interface AnswerMarkdownProps {
  response: string
  /** Validated background concepts; undefined means only inline `[[concept]]` markers link. */
  annotations?: string[]
  /** Titles on the current path, never offered again as branches. */
  excluded: string[]
  streaming: boolean
  /** React controls for the `:concept` and `:cite` directives that `conceptsToMarkdown` writes. */
  islands: ReactiveIslands
  mermaid?: MermaidPlugin
  /** Syntax highlighting, loaded only once an answer contains a code block. */
  code?: CodeHighlighterPlugin
}

export default function AnswerMarkdown({
  response,
  annotations,
  excluded,
  streaming,
  islands,
  mermaid,
  code,
}: AnswerMarkdownProps) {
  const [linkConcepts] = useState(createConceptRenderer)
  // Only a growing answer benefits from the cached prefix; settled answers convert once.
  const markdown = useMemo(
    () => (streaming ? linkConcepts : conceptsToMarkdown)(response, annotations, excluded),
    [streaming, linkConcepts, response, annotations, excluded],
  )
  const plugins = useMemo(
    () => ({ ...(code && { code }), ...(mermaid && { mermaid }) }),
    [code, mermaid],
  )
  return (
    <Markdown
      mode={streaming ? "streaming" : "static"}
      isAnimating={streaming}
      math
      cjk
      lineNumbers={false}
      islands={islands}
      plugins={plugins}
      components={externalLinks}
      disallowedElements={blockedElements}
    >
      {markdown}
    </Markdown>
  )
}

/** A saved source passage: publisher text, so no concept islands or images. */
export function SourceExcerpt({ text }: { text: string }) {
  return (
    <Markdown mode="static" components={externalLinks} disallowedElements={blockedElements}>
      {text}
    </Markdown>
  )
}
