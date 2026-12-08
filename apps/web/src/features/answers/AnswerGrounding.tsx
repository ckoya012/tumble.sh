import { useKnowledgeCatalog } from "../../shared/lib/use-knowledge-catalog"
import { useDismissal } from "../../shared/lib/use-dismissal"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { memo, useId, useLayoutEffect, useRef, useState } from "react"
import { createPortal } from "react-dom"
import {
  sourceDescription,
  sourceName,
  type KnowledgeSource,
  type Turn,
} from "../../shared/lib/api"

const explanation = "No relevant knowledge-base sources were found for this answer."
function GroundingTag({ label, description }: { label: string; description: string }) {
  const id = useId()
  const button = useRef<HTMLButtonElement>(null)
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
    if (document.activeElement !== button.current)
      timer.current = setTimeout(() => setOpen(false), 120)
  }
  useMountEffect(() => () => cancelClose())
  useLayoutEffect(() => {
    if (!open || !button.current || !tooltip.current) return
    const anchor = button.current.getBoundingClientRect(),
      box = tooltip.current.getBoundingClientRect()
    const above = anchor.top - box.height - 8
    setPosition({
      left: Math.max(12, Math.min(anchor.left, window.innerWidth - box.width - 12)),
      top: Math.max(
        12,
        Math.min(above >= 12 ? above : anchor.bottom + 8, window.innerHeight - box.height - 12),
      ),
    })
  }, [open, label, description])
  useDismissal({
    open,
    boundaries: [button, tooltip],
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
      <button
        ref={button}
        type="button"
        className="answer-grounding-label"
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onFocus={show}
        onClick={show}
        onBlur={close}
        onMouseEnter={() => {
          if (!window.matchMedia || window.matchMedia("(hover: hover)").matches) show()
        }}
        onMouseLeave={closeSoon}
      >
        {label}
      </button>
      {open &&
        createPortal(
          <span
            ref={tooltip}
            id={id}
            role="tooltip"
            className="answer-grounding-tooltip"
            style={{
              left: position?.left ?? 12,
              top: position?.top ?? 12,
              visibility: position ? "visible" : "hidden",
            }}
            onMouseEnter={cancelClose}
            onMouseLeave={closeSoon}
          >
            {description}
          </span>,
          document.body,
        )}
    </>
  )
}

export const AnswerGrounding = memo(function AnswerGrounding({
  status,
  sources = [],
}: {
  status: Turn["retrieval_status"]
  sources?: KnowledgeSource[]
}) {
  useKnowledgeCatalog()
  if (status === "matched" && sources.length > 0) {
    const providers = new Map(sources.map((source) => [source.provider ?? "hacker_news", source]))
    return (
      <div
        className="answer-grounding answer-grounding-tags"
        role="list"
        aria-label="Knowledge bases that returned sources"
      >
        {[...providers].map(([provider, source]) => (
          <span key={provider} role="listitem">
            <GroundingTag
              key={JSON.stringify([sourceName(source), sourceDescription(source)])}
              label={sourceName(source)}
              description={sourceDescription(source)}
            />
          </span>
        ))}
      </div>
    )
  }
  if (status !== "no_matches") return null
  return (
    <div className="answer-grounding">
      <GroundingTag label="General knowledge" description={explanation} />
    </div>
  )
})
