import { useSelectionRange } from "./use-selection-range"
import { createPortal } from "react-dom"
import { useLayoutEffect, useRef, useState, type ReactNode } from "react"

export function SelectionBranch({
  enabled,
  onBranch,
  children,
}: {
  enabled: boolean
  onBranch: (text: string) => void | Promise<void>
  children: ReactNode
}) {
  const popup = useRef<HTMLElement>(null)
  const [error, setError] = useState<string | null>(null)
  const [opening, setOpening] = useState(false)
  const openingRef = useRef(false)
  const { content, text, anchor, dismiss: dismissSelection } = useSelectionRange(enabled)
  const [position, setPosition] = useState({ left: 0, top: 0, below: false })

  useLayoutEffect(() => {
    const element = popup.current
    if (!element || !anchor || !enabled || !text) return
    function place() {
      if (!element || !anchor) return
      const viewport = window.visualViewport
      const leftEdge = viewport?.offsetLeft ?? 0
      const topEdge = viewport?.offsetTop ?? 0
      const width = viewport?.width ?? window.innerWidth
      const height = viewport?.height ?? window.innerHeight
      element.style.maxWidth = `${Math.max(0, width - 16)}px`
      const bounds = element.getBoundingClientRect()
      const half = (bounds.width || 208) / 2
      const popupHeight = bounds.height || 48
      const below = anchor.top - popupHeight - 8 < topEdge + 8
      const left = Math.max(
        leftEdge + half + 8,
        Math.min(leftEdge + width - half - 8, anchor.left + anchor.width / 2),
      )
      const top = below
        ? Math.max(topEdge + 8, Math.min(topEdge + height - popupHeight - 8, anchor.bottom + 8))
        : Math.min(topEdge + height - 8, anchor.top - 8)
      setPosition({ left, top, below })
    }
    place()
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(place)
    observer?.observe(element)
    return () => observer?.disconnect()
  }, [anchor, text, enabled, opening, error])

  const tooLong = [...text].length > 200
  function dismiss() {
    setError(null)
    dismissSelection()
  }

  return (
    <div className="selection-branch">
      <div ref={content}>{children}</div>
      {enabled &&
        text &&
        createPortal(
          <aside
            ref={popup}
            className="selection-prompt"
            aria-label="Branch from selection"
            style={{
              left: position.left,
              top: position.top,
              transform: position.below ? "translateX(-50%)" : "translate(-50%, -100%)",
            }}
          >
            {error && <p role="alert">{error}</p>}
            {tooLong && <p role="status">Select up to 200 characters.</p>}
            <div>
              <button
                type="button"
                disabled={tooLong || opening}
                aria-busy={opening || undefined}
                onPointerDown={(event) => event.preventDefault()}
                onClick={async () => {
                  if (openingRef.current) return
                  openingRef.current = true
                  setOpening(true)
                  setError(null)
                  try {
                    await onBranch(text)
                    dismiss()
                    window.getSelection()?.removeAllRanges()
                  } catch {
                    setError("Couldn’t open branch. Try again.")
                  } finally {
                    openingRef.current = false
                    setOpening(false)
                  }
                }}
              >
                {opening ? "Opening branch…" : "Branch"}
              </button>
              <button
                type="button"
                onPointerDown={(event) => event.preventDefault()}
                onClick={dismiss}
              >
                Dismiss
              </button>
            </div>
          </aside>,
          document.body,
        )}
    </div>
  )
}
