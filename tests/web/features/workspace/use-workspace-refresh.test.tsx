import { jsonResponse as json } from "../../support/test-utils"
import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { useRef, useState } from "react"
import { afterEach, expect, it, vi } from "vitest"
import type { ExplorationData, Turn } from "../../../../apps/web/src/shared/lib/api"
import { useWorkspaceRefresh } from "../../../../apps/web/src/features/workspace/use-workspace-refresh"
import { mutationKey } from "../../../../apps/web/src/shared/lib/storage"

const turn: Turn = {
  id: "old",
  node_id: "n",
  prompt: "Question",
  response: "Old answer",
  status: "completed",
  error: null,
  created_at: "2026-01-01",
  completed_at: "2026-01-01",
}
const initial: ExplorationData = {
  exploration: { id: "e", root_node_id: "n", title: "Topic", created_at: "2026-01-01" },
  can_write: true,
  nodes: [
    {
      id: "n",
      exploration_id: "e",
      parent_id: null,
      title: "Topic",
      depth: 0,
      created_at: "2026-01-01",
      turns_loaded: true,
      turns: [turn],
    },
  ],
}

function useHarness() {
  const [data, setData] = useState(initial)
  const controllers = useRef(new Map<string, AbortController>())
  const [onError] = useState(() => vi.fn())
  useWorkspaceRefresh(data, "owner", null, ["n"], controllers, setData, onError)
  return { data, setData, controllers, onError }
}
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

it("refreshes visible answers and new branches on focus without loading hidden histories", async () => {
  const fetch = vi.fn((url: string) =>
    Promise.resolve(
      json(
        url.endsWith("?metadata=true")
          ? {
              ...initial,
              nodes: [
                { ...initial.nodes[0], turns: [], turns_loaded: false },
                {
                  ...initial.nodes[0],
                  id: "child",
                  parent_id: "n",
                  title: "New branch",
                  turns: [],
                  turns_loaded: false,
                },
              ],
            }
          : [{ ...turn, id: "new", response: "New saved answer" }],
      ),
    ),
  )
  vi.stubGlobal("fetch", fetch)
  const { result } = renderHook(useHarness)
  act(() => window.dispatchEvent(new Event("focus")))
  await waitFor(() =>
    expect(result.current.data.nodes[0].turns[0].response).toBe("New saved answer"),
  )
  expect(result.current.data.nodes[1]).toMatchObject({ title: "New branch", turns_loaded: false })
  expect(fetch.mock.calls.map(([url]) => url)).toEqual([
    "/api/explorations/e?metadata=true",
    "/api/explorations/e/nodes/n/turns",
  ])
})

it("does not replace a locally streaming panel on a cross-tab invalidation", async () => {
  const fetch = vi.fn(() =>
    Promise.resolve(
      json({ ...initial, nodes: [{ ...initial.nodes[0], turns: [], turns_loaded: false }] }),
    ),
  )
  vi.stubGlobal("fetch", fetch)
  const { result } = renderHook(useHarness)
  act(() => {
    result.current.controllers.current.set("n", new AbortController())
    window.dispatchEvent(
      new StorageEvent("storage", { key: mutationKey("e"), newValue: "changed" }),
    )
  })
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1))
  await act(async () => {
    await Promise.resolve()
  })
  expect(result.current.data.nodes[0].turns[0].response).toBe("Old answer")
})

it("keeps an uncertain revision and original answer during refresh", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(() => Promise.resolve(json(initial))),
  )
  const { result } = renderHook(useHarness)
  act(() =>
    result.current.setData({
      ...initial,
      nodes: [
        {
          ...initial.nodes[0],
          turns: [{ ...turn, id: "pending-1", status: "failed", optimistic_previous: turn }],
        },
      ],
    }),
  )
  act(() => window.dispatchEvent(new Event("focus")))
  await act(async () => {
    await Promise.resolve()
    await Promise.resolve()
  })
  expect(result.current.data.nodes[0].turns[0].optimistic_previous).toEqual(turn)
})

