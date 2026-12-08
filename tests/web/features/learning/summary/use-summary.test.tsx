import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import type { LearningSummary } from "../../../../../apps/web/src/shared/lib/api"
import { useSummary } from "../../../../../apps/web/src/features/learning/summary/use-summary"

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

it("retains a saved recap after a failed update and admits only one retry at a time", async () => {
  const saved: LearningSummary = {
    id: "summary",
    created_at: "2026-01-01",
    stale: false,
    total_answers: 0,
    shortened: false,
    content: { concepts: [], connections: [], next_steps: [] },
    sources: [],
  }
  let attempts = 0
  let finish: (response: Response) => void = () => {
    throw new Error("Summary retry has not started")
  }
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    if (init.method !== "POST") return Response.json(saved)
    attempts++
    if (attempts === 1) return Response.json({ error: "Temporarily unavailable" }, { status: 503 })
    return new Promise<Response>((resolve) => {
      finish = resolve
    })
  })
  const notifications: string[] = []
  const { result } = renderHook(() =>
    useSummary("exp", "owner", () => {
      notifications.push("generated")
    }),
  )
  await waitFor(() => expect(result.current.loading).toBe(false))
  await act(async () => {
    await result.current.generate()
  })
  expect(result.current.summary).toEqual(saved)
  expect(result.current.error).toBe("Temporarily unavailable")
  expect(result.current.busy).toBe(false)

  let pending: Promise<void> = Promise.resolve()
  act(() => {
    pending = result.current.generate()
    void result.current.generate()
  })
  expect(attempts).toBe(2)
  expect(result.current.busy).toBe(true)
  expect(result.current.error).toBeNull()
  expect(result.current.summary).toEqual(saved)
  await act(async () => {
    finish(Response.json({ ...saved, id: "updated" }))
    await pending
  })
  expect(result.current.summary?.id).toBe("updated")
  expect(result.current.busy).toBe(false)
  expect(notifications).toEqual(["generated"])
})
