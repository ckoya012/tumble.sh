import { cleanup, renderHook } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { useSidebarMotion } from "../../../../apps/web/src/features/sidebar/use-sidebar-motion"

const mediaDescriptor = Object.getOwnPropertyDescriptor(window, "matchMedia")
afterEach(() => {
  cleanup()
  delete document.documentElement.dataset.input
  if (mediaDescriptor) Object.defineProperty(window, "matchMedia", mediaDescriptor)
  else Reflect.deleteProperty(window, "matchMedia")
})

function fixture(reduced = false) {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: (query: string) => ({
      matches: query.includes("min-width") || (query.includes("reduced-motion") && reduced),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }),
  })
  const root = document.createElement("div")
  const sidebar = document.createElement("aside")
  sidebar.className = "learning-sidebar"
  const content = document.createElement("div")
  content.className = "learning-content"
  root.append(sidebar, content)
  let left = 300
  content.getBoundingClientRect = () => ({ left }) as DOMRect
  sidebar.getBoundingClientRect = () => ({ width: left }) as DOMRect
  const cancel = vi.fn()
  const animate = vi.fn(() => ({ cancel }) as unknown as Animation)
  content.animate = animate
  sidebar.animate = animate
  const shell = { current: root }
  const hook = renderHook(({ collapsed }) => useSidebarMotion(shell, collapsed, false), {
    initialProps: { collapsed: false },
  })
  return {
    ...hook,
    animate,
    cancel,
    setLeft: (value: number) => {
      left = value
    },
  }
}

it("animates only prepared desktop toggles and cancels them on keyboard interaction", () => {
  const view = fixture()
  expect(view.animate).not.toHaveBeenCalled()
  view.result.current.prepare()
  view.setLeft(48)
  view.rerender({ collapsed: true })
  expect(view.animate).toHaveBeenCalledTimes(2)
  expect(view.animate.mock.calls[0]).toEqual([
    [{ transform: "translateX(252px)" }, { transform: "translateX(0)" }],
    { duration: 220, easing: "cubic-bezier(0.32, 0.72, 0, 1)" },
  ])
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }))
  expect(view.cancel).toHaveBeenCalledTimes(2)
})

it("skips desktop motion in reduced-motion mode", () => {
  const view = fixture(true)
  view.result.current.prepare()
  view.setLeft(48)
  view.rerender({ collapsed: true })
  expect(view.animate).not.toHaveBeenCalled()
})

it("skips keyboard-triggered desktop toggles", () => {
  document.documentElement.dataset.input = "keyboard"
  const view = fixture()
  view.result.current.prepare()
  view.setLeft(48)
  view.rerender({ collapsed: true })
  expect(view.animate).not.toHaveBeenCalled()
})
