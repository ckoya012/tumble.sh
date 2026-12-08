import { StrictMode, useState, type ReactNode } from "react"
import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import {
  fetchNodeTurns,
  type ExplorationData,
  type Turn,
} from "../../../../apps/web/src/shared/lib/api"
import { pendingStarts } from "../../../../apps/web/src/app/navigation"
import { useWorkspaceTurns } from "../../../../apps/web/src/features/workspace/use-workspace-turns"

const streams = vi.hoisted(() => ({
  startTurn: vi.fn(),
  controllers: { current: new Map<string, AbortController>() },
  announcement: "",
}))
vi.mock("../../../../apps/web/src/features/workspace/use-turn-streams", () => ({
  useTurnStreams: () => streams,
}))
vi.mock("../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../apps/web/src/shared/lib/api")>()),
  fetchNodeTurns: vi.fn(),
}))
const initial: ExplorationData = {
  exploration: { id: "e", root_node_id: "root", title: "Topic", created_at: "2026-01-01" },
  can_write: true,
  nodes: [
    {
      id: "root",
      exploration_id: "e",
      parent_id: null,
      title: "Topic",
      depth: 0,
      created_at: "2026-01-01",
      turns: [],
      turns_loaded: false,
    },
  ],
}
function useHarness({
  blocked = false,
  share = null,
  loaded = false,
}: {
  blocked?: boolean
  share?: string | null
  loaded?: boolean
}) {
  const [data, setData] = useState<ExplorationData>(() => ({
    ...initial,
    nodes: [{ ...initial.nodes[0], turns_loaded: loaded }],
  }))
  return useWorkspaceTurns(data, setData, "root", data.nodes, "owner", share, blocked, vi.fn())
}
beforeEach(() => {
  streams.startTurn.mockReset()
  streams.controllers.current.clear()
  vi.mocked(fetchNodeTurns).mockReset()
  streams.startTurn.mockImplementation((node) => {
    streams.controllers.current.set(node.id, new AbortController())
  })
})
afterEach(() => {
  cleanup()
  pendingStarts.delete("root")
  streams.controllers.current.clear()
})

it("waits for saved history and starts an empty root only once under StrictMode", async () => {
  let resolve!: (turns: Turn[]) => void
  vi.mocked(fetchNodeTurns).mockImplementation(
    () =>
      new Promise<Turn[]>((finish) => {
        resolve = finish
      }),
  )
  pendingStarts.set("root", "Start this question")
  const wrapper = ({ children }: { children: ReactNode }) => <StrictMode>{children}</StrictMode>
  renderHook(() => useHarness({}), { wrapper })
  expect(streams.startTurn).not.toHaveBeenCalled()
  await act(async () => resolve([]))
  await waitFor(() => expect(streams.startTurn).toHaveBeenCalledTimes(1))
  expect(streams.startTurn).toHaveBeenCalledWith(
    expect.objectContaining({ id: "root" }),
    "Start this question",
  )
  expect(pendingStarts.has("root")).toBe(false)
})

it("keeps the queued start while blocked and never starts from a shared route", () => {
  pendingStarts.set("root", "Queued question")
  const { rerender } = renderHook(useHarness, {
    initialProps: { loaded: true, blocked: true, share: null as string | null },
  })
  expect(streams.startTurn).not.toHaveBeenCalled()
  expect(pendingStarts.has("root")).toBe(true)
  rerender({ loaded: true, blocked: false, share: "shared" })
  expect(streams.startTurn).not.toHaveBeenCalled()
  rerender({ loaded: true, blocked: false, share: null })
  expect(streams.startTurn).toHaveBeenCalledTimes(1)
})

it("does not duplicate an already-hydrated root start during StrictMode replay", () => {
  const wrapper = ({ children }: { children: ReactNode }) => <StrictMode>{children}</StrictMode>
  renderHook(() => useHarness({ loaded: true }), { wrapper })
  expect(fetchNodeTurns).not.toHaveBeenCalled()
  expect(streams.startTurn).toHaveBeenCalledTimes(1)
})
