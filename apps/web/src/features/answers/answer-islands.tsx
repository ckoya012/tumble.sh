import {
  createContext,
  useContext,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react"
import { createPortal } from "react-dom"
import type { ReactiveIslands } from "@pierre/words/react"
import type { Turn } from "../../shared/lib/api"
import { normalizeTitle } from "../../app/navigation"
import { useDismissal } from "../../shared/lib/use-dismissal"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import type { NodeOutline, PanelActions } from "../workspace/ConversationPanel"
import { citationSource } from "./grounding"
import { ISLAND_TOKEN } from "./island-token"

interface ConceptLinkContextValue {
  nodeId: string
  nodes: readonly NodeOutline[]
  canWrite: boolean
  turnId: string
  sources: NonNullable<Turn["sources"]>
  onConcept: PanelActions["concept"]
}

export const ConceptLinkContext = createContext<ConceptLinkContextValue | null>(null)

function CitationUnmatched({ href, children }: { href: string; children: ReactNode }) {
  const id = useId()
  const link = useRef<HTMLAnchorElement>(null)
  const tooltip = useRef<HTMLSpanElement>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const [open, setOpen] = useState(false)
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null)
  function cancelClose() {
    if (timer.current) {
      clearTimeout(timer.current)
      timer.current = null
    }
  }
  function close() {
    cancelClose()
    setOpen(false)
  }
  function show() {
    cancelClose()
    setOpen(true)
  }
  function closeSoon() {
    cancelClose()
    timer.current = setTimeout(() => setOpen(false), 120)
  }
  useMountEffect(() => () => cancelClose())
  useLayoutEffect(() => {
    if (!open || !link.current || !tooltip.current) return
    const anchor = link.current.getBoundingClientRect(),
      box = tooltip.current.getBoundingClientRect()
    const above = anchor.top - box.height - 8
    setPosition({
      left: Math.max(12, Math.min(anchor.left, window.innerWidth - box.width - 12)),
      top: Math.max(
        12,
        Math.min(above >= 12 ? above : anchor.bottom + 8, window.innerHeight - box.height - 12),
      ),
    })
  }, [open])
  useDismissal({
    open,
    boundaries: [link, tooltip],
    onClose: close,
    focusOutside: true,
    resize: true,
    scroll: true,
    scrollBoundary: tooltip,
    onEscape: (event) => {
      event.preventDefault()
      event.stopPropagation()
      close()
    },
  })
  return (
    <>
      <a
        ref={link}
        href={href}
        target="_blank"
        rel="noreferrer"
        className="citation-unmatched"
        aria-describedby={open ? id : undefined}
        onFocus={show}
        onBlur={close}
        onMouseEnter={() => {
          if (!window.matchMedia || window.matchMedia("(hover: hover)").matches) show()
        }}
        onMouseLeave={closeSoon}
      >
        {children}
      </a>
      {open &&
        createPortal(
          <span
            ref={tooltip}
            id={id}
            role="tooltip"
            className="citation-unmatched-tooltip"
            style={{
              left: position?.left ?? 12,
              top: position?.top ?? 12,
              visibility: position ? "visible" : "hidden",
            }}
            onMouseEnter={cancelClose}
            onMouseLeave={closeSoon}
          >
            Excerpt not matched
          </span>,
          document.body,
        )}
    </>
  )
}

function ConceptControl({ concept, label }: { concept: string; label: string }) {
  const context = useContext(ConceptLinkContext)
  const [opening, setOpening] = useState(false)
  if (!context) return <>{label}</>
  const existing = context.nodes.find(
    (candidate) =>
      candidate.parent_id === context.nodeId &&
      normalizeTitle(candidate.title) === normalizeTitle(concept),
  )
  return (
    <span className="concept-control">
      <button
        className="concept"
        disabled={opening || (!context.canWrite && !existing)}
        aria-busy={opening || undefined}
        title={
          !context.canWrite && !existing
            ? "This branch was not included in the shared conversation"
            : `Open "${concept}"`
        }
        onClick={async () => {
          if (opening || window.getSelection()?.toString().trim()) return
          setOpening(true)
          try {
            await context.onConcept(context.nodeId, concept, context.turnId)
          } finally {
            setOpening(false)
          }
        }}
        type="button"
      >
        {label}
      </button>
      {opening && (
        <span className="branch-opening" role="status">
          {" "}
          Opening branch…
        </span>
      )}
    </span>
  )
}

function Citation({ number, href }: { number: number; href: string }) {
  const context = useContext(ConceptLinkContext)
  if (!context)
    return (
      <a href={href} target="_blank" rel="noreferrer">
        [{number}]
      </a>
    )
  const source = citationSource(number, href, context.sources)
  if (source)
    return (
      <button
        type="button"
        className="citation-inspect"
        title="View excerpt"
        aria-label={`View excerpt for citation ${number}`}
        onClick={() => {
          const passage = document.getElementById(`evidence-${context.turnId}-${number}`)
          const disclosure = passage?.closest("details")
          if (disclosure) disclosure.open = true
          passage?.focus({ preventScroll: true })
          passage?.scrollIntoView?.({ block: "nearest", behavior: "instant" })
        }}
      >
        [{number}]
      </button>
    )
  return <CitationUnmatched href={href}>[{number}]</CitationUnmatched>
}

function decoded(value: unknown) {
  try {
    return typeof value === "string" ? decodeURIComponent(value) : null
  } catch {
    return null
  }
}

// `conceptsToMarkdown` writes these directives; a wrong token means the model typed one itself.
export const answerIslands: ReactiveIslands = {
  concept: {
    inline: true,
    render: ({ t, term, label }) => {
      const concept = decoded(term)
      return t === ISLAND_TOKEN && concept && typeof label === "string" ? (
        <ConceptControl concept={concept} label={label} />
      ) : null
    },
  },
  cite: {
    inline: true,
    render: ({ t, href, label }) => {
      const url = decoded(href)
      return t === ISLAND_TOKEN &&
        url &&
        /^https?:\/\//i.test(url) &&
        typeof label === "string" &&
        /^\d{1,6}$/.test(label) ? (
        <Citation number={Number(label)} href={url} />
      ) : null
    },
  },
}
