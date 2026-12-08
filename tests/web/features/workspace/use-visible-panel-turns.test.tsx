import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { useState } from "react"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import {
  fetchNodeTurns,
  type ExplorationData,
  type Turn,
} from "../../../../apps/web/src/shared/lib/api"
import { useVisiblePanelTurns } from "../../../../apps/web/src/features/workspace/use-visible-panel-turns"

vi.mock("../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../apps/web/src/shared/lib/api")>()),
  fetchNodeTurns: vi.fn(),
}))
const initial: ExplorationData = {
  exploration: { id: "e", root_node_id: "root", title: "Topic", created_at: "2026-01-01" },
  can_write: true,
  nodes: ["root", "child"].map((id, index) => ({
    id,
    exploration_id: "e",
    parent_id: index ? "root" : null,
    title: id,
    depth: index,
    created_at: "2026-01-01",
    turns: [],
    turns_loaded: false,
  })),
}
function useHarness({ ids, token }: { ids: string[]; token: string }) {
  const [data, setData] = useState(initial)
  const history = useVisiblePanelTurns("e", data.nodes, ids, token, null, setData)
  return { data, ...history }
}
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (cause: Error) => void
  const promise = new Promise<T>((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}
beforeEach(() => vi.mocked(fetchNodeTurns).mockReset())
afterEach(cleanup)

it("commits a fast panel without restarting or aborting its slower sibling", async () => {
  const root = deferred<Turn[]>()
  const child = deferred<Turn[]>()
  vi.mocked(fetchNodeTurns).mockImplementation((_id, node) =>
    node === "root" ? root.promise : child.promise,
  )
  const { result } = renderHook(useHarness, {
    initialProps: { ids: ["root", "child"], token: "owner" },
  })
  expect(fetchNodeTurns).toHaveBeenCalledTimes(2)
  const childSignal = vi.mocked(fetchNodeTurns).mock.calls[1][4]
  await act(async () => root.resolve([]))
  expect(result.current.data.nodes[0].turns_loaded).toBe(true)
  expect(result.current.data.nodes[1].turns_loaded).toBe(false)
  expect(childSignal?.aborted).toBe(false)
  expect(fetchNodeTurns).toHaveBeenCalledTimes(2)
  await act(async () => child.resolve([]))
  expect(result.current.data.nodes.every((node) => node.turns_loaded)).toBe(true)
})

it("keeps failures visible until retry and does not retry them when a sibling completes", async () => {
  const root = deferred<Turn[]>()
  const child = deferred<Turn[]>()
  vi.mocked(fetchNodeTurns).mockImplementation((_id, node) =>
    node === "root" ? root.promise : child.promise,
  )
  const { result } = renderHook(useHarness, {
    initialProps: { ids: ["root", "child"], token: "owner" },
  })
  await act(async () => root.reject(new Error("Offline")))
  await waitFor(() => expect(result.current.errors.root).toBe("Offline"))
  await act(async () => child.resolve([]))
  expect(fetchNodeTurns).toHaveBeenCalledTimes(2)
  vi.mocked(fetchNodeTurns).mockResolvedValue([])
  act(() => result.current.retry())
  await waitFor(() => expect(result.current.data.nodes[0].turns_loaded).toBe(true))
  expect(fetchNodeTurns).toHaveBeenCalledTimes(3)
  expect(result.current.errors.root).toBeUndefined()
})

it("aborts hidden panels and old credentials, and ignores late responses after unmount", async () => {
  const pending = deferred<Turn[]>()
  vi.mocked(fetchNodeTurns).mockReturnValue(pending.promise)
  const { result, rerender, unmount } = renderHook(useHarness, {
    initialProps: { ids: ["root", "child"], token: "owner" },
  })
  const [root, child] = vi.mocked(fetchNodeTurns).mock.calls.map((call) => call[4]!)
  rerender({ ids: ["child"], token: "owner" })
  expect(root.aborted).toBe(true)
  expect(child.aborted).toBe(false)
  rerender({ ids: ["child"], token: "rotated" })
  expect(child.aborted).toBe(true)
  expect(fetchNodeTurns).toHaveBeenCalledTimes(3)
  const last = vi.mocked(fetchNodeTurns).mock.calls[2][4]!
  unmount()
  expect(last.aborted).toBe(true)
  await act(async () => pending.resolve([]))
  expect(result.current.data.nodes.every((node) => node.turns_loaded === false)).toBe(true)
})
