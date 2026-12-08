import { useCallback, useRef, useState } from "react"

export function useSelectionRange(enabled: boolean) {
  const [text, setText] = useState("")
  const [anchor, setAnchor] = useState<{
    left: number
    top: number
    bottom: number
    width: number
  } | null>(null)
  const dismissed = useRef("")
  const content = useCallback(
    (container: HTMLDivElement | null) => {
      if (!container || !enabled) return
      function update() {
        const selection = window.getSelection()
        const range = selection?.rangeCount === 1 ? selection.getRangeAt(0) : null
        const next =
          range &&
          !selection?.isCollapsed &&
          container!.contains(range.startContainer) &&
          container!.contains(range.endContainer)
            ? selection!.toString().replace(/\s+/g, " ").trim()
            : ""
        if (!next) dismissed.current = ""
        setText(next === dismissed.current ? "" : next)
        if (next && range) {
          const viewport = window.visualViewport
          const left = viewport?.offsetLeft ?? 0
          const top = viewport?.offsetTop ?? 0
          const right = left + (viewport?.width ?? window.innerWidth)
          const bottom = top + (viewport?.height ?? window.innerHeight)
          const rects = Array.from(range.getClientRects?.() ?? [])
          // Ranges spanning paragraphs include block boxes as well as text-line boxes.
          // Prefer a visible text line, never an off-screen or empty first rectangle.
          const visible = rects.filter(
            (rect) =>
              rect.width > 0 &&
              rect.bottom > rect.top &&
              rect.bottom > top &&
              rect.top < bottom &&
              rect.left + rect.width > left &&
              rect.left < right,
          )
          const lines = visible.filter(
            (rect) =>
              !visible.some(
                (other) =>
                  other !== rect &&
                  other.bottom - other.top < rect.bottom - rect.top &&
                  other.top >= rect.top &&
                  other.bottom <= rect.bottom,
              ),
          )
          lines.sort(
            (a, b) =>
              Math.max(a.top, top) - Math.max(b.top, top) || a.bottom - a.top - (b.bottom - b.top),
          )
          const rect = lines[0] ?? (rects.length === 0 ? range.getBoundingClientRect?.() : null)
          if (rect && rect.width > 0 && rect.bottom > top && rect.top < bottom) {
            const clippedLeft = Math.max(left, rect.left)
            setAnchor({
              left: clippedLeft,
              top: Math.max(top, rect.top),
              bottom: Math.min(bottom, rect.bottom),
              width: Math.max(0, Math.min(right, rect.left + rect.width) - clippedLeft),
            })
          } else if (rects.length > 0) {
            setAnchor(null)
            setText("")
          }
        }
      }
      function escape(event: KeyboardEvent) {
        if (event.key === "Escape") {
          dismissed.current = window.getSelection()?.toString().replace(/\s+/g, " ").trim() ?? ""
          setText("")
        } else if (event.key === "Shift" || event.key.startsWith("Arrow")) update()
      }
      update()
      window.visualViewport?.addEventListener("resize", update)
      window.visualViewport?.addEventListener("scroll", update)
      window.addEventListener("resize", update)
      document.addEventListener("scroll", update, true)
      document.addEventListener("selectionchange", update)
      document.addEventListener("pointerup", update)
      document.addEventListener("keyup", escape)
      return () => {
        window.visualViewport?.removeEventListener("resize", update)
        window.visualViewport?.removeEventListener("scroll", update)
        window.removeEventListener("resize", update)
        document.removeEventListener("scroll", update, true)
        document.removeEventListener("selectionchange", update)
        document.removeEventListener("pointerup", update)
        document.removeEventListener("keyup", escape)
      }
    },
    [enabled],
  )

  function dismiss() {
    dismissed.current = text
    setText("")
  }
  return { content, text: enabled ? text : "", anchor, dismiss }
}
