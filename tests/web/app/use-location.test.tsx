import { act, cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { navigate, useLocation } from "../../../apps/web/src/app/use-location"

function LocationProbe() {
  return <output>{useLocation()}</output>
}

afterEach(() => {
  cleanup()
  window.history.replaceState(null, "", "/")
})

describe("browser navigation", () => {
  it("tracks app navigation and popstate without component effects", () => {
    render(<LocationProbe />)
    act(() => navigate("/e/one/root"))
    expect(screen.getByText("/e/one/root")).toBeInTheDocument()

    act(() => {
      window.history.replaceState(null, "", "/e/one/ancestor")
      window.dispatchEvent(new PopStateEvent("popstate"))
    })
    expect(screen.getByText("/e/one/ancestor")).toBeInTheDocument()
  })
})

it("preserves share grants and answer targets in search navigation", async () => {
  const { explorationPath, parseRoute } = await import("../../../apps/web/src/app/navigation")
  const path = explorationPath("exploration", "branch", "shared-capability", "saved-answer")
  expect(path).toBe("/e/exploration/branch#share=shared-capability&turn=saved-answer")
  expect(parseRoute(path)).toMatchObject({
    explorationId: "exploration",
    nodeId: "branch",
    share: "shared-capability",
    turnId: "saved-answer",
  })
})
