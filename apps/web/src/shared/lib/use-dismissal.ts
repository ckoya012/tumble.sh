import { useCallback, useEffectEvent, useSyncExternalStore, type RefObject } from "react"

type Boundary = RefObject<HTMLElement | null>
const unchanged = () => 0

export function useDismissal({
  open,
  boundaries,
  onClose,
  onEscape,
  focusOutside = false,
  resize = false,
  scroll = false,
  scrollBoundary,
}: {
  open: boolean
  boundaries: Boundary[]
  onClose: () => void
  onEscape?: (event: KeyboardEvent) => void
  focusOutside?: boolean
  resize?: boolean
  scroll?: boolean
  scrollBoundary?: Boundary
}) {
  // Listeners stay attached for the whole time the surface is open and always call the newest callbacks.
  const outside = useEffectEvent((event: Event) => {
    if (
      event.target instanceof Node &&
      !boundaries.some((boundary) => boundary.current?.contains(event.target as Node))
    )
      onClose()
  })
  const escape = useEffectEvent((event: KeyboardEvent) => {
    if (event.key === "Escape") onEscape?.(event)
  })
  const dismiss = useEffectEvent(() => onClose())
  const scrolled = useEffectEvent((event: Event) => {
    if (!(event.target instanceof Node) || !scrollBoundary?.current?.contains(event.target))
      onClose()
  })
  const escapes = Boolean(onEscape)
  const subscribe = useCallback(() => {
    if (!open) return () => {}
    document.addEventListener("pointerdown", outside)
    if (focusOutside) document.addEventListener("focusin", outside)
    if (escapes) document.addEventListener("keydown", escape)
    if (resize) window.addEventListener("resize", dismiss)
    if (scroll) window.addEventListener("scroll", scrolled, true)
    return () => {
      document.removeEventListener("pointerdown", outside)
      if (focusOutside) document.removeEventListener("focusin", outside)
      if (escapes) document.removeEventListener("keydown", escape)
      if (resize) window.removeEventListener("resize", dismiss)
      if (scroll) window.removeEventListener("scroll", scrolled, true)
    }
  }, [open, focusOutside, escapes, resize, scroll])
  useSyncExternalStore(subscribe, unchanged)
}
