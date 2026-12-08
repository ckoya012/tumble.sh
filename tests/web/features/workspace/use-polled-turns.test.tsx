import { useState } from "react"
import { act, cleanup, renderHook } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import type { ExplorationData, Turn } from "../../../../apps/web/src/shared/lib/api"
import { usePolledTurns } from "../../../../apps/web/src/features/workspace/use-polled-turns"

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const saved: Turn = {
  id: "turn",
  node_id: "node",
  prompt: "Question",
  response: "Saved partial",
  status: "running",
  error: null,
  created_at: "2026-01-01",
  completed_at: null,
}
const initial: ExplorationData = {
  exploration: { id: "exp", root_node_id: "node", title: "Topic", created_at: "2026-01-01" },
  can_write: true,
  nodes: [
    {
      id: "node",
      exploration_id: "exp",
      parent_id: null,
      title: "Topic",
      depth: 0,
      created_at: "2026-01-01",
      turns: [saved],
    },
  ],
}
const key = JSON.stringify([{ node: "node", turn: "turn" }])
const keepLocal = (old: Turn, _fresh: Turn) => old
const acceptSaved = (_old: Turn, fresh: Turn) => fresh

it("preserves local state when polling loses ownership, then accepts an eligible saved update", async () => {
  vi.useFakeTimers()
  vi.stubGlobal("fetch", async () =>
    Response.json({ ...saved, response: "Completed answer", status: "completed" }),
  )
  const { result, rerender } = renderHook(
    ({ merge }) => {
      const [data, setData] = useState(initial)
      usePolledTurns(key, "exp", "owner", null, setData, null, merge)
      return data
    },
    { initialProps: { merge: keepLocal } },
  )

  await act(async () => {
    await vi.advanceTimersByTimeAsync(2500)
  })
  expect(result.current).toBe(initial)
  expect(result.current.nodes[0].turns[0].response).toBe("Saved partial")

  rerender({ merge: acceptSaved })
  await act(async () => {
    await vi.advanceTimersByTimeAsync(2500)
  })
  expect(result.current.nodes[0].turns[0]).toMatchObject({
    response: "Completed answer",
    status: "completed",
  })
})
