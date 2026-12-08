import { useLayoutEffect, useRef, type RefObject } from "react"

/** FLIP: measure before the one layout change, then animate only visual offsets. */
export function useSidebarMotion(
  shell: RefObject<HTMLDivElement | null>,
  collapsed: boolean,
  resizing: boolean,
) {
  const before = useRef<{ left: number; width: number } | null>(null)
  const animations = useRef<Animation[]>([])
  function stop() {
    animations.current.forEach((animation) => animation.cancel())
    animations.current = []
  }
  function prepare() {
    const root = shell.current
    const content = root?.querySelector<HTMLElement>(".learning-content")
    const sidebar = root?.querySelector<HTMLElement>(".learning-sidebar")
    if (!root || !content || !sidebar) return
    const previous = {
      left: content.getBoundingClientRect().left,
      width: sidebar.getBoundingClientRect().width,
    }
    stop()
    before.current =
      window.matchMedia?.("(min-width: 901px)").matches &&
      !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches &&
      document.documentElement.dataset.input !== "keyboard"
        ? previous
        : null
  }
  useLayoutEffect(() => {
    if (resizing) {
      stop()
      before.current = null
      return
    }
    const previous = before.current
    before.current = null
    const root = shell.current
    const content = root?.querySelector<HTMLElement>(".learning-content")
    const sidebar = root?.querySelector<HTMLElement>(".learning-sidebar")
    if (!previous || !content?.animate || !sidebar?.animate || !root) return
    const easing =
      getComputedStyle(root).getPropertyValue("--ease-drawer").trim() ||
      "cubic-bezier(0.32, 0.72, 0, 1)"
    const timing = { duration: 220, easing }
    const offset = previous.left - content.getBoundingClientRect().left
    animations.current = [
      content.animate(
        [{ transform: `translateX(${offset}px)` }, { transform: "translateX(0)" }],
        timing,
      ),
    ]
    const width = sidebar.getBoundingClientRect().width
    animations.current.push(
      collapsed
        ? sidebar.animate([{ opacity: 0.65 }, { opacity: 1 }], timing)
        : sidebar.animate(
            [
              { clipPath: `inset(0 ${Math.max(0, width - previous.width)}px 0 0)` },
              { clipPath: "inset(0 0 0 0)" },
            ],
            timing,
          ),
    )
  }, [collapsed, resizing])
  useLayoutEffect(() => {
    const interrupted = () => {
      stop()
      before.current = null
    }
    const keyboard = () => interrupted()
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)")
    window.addEventListener("resize", interrupted)
    document.addEventListener("keydown", keyboard)
    reduced?.addEventListener("change", interrupted)
    return () => {
      interrupted()
      window.removeEventListener("resize", interrupted)
      document.removeEventListener("keydown", keyboard)
      reduced?.removeEventListener("change", interrupted)
    }
  }, [])
  return { prepare }
}
