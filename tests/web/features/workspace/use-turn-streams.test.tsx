import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { useState } from "react"
import { afterEach, expect, it, vi } from "vitest"
import type { ExplorationData } from "../../../../apps/web/src/shared/lib/api"
import { useTurnStreams } from "../../../../apps/web/src/features/workspace/use-turn-streams"

const initial: ExplorationData = {
  exploration: { id: "e", title: "Topic", root_node_id: "n", created_at: "2026-01-01" },
  can_write: true,
  nodes: [
    {
      id: "n",
      exploration_id: "e",
      parent_id: null,
      title: "Topic",
      depth: 0,
      created_at: "2026-01-01",
      turns: [
        {
          id: "original",
          node_id: "n",
          prompt: "Old prompt",
          response: "Preserved answer",
          status: "completed",
          error: null,
          created_at: "2026-01-01",
          completed_at: "2026-01-01",
        },
      ],
    },
  ],
}
function useHarness(onError = vi.fn()) {
  const [data, setData] = useState(initial)
  return { data, ...useTurnStreams("e", "owner", setData, onError) }
}
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

it("reuses the exact revision action after losing the response before start", async () => {
  const fetch = vi
    .fn()
    .mockRejectedValueOnce(new TypeError("Network disconnected"))
    .mockResolvedValueOnce(
      new Response(
        'event: start\ndata: {"turn_id":"replacement"}\n\nevent: text\ndata: {"text":"New answer"}\n\nevent: done\ndata: {"turn_id":"replacement"}\n\n',
      ),
    )
  vi.stubGlobal("fetch", fetch)
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Changed prompt", "original"))
  await waitFor(() => expect(result.current.data.nodes[0].turns[0].status).toBe("failed"))
  const pending = result.current.data.nodes[0].turns[0]
  expect(pending.id).toMatch(/^pending-/)
  expect(pending.revises_turn_id).toBe("original")
  act(() => result.current.startTurn(result.current.data.nodes[0], pending.prompt, pending.id))
  await waitFor(() => expect(result.current.data.nodes[0].turns[0].status).toBe("completed"))
  expect(fetch.mock.calls[0][0]).toBe("/api/explorations/e/nodes/n/turns/original/revise")
  expect(fetch.mock.calls[1][0]).toBe(fetch.mock.calls[0][0])
  expect(fetch.mock.calls[1][1].headers["Idempotency-Key"]).toBe(
    fetch.mock.calls[0][1].headers["Idempotency-Key"],
  )
  expect(result.current.data.nodes[0].turns[0].id).toBe("replacement")
})

it("restores a rejected revision without destroying the previous visible answer", async () => {
  const onError = vi.fn()
  vi.stubGlobal(
    "fetch",
    vi.fn(() => Promise.resolve(new Response('{"error":"Invalid request"}', { status: 422 }))),
  )
  const { result } = renderHook(() => useHarness(onError))
  act(() => result.current.startTurn(result.current.data.nodes[0], "Changed prompt", "original"))
  await waitFor(() => expect(onError).toHaveBeenCalledWith("Invalid request"))
  expect(result.current.data.nodes[0].turns[0]).toEqual(initial.nodes[0].turns[0])
})

it("aborts owned requests when the workspace unmounts", async () => {
  let signal: AbortSignal | undefined
  vi.stubGlobal(
    "fetch",
    vi.fn((_url, init: RequestInit) => {
      signal = init.signal as AbortSignal
      return new Promise<Response>((_resolve, reject) =>
        signal!.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError"))),
      )
    }),
  )
  const { result, unmount } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Follow up"))
  expect(signal?.aborted).toBe(false)
  unmount()
  await act(async () => {
    await Promise.resolve()
  })
  expect(signal?.aborted).toBe(true)
})

it("keeps a known interrupted attempt running for authoritative polling and flushes partial text", async () => {
  vi.stubGlobal(
    "fetch",
    vi
      .fn()
      .mockResolvedValue(
        new Response(
          'event: start\ndata: {"turn_id":"saved"}\n\nevent: text\ndata: {"text":"Partial answer"}\n\n',
        ),
      ),
  )
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Follow up"))
  await waitFor(() => expect(result.current.controllers.current.has("n")).toBe(false))
  const turn = result.current.data.nodes[0].turns[1]
  expect(turn).toMatchObject({
    id: "saved",
    response: "Partial answer",
    status: "running",
    error: null,
  })
  expect(result.current.announcement).toBe('Checking the saved response in "Topic".')
})

