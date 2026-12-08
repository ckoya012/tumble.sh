import { lazy, Suspense, useSyncExternalStore } from "react"
import type { CodeHighlighterPlugin } from "@pierre/words/react"
import { quoteMermaidLabels } from "./mermaid-source"
import type { AnswerMarkdownProps } from "./answer-markdown"

let pending: Promise<typeof import("./answer-markdown")> | undefined
function loadOnce() {
  pending ??= import("./answer-markdown").catch((error: unknown) => {
    pending = undefined
    throw error
  })
  return pending
}
export function preloadAnswerRenderer() {
  void loadOnce().catch(() => {
    /* Rendering can retry. */
  })
}

const PlainAnswer = lazy(loadOnce)
// Fetch the diagram renderer alongside the Markdown renderer rather than after it.
const MermaidAnswer = lazy(async () => {
  const [{ default: AnswerMarkdown }, { render }, { createMermaidPlugin }] = await Promise.all([
    loadOnce(),
    import("pele"),
    import("@pierre/words/mermaid"),
  ])
  const mermaid = createMermaidPlugin({
    render: (source: string, options?: Parameters<typeof render>[1]) =>
      render(quoteMermaidLabels(source), options),
  })
  return {
    default: (props: AnswerMarkdownProps) => <AnswerMarkdown {...props} mermaid={mermaid} />,
  }
})

// Syntax highlighting is most of the answer chunk's weight, so it loads only for the first
// answer that contains a code block. Answers keep rendering (unhighlighted) meanwhile, and
// the same component receives the plugin when it arrives, so a stream never remounts.
let highlights: CodeHighlighterPlugin | undefined
let highlightsPending: Promise<void> | undefined
const highlightsListeners = new Set<() => void>()
function loadHighlights() {
  highlightsPending ??= Promise.all([
    import("@pierre/words/highlights"),
    import("@pierre/highlights/themes/github-light"),
  ]).then(
    ([{ createHighlightsPlugin }, { default: theme }]) => {
      highlights = createHighlightsPlugin({ theme })
      for (const listener of highlightsListeners) listener()
    },
    () => {
      highlightsPending = undefined // A later code block retries.
    },
  )
}
function subscribeHighlights(listener: () => void) {
  highlightsListeners.add(listener)
  return () => highlightsListeners.delete(listener)
}
const hasCodeBlock = (response: string) => /^ {0,3}(```|~~~)/m.test(response)

/** Lazily rendered answer Markdown with concept links; suspends while its chunk loads. */
export function AnswerRenderer(props: AnswerMarkdownProps) {
  if (hasCodeBlock(props.response)) loadHighlights()
  const code = useSyncExternalStore(subscribeHighlights, () => highlights)
  const Answer = /```mermaid(?:\s|$)/i.test(props.response) ? MermaidAnswer : PlainAnswer
  return <Answer {...props} code={code} />
}

const LazySourceExcerpt = lazy(() =>
  loadOnce().then((module) => ({ default: module.SourceExcerpt })),
)

/** Source passages share the lazy Markdown chunk; plain text shows until it loads. */
export function SourceExcerpt({ text }: { text: string }) {
  return (
    <Suspense fallback={<p>{text}</p>}>
      <LazySourceExcerpt text={text} />
    </Suspense>
  )
}
