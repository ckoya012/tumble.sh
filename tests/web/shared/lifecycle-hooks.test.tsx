import { StrictMode } from "react"
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { useMountEffect } from "../../../apps/web/src/shared/lib/use-mount-effect"
import { useDismissal } from "../../../apps/web/src/shared/lib/use-dismissal"
import {
  useOwnerToken,
  useRecentExplorations,
} from "../../../apps/web/src/shared/lib/use-storage-state"
import { rememberExploration } from "../../../apps/web/src/shared/lib/storage"

afterEach(() => {
  cleanup()
  window.localStorage.clear()
})

describe("external lifecycle hooks", () => {
  it("balances setup and cleanup through StrictMode and unmount", () => {
    const release = vi.fn()
    const setup = vi.fn(() => release)
    function Probe() {
      useMountEffect(setup)
      return null
    }
    const view = render(
      <StrictMode>
        <Probe />
      </StrictMode>,
    )
    expect(setup).toHaveBeenCalledTimes(2)
    expect(release).toHaveBeenCalledTimes(1)
    view.rerender(
      <StrictMode>
        <Probe />
      </StrictMode>,
    )
    expect(setup).toHaveBeenCalledTimes(2)
    view.unmount()
    expect(release).toHaveBeenCalledTimes(2)
  })

  it("keeps recent snapshots stable and publishes same-tab storage changes", () => {
    const { result } = renderHook(useRecentExplorations)
    const initial = result.current
    act(() => window.dispatchEvent(new StorageEvent("storage", { key: "unrelated" })))
    expect(result.current).toBe(initial)
    act(() =>
      rememberExploration({ explorationId: "hook-history", nodeId: "root", title: "Topic" }),
    )
    expect(result.current).toMatchObject([{ explorationId: "hook-history", title: "Topic" }])
  })

  it("switches owner identity and refreshes tokens on focus and relevant storage events", () => {
    window.localStorage.setItem("tumble:write:hook-one", "first")
    window.localStorage.setItem("tumble:write:hook-two", "second")
    const { result, rerender } = renderHook(({ id }) => useOwnerToken(id), {
      initialProps: { id: "hook-one" },
    })
    expect(result.current).toBe("first")
    rerender({ id: "hook-two" })
    expect(result.current).toBe("second")
    act(() => {
      window.localStorage.setItem("tumble:write:hook-two", "updated")
      window.dispatchEvent(new StorageEvent("storage", { key: "tumble:write:hook-two" }))
    })
    expect(result.current).toBe("updated")
    act(() => {
      window.localStorage.removeItem("tumble:write:hook-two")
      window.dispatchEvent(new Event("focus"))
    })
    expect(result.current).toBeNull()
  })

  it("dismisses outside boundaries using current callbacks and unsubscribes when closed", () => {
    const inside = document.createElement("button")
    document.body.append(inside)
    const boundary = { current: inside }
    const first = vi.fn()
    const latest = vi.fn()
    function Probe({ open, close }: { open: boolean; close: () => void }) {
      useDismissal({
        open,
        boundaries: [boundary],
        onClose: close,
        resize: true,
        scroll: true,
        focusOutside: true,
      })
      return <span>Surface</span>
    }
    const view = render(<Probe open close={first} />)
    fireEvent.pointerDown(inside)
    expect(first).not.toHaveBeenCalled()
    view.rerender(<Probe open close={latest} />)
    fireEvent.pointerDown(document.body)
    expect(latest).toHaveBeenCalledTimes(1)
    expect(first).not.toHaveBeenCalled()
    view.rerender(<Probe open={false} close={latest} />)
    fireEvent.resize(window)
    fireEvent.focusIn(document.body)
    expect(latest).toHaveBeenCalledTimes(1)
    expect(screen.getByText("Surface")).toBeInTheDocument()
    inside.remove()
  })
})
