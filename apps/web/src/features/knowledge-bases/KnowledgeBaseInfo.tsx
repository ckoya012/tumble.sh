import { useDismissal } from "../../shared/lib/use-dismissal"
import { useId, useRef, useState } from "react"

export function KnowledgeBaseInfo() {
  const id = useId()
  const root = useRef<HTMLSpanElement>(null)
  const [open, setOpen] = useState(false)
  useDismissal({ open, boundaries: [root], onClose: () => setOpen(false), focusOutside: true })
  return (
    <span
      ref={root}
      className="knowledge-info"
      onMouseEnter={() => {
        if (window.matchMedia?.("(hover: hover)").matches) setOpen(true)
      }}
      onMouseLeave={() => {
        if (!root.current?.contains(document.activeElement)) setOpen(false)
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false)
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault()
          event.stopPropagation()
          setOpen(false)
        }
      }}
    >
      <button
        type="button"
        className="knowledge-info-button"
        aria-label="About knowledge bases"
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onFocus={() => setOpen(true)}
        onClick={() => setOpen(true)}
      >
        <svg
          width="18"
          height="18"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="9" />
          <path d="M12 11v6" />
          <circle cx="12" cy="7.5" r=".8" fill="currentColor" stroke="none" />
        </svg>
      </button>
      {open && (
        <span className="knowledge-info-tooltip" id={id} role="tooltip">
          <span>
            The model always uses its general knowledge. Select knowledge bases to add supporting
            sources.
          </span>
          <span>
            Leave this empty to use the model alone. You can change knowledge bases later in your
            exploration.
          </span>
        </span>
      )}
    </span>
  )
}
