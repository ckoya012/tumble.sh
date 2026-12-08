import { useDismissal } from "../../../shared/lib/use-dismissal"
import { useMountEffect } from "../../../shared/lib/use-mount-effect"
import { useId, useRef, useState } from "react"

const drawingTips =
  "Use a mouse, finger or stylus. Scroll outside the drawing area. Undo/redo works one stroke at a time; redo history lasts until you close the board."
export function SketchboardInfo() {
  const id = useId()
  const root = useRef<HTMLSpanElement>(null)
  const [open, setOpen] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  function cancelClose() {
    if (timer.current) clearTimeout(timer.current)
  }
  function close() {
    cancelClose()
    setOpen(false)
  }
  function show() {
    cancelClose()
    setOpen(true)
  }
  useMountEffect(() => () => cancelClose())
  useDismissal({
    open,
    boundaries: [root],
    onClose: close,
    focusOutside: true,
    resize: true,
    scroll: true,
    onEscape: (event) => {
      event.preventDefault()
      event.stopPropagation()
      close()
    },
  })
  return (
    <span
      ref={root}
      className="sketch-info"
      onMouseEnter={() => {
        if (!window.matchMedia || window.matchMedia("(hover: hover)").matches) show()
      }}
      onMouseLeave={() => {
        cancelClose()
        if (!root.current?.contains(document.activeElement))
          timer.current = setTimeout(() => setOpen(false), 120)
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) close()
      }}
    >
      <button
        type="button"
        className="sketch-info-button"
        aria-label="Drawing tips"
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onFocus={show}
        onClick={show}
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
        <span id={id} role="tooltip" className="sketch-info-tooltip">
          {drawingTips}
        </span>
      )}
    </span>
  )
}
