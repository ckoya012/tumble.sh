import { StrictMode, type ReactNode } from "react"
import { act, cleanup, renderHook, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import type { SketchBoard } from "../../../../../apps/web/src/shared/lib/api"
import { useSketchboard } from "../../../../../apps/web/src/features/learning/sketchboard/use-sketchboard"
import { deferred } from "../../../support/test-utils"

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const board: SketchBoard = {
  revision: 1,
  document: { strokes: [], focus: "Saved", interpretation: "An explanation" },
  recognition: null,
  recognition_stale: false,
  assessment: null,
  assessment_stale: false,
  assessment_sources: [],
  assessment_total_answers: 0,
  assessment_shortened: false,
  vision_available: false,
  vision_provider: null,
  assessment_available: true,
  updated_at: null,
}

it("reloads after an initial failure and retains local work on a conflicting save", async () => {
  let reads = 0
  const save = deferred<Response>()
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    if (init.method === "PUT") return save.promise
    return ++reads === 1
      ? Response.json({ error: "Offline" }, { status: 503 })
      : Response.json(board)
  })
  const { result } = renderHook(() =>
    useSketchboard(
      "exp",
      "owner",
      undefined,
      () => {},
      () => {},
    ),
  )
  await waitFor(() => expect(result.current.loading).toBe(false))
  expect(result.current.error).toBe("Offline")
  await act(async () => {
    await result.current.reload()
  })
  expect(result.current.board).toEqual(board)
  expect(result.current.error).toBeNull()
  act(() => {
    result.current.change({ ...board.document, focus: "Local drawing" })
  })
  let pending = Promise.resolve()
  act(() => {
    pending = result.current.perform("save")
    void result.current.reload()
  })
  expect(result.current.busy).toBe("save")
  expect(result.current.loading).toBe(false)
  expect(reads).toBe(2)
  await act(async () => {
    save.resolve(Response.json({ error: "Revision changed" }, { status: 409 }))
    await pending
  })
  expect(result.current.document.focus).toBe("Local drawing")
  expect(result.current.dirty).toBe(true)
  expect(result.current.conflict).toBe(true)
  expect(result.current.busy).toBeNull()
})

it("ignores a late initial load after StrictMode restarts the session", async () => {
  const requests: {
    signal: AbortSignal | null | undefined
    response: ReturnType<typeof deferred<Response>>
  }[] = []
  vi.stubGlobal("fetch", (_url: string, init: RequestInit) => {
    const response = deferred<Response>()
    requests.push({ signal: init.signal, response })
    return response.promise
  })
  const wrapper = ({ children }: { children: ReactNode }) => <StrictMode>{children}</StrictMode>
  const { result } = renderHook(
    () =>
      useSketchboard(
        "exp",
        "owner",
        undefined,
        () => {},
        () => {},
      ),
    { wrapper },
  )
  expect(requests).toHaveLength(2)
  expect(requests[0].signal?.aborted).toBe(true)
  await act(async () => {
    requests[1].response.resolve(Response.json(board))
  })
  await waitFor(() => expect(result.current.loading).toBe(false))
  await act(async () => {
    requests[0].response.resolve(Response.json({ ...board, revision: 0 }))
  })
  expect(result.current.board?.revision).toBe(1)
})