it("keeps a known stopped attempt eligible for polling instead of assuming cancellation won", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn((_url, init: RequestInit) =>
      Promise.resolve(
        new Response(
          new ReadableStream({
            start(controller) {
              controller.enqueue(
                new TextEncoder().encode('event: start\ndata: {"turn_id":"saved"}\n\n'),
              )
              init.signal!.addEventListener("abort", () =>
                controller.error(new DOMException("Aborted", "AbortError")),
              )
            },
          }),
        ),
      ),
    ),
  )
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Follow up"))
  await waitFor(() => expect(result.current.data.nodes[0].turns[1].id).toBe("saved"))
  act(() => result.current.controllers.current.get("n")!.abort())
  await waitFor(() => expect(result.current.controllers.current.has("n")).toBe(false))
  expect(result.current.data.nodes[0].turns[1].status).toBe("running")
})

it("does not downgrade a completed attempt when the transport fails after done", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue(
      new Response(
        new ReadableStream({
          start(controller) {
            controller.enqueue(
              new TextEncoder().encode(
                'event: start\ndata: {"turn_id":"saved"}\n\nevent: text\ndata: {"text":"Complete"}\n\nevent: done\ndata: {"turn_id":"saved"}\n\n',
              ),
            )
          },
          pull(controller) {
            controller.error(new TypeError("Connection lost"))
          },
        }),
      ),
    ),
  )
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Follow up"))
  await waitFor(() => expect(result.current.controllers.current.has("n")).toBe(false))
  expect(result.current.data.nodes[0].turns[1]).toMatchObject({
    id: "saved",
    response: "Complete",
    status: "completed",
  })
  expect(result.current.announcement).toBe('Response complete in "Topic".')
})

it("retains the original answer during an uncertain revision and clears the overlay only on saved start", async () => {
  let reject!: (error: Error) => void
  vi.stubGlobal(
    "fetch",
    vi.fn(
      () =>
        new Promise<Response>((_resolve, rejectFetch) => {
          reject = rejectFetch
        }),
    ),
  )
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Changed prompt", "original"))
  expect(result.current.data.nodes[0].turns[0].optimistic_previous).toEqual(
    initial.nodes[0].turns[0],
  )
  await act(async () => reject(new TypeError("Response lost")))
  const uncertain = result.current.data.nodes[0].turns[0]
  expect(uncertain.status).toBe("failed")
  expect(uncertain.optimistic_previous?.response).toBe("Preserved answer")
  vi.stubGlobal(
    "fetch",
    vi
      .fn()
      .mockResolvedValue(
        new Response(
          'event: start\ndata: {"turn_id":"replacement"}\n\nevent: text\ndata: {"text":"Replacement"}\n\nevent: done\ndata: {"turn_id":"replacement"}\n\n',
        ),
      ),
  )
  act(() => result.current.startTurn(result.current.data.nodes[0], uncertain.prompt, uncertain.id))
  await waitFor(() => expect(result.current.data.nodes[0].turns[0].status).toBe("completed"))
  expect(result.current.data.nodes[0].turns[0].optimistic_previous).toBeUndefined()
})

it("restores the original answer if an uncertain revision retry is definitively rejected", async () => {
  const fetch = vi
    .fn()
    .mockRejectedValueOnce(new TypeError("Response lost"))
    .mockResolvedValueOnce(new Response('{"error":"Context changed"}', { status: 409 }))
  vi.stubGlobal("fetch", fetch)
  const onError = vi.fn()
  const { result } = renderHook(() => useHarness(onError))
  act(() => result.current.startTurn(result.current.data.nodes[0], "Changed prompt", "original"))
  await waitFor(() => expect(result.current.data.nodes[0].turns[0].status).toBe("failed"))
  const pending = result.current.data.nodes[0].turns[0]
  act(() => result.current.startTurn(result.current.data.nodes[0], pending.prompt, pending.id))
  await waitFor(() => expect(onError).toHaveBeenCalledWith("Context changed"))
  expect(result.current.data.nodes[0].turns[0]).toEqual(initial.nodes[0].turns[0])
})

it("keeps done annotation metadata without delaying or rewriting the answer", async () => {
  vi.stubGlobal(
    "fetch",
    vi
      .fn()
      .mockResolvedValue(
        new Response(
          'event: start\ndata: {"turn_id":"saved"}\n\nevent: text\ndata: {"text":"Cilium uses eBPF."}\n\nevent: done\ndata: {"turn_id":"saved","concept_annotations":["eBPF"],"concept_annotation_status":"pending"}\n\n',
        ),
      ),
  )
  const { result } = renderHook(() => useHarness())
  act(() => result.current.startTurn(result.current.data.nodes[0], "Explain networking"))
  await waitFor(() => expect(result.current.controllers.current.has("n")).toBe(false))
  expect(result.current.data.nodes[0].turns[1]).toMatchObject({
    response: "Cilium uses eBPF.",
    status: "completed",
    concept_annotations: ["eBPF"],
    concept_annotation_status: "pending",
  })
})