it("discards a history refresh that races a local state update", async () => {
  let resolveHistory!: (value: Response) => void
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string) =>
      url.endsWith("?metadata=true")
        ? Promise.resolve(json(initial))
        : new Promise<Response>((resolve) => {
            resolveHistory = resolve
          }),
    ),
  )
  const { result } = renderHook(useHarness)
  act(() => window.dispatchEvent(new Event("focus")))
  await waitFor(() => expect(resolveHistory).toBeDefined())
  act(() =>
    result.current.setData({
      ...initial,
      nodes: [{ ...initial.nodes[0], turns: [{ ...turn, response: "Local newer output" }] }],
    }),
  )
  await act(async () => {
    resolveHistory(json([{ ...turn, response: "Stale refresh" }]))
  })
  expect(result.current.data.nodes[0].turns[0].response).toBe("Local newer output")
})

it("merges changed KB metadata while preserving a locally streaming answer", async () => {
  const fetch = vi.fn(() =>
    Promise.resolve(
      json({
        ...initial,
        exploration: { ...initial.exploration, knowledge_base: "hacker_news" },
        nodes: [{ ...initial.nodes[0], knowledge_base: "general", turns: [], turns_loaded: false }],
      }),
    ),
  )
  vi.stubGlobal("fetch", fetch)
  const { result } = renderHook(useHarness)
  act(() => {
    result.current.controllers.current.set("n", new AbortController())
    window.dispatchEvent(
      new StorageEvent("storage", { key: mutationKey("e"), newValue: "kb-change" }),
    )
  })
  await waitFor(() => expect(result.current.data.exploration.knowledge_base).toBe("hacker_news"))
  expect(result.current.data.nodes[0].knowledge_base).toBe("general")
  expect(result.current.data.nodes[0].turns[0].response).toBe("Old answer")
  expect(fetch).toHaveBeenCalledTimes(1)
})

it("does not overwrite a local KB save with older in-flight metadata", async () => {
  let resolveHistory!: (value: Response) => void
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string) =>
      url.endsWith("?metadata=true")
        ? Promise.resolve(json(initial))
        : new Promise<Response>((resolve) => {
            resolveHistory = resolve
          }),
    ),
  )
  const { result } = renderHook(useHarness)
  act(() => window.dispatchEvent(new Event("focus")))
  await waitFor(() => expect(resolveHistory).toBeDefined())
  act(() =>
    result.current.setData({
      ...initial,
      exploration: { ...initial.exploration, knowledge_base: "hacker_news" },
      nodes: [{ ...initial.nodes[0], knowledge_base: "hacker_news" }],
    }),
  )
  await act(async () => resolveHistory(json([turn])))
  expect(result.current.data.exploration.knowledge_base).toBe("hacker_news")
  expect(result.current.data.nodes[0].knowledge_base).toBe("hacker_news")
})

it("merges cross-tab KB metadata even if another text delta arrives during refresh", async () => {
  let resolveMetadata!: (value: Response) => void
  vi.stubGlobal(
    "fetch",
    vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveMetadata = resolve
        }),
    ),
  )
  const { result } = renderHook(useHarness)
  act(() => {
    result.current.controllers.current.set("n", new AbortController())
    window.dispatchEvent(new Event("focus"))
  })
  act(() =>
    result.current.setData((data) => ({
      ...data,
      nodes: [{ ...data.nodes[0], turns: [{ ...turn, response: "New local stream delta" }] }],
    })),
  )
  await act(async () =>
    resolveMetadata(
      json({
        ...initial,
        nodes: [{ ...initial.nodes[0], knowledge_base: "hacker_news", turns: [] }],
      }),
    ),
  )
  expect(result.current.data.nodes[0].knowledge_base).toBe("hacker_news")
  expect(result.current.data.nodes[0].turns[0].response).toBe("New local stream delta")
})
