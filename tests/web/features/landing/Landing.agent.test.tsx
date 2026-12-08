import { act, cleanup, render, screen } from "@testing-library/react"
import { createAgent } from "@ui-sdk/react/agent"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { Landing } from "../../../../apps/web/src/features/landing/Landing"

vi.mock("../../../../apps/web/src/features/landing/WhatsNew", () => ({ WhatsNew: () => null }))

let approve = false
const agent = createAgent({ allow: (step) => !step.confirm || approve })

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
})

afterEach(() => {
  cleanup()
  approve = false
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it("exposes named composer controls and syncs agent edits with submission state", async () => {
  render(<Landing />)
  const entries = agent.snapshot().filter((entry) => !entry.offPage && entry.component !== "more")
  for (const entry of entries) expect(entry.label).toBeTruthy()
  const labels = entries.map((entry) => entry.label)
  for (const label of ["What do you want to understand?", "Start learning"]) {
    expect(labels).toContain(label)
  }
  await act(async () => {
    expect(
      (
        await agent.act({
          steps: [
            {
              ref: "What do you want to understand?",
              action: "setValue",
              args: ["How do batteries work?"],
            },
          ],
        })
      ).ok,
    ).toBe(true)
  })
  expect(screen.getByLabelText("What do you want to understand?")).toHaveValue(
    "How do batteries work?",
  )
  expect(screen.getByText("22 / 500")).toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Start learning" })).toBeEnabled()
  await act(async () => {
    await agent.act({
      steps: [
        { ref: "What do you want to understand?", action: "setValue", args: ["x".repeat(501)] },
      ],
    })
  })
  expect(screen.getByLabelText("What do you want to understand?")).toHaveValue(
    "How do batteries work?",
  )
  const fetch = vi.fn(() => new Promise<Response>(() => {}))
  vi.stubGlobal("fetch", fetch)
  expect((await agent.act({ steps: [{ ref: "Start learning", action: "press" }] })).ok).toBe(false)
  expect(fetch).not.toHaveBeenCalled()
  approve = true
  await act(async () => {
    expect((await agent.act({ steps: [{ ref: "Start learning", action: "press" }] })).ok).toBe(true)
  })
  expect(fetch).toHaveBeenCalledOnce()
})
