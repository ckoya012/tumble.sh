import { useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"

const key = "tumble:sidebar-width"
const minimum = 260
function maximum() {
  return window.innerWidth > 900 ? Math.min(480, window.innerWidth - 480) : 480
}
function clamp(value: number) {
  return Math.max(minimum, Math.min(maximum(), value))
}

export function useSidebarWidth(shell: RefObject<HTMLDivElement | null>) {
  const [width, setWidth] = useState(() => {
    try {
      const value = Number(localStorage.getItem(key))
      return clamp(Number.isFinite(value) && value >= minimum ? value : 300)
    } catch {
      return clamp(300)
    }
  })
  const [limit, setLimit] = useState(maximum)
  const [resizing, setResizing] = useState(false)
  const drag = useRef<{ id: number; original: number; next: number } | null>(null)
  const frame = useRef<number | null>(null)
  function paint(value: number) {
    shell.current?.style.setProperty("--sidebar-width", `${value}px`)
  }
  function save(value: number) {
    setWidth(value)
    paint(value)
    try {
      localStorage.setItem(key, String(value))
    } catch {
      /* Session sizing still works. */
    }
  }
  function finish(cancel = false) {
    const current = drag.current
    if (!current) return
    drag.current = null
    if (frame.current !== null) cancelAnimationFrame(frame.current)
    frame.current = null
    setResizing(false)
    if (cancel) {
      paint(current.original)
      setWidth(current.original)
    } else save(current.next)
  }
  useMountEffect(() => {
    const resized = () => {
      finish(true)
      setLimit(maximum())
      setWidth((current) => clamp(current))
    }
    window.addEventListener("resize", resized)
    return () => {
      window.removeEventListener("resize", resized)
      if (frame.current !== null) cancelAnimationFrame(frame.current)
    }
  })

  return {
    width,
    resizing,
    maximum: limit,
    minimum,
    handlers: {
      onPointerDown(event: PointerEvent<HTMLDivElement>) {
        if (event.button !== 0) return
        event.preventDefault()
        event.currentTarget.focus({ preventScroll: true })
        event.currentTarget.setPointerCapture?.(event.pointerId)
        drag.current = { id: event.pointerId, original: width, next: width }
        setResizing(true)
      },
      onPointerMove(event: PointerEvent<HTMLDivElement>) {
        const current = drag.current
        if (!current || event.pointerId !== current.id) return
        current.next = clamp(event.clientX - (shell.current?.getBoundingClientRect().left ?? 0))
        frame.current ??= requestAnimationFrame(() => {
          frame.current = null
          if (drag.current) paint(drag.current.next)
        })
      },
      onPointerUp() {
        finish()
      },
      onPointerCancel() {
        finish(true)
      },
      onLostPointerCapture() {
        finish()
      },
      onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
        if (event.key === "Escape" && drag.current) {
          event.preventDefault()
          finish(true)
          return
        }
        const next =
          event.key === "ArrowLeft"
            ? width - 16
            : event.key === "ArrowRight"
              ? width + 16
              : event.key === "Home"
                ? minimum
                : event.key === "End"
                  ? maximum()
                  : null
        if (next !== null) {
          event.preventDefault()
          save(clamp(next))
        }
      },
    },
  }
}
