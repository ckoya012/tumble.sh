import { act, cleanup, render, renderHook, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import {
  createSummary,
  fetchSummary,
  fetchSketchboard,
  saveSketchboard,
  type LearningSummary,
  type SketchBoard,
} from "../../../../apps/web/src/shared/lib/api"
import { SummaryActivity } from "../../../../apps/web/src/features/learning/summary/ExplorationSummary"
import { useSummary } from "../../../../apps/web/src/features/learning/summary/use-summary"
import { useSketchboard } from "../../../../apps/web/src/features/learning/sketchboard/use-sketchboard"

vi.mock("../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../apps/web/src/shared/lib/api")>()),
  createSummary: vi.fn(),
  fetchSummary: vi.fn(),
  fetchSketchboard: vi.fn(),
  saveSketchboard: vi.fn(),
}))
const summary: LearningSummary = {
  id: "summary-one",
  created_at: "2026-01-01T12:00:00Z",
  stale: false,
  total_answers: 0,
  shortened: false,
  content: { concepts: [{ text: "Saved recap", sources: [] }], connections: [], next_steps: [] },
  sources: [],
}
const empty: SketchBoard = {
  revision: 0,
  document: { strokes: [], focus: "", interpretation: "" },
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
beforeEach(() => vi.resetAllMocks())
afterEach(cleanup)

it("resets the summary session immediately when its exploration changes", async () => {
  vi.mocked(fetchSummary)
    .mockResolvedValueOnce(summary)
    .mockImplementationOnce(() => new Promise(() => {}))
  const { rerender, unmount } = render(<SummaryActivity explorationId="one" token="owner" />)
  await screen.findByText("Saved recap")
  rerender(<SummaryActivity explorationId="two" token="owner" />)
  expect(screen.queryByText("Saved recap")).not.toBeInTheDocument()
  expect(screen.getByText("Loading summary…")).toBeInTheDocument()
  const signal = vi.mocked(fetchSummary).mock.calls[1][2]!
  unmount()
  expect(signal.aborted).toBe(true)
})

it("aborts a generated summary on unmount and suppresses its late focus notification", async () => {
  vi.mocked(fetchSummary).mockResolvedValue(null)
  let resolve!: (value: LearningSummary) => void
  vi.mocked(createSummary).mockImplementation(
    () =>
      new Promise((finish) => {
        resolve = finish
      }),
  )
  const onGenerated = vi.fn()
  const { result, unmount } = renderHook(() => useSummary("one", "owner", onGenerated))
  await waitFor(() => expect(result.current.loading).toBe(false))
  let generated!: Promise<void>
  act(() => {
    generated = result.current.generate()
  })
  const signal = vi.mocked(createSummary).mock.calls[0][2]!
  unmount()
  expect(signal.aborted).toBe(true)
  await act(async () => {
    resolve(summary)
    await generated
  })
  expect(onGenerated).not.toHaveBeenCalled()
})

it("notifies dirty changes during the action and removes the unload warning after save", async () => {
  vi.mocked(fetchSketchboard).mockResolvedValue(empty)
  const changed = { ...empty.document, focus: "A revised diagram" }
  vi.mocked(saveSketchboard).mockResolvedValue({ ...empty, revision: 1, document: changed })
  const onDirty = vi.fn()
  const { result, unmount } = renderHook(() =>
    useSketchboard("one", "owner", onDirty, vi.fn(), vi.fn()),
  )
  await waitFor(() => expect(result.current.loading).toBe(false))
  act(() => {
    result.current.change(changed)
    expect(onDirty).toHaveBeenLastCalledWith(true)
  })
  const dirtyUnload = new Event("beforeunload", { cancelable: true })
  window.dispatchEvent(dirtyUnload)
  expect(dirtyUnload.defaultPrevented).toBe(true)
  await act(async () => result.current.perform("save"))
  expect(onDirty).toHaveBeenLastCalledWith(false)
  const cleanUnload = new Event("beforeunload", { cancelable: true })
  window.dispatchEvent(cleanUnload)
  expect(cleanUnload.defaultPrevented).toBe(false)
  expect(result.current.document).toEqual(changed)
  unmount()
  expect(onDirty).toHaveBeenLastCalledWith(false)
})

it("aborts sketch saves on unmount without accepting a delayed document", async () => {
  vi.mocked(fetchSketchboard).mockResolvedValue(empty)
  let resolve!: (value: SketchBoard) => void
  vi.mocked(saveSketchboard).mockImplementation(
    () =>
      new Promise((finish) => {
        resolve = finish
      }),
  )
  const onDirty = vi.fn()
  const { result, unmount } = renderHook(() =>
    useSketchboard("one", "owner", onDirty, vi.fn(), vi.fn()),
  )
  await waitFor(() => expect(result.current.loading).toBe(false))
  act(() => result.current.change({ ...empty.document, focus: "Unsaved" }))
  let saved!: Promise<void>
  act(() => {
    saved = result.current.perform("save")
  })
  const signal = vi.mocked(saveSketchboard).mock.calls[0][4]!
  unmount()
  expect(signal.aborted).toBe(true)
  await act(async () => {
    resolve(empty)
    await saved
  })
  expect(onDirty).toHaveBeenLastCalledWith(false)
})
