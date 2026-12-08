import { StrictMode, type ReactNode } from "react"
import { cleanup, renderHook, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import {
  freshExploration,
  forgetFreshExploration,
  rememberFreshExploration,
} from "../../../../apps/web/src/features/workspace/fresh-exploration"
import { useExploration } from "../../../../apps/web/src/features/workspace/use-exploration"
import type { CreatedExploration, ExplorationData } from "../../../../apps/web/src/shared/lib/api"

const data: ExplorationData = {
  exploration: { id: "new", title: "Topic", root_node_id: "root", created_at: "2026-01-01" },
  can_write: true,
  nodes: [
    {
      id: "root",
      exploration_id: "new",
      parent_id: null,
      title: "Topic",
      depth: 0,
      created_at: "2026-01-01",
      turns: [],
      turns_loaded: true,
      turn_count: 0,
    },
  ],
}
const created: CreatedExploration = {
  exploration_id: "new",
  root_node_id: "root",
  write_token: "private-owner",
  bootstrap: data,
}
afterEach(() => {
  cleanup()
  forgetFreshExploration("new")
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it("uses fresh authorized bootstrap in StrictMode without either redundant read, then authorizes remounts", async () => {
  rememberFreshExploration(created)
  const fetch = vi.fn(() => Promise.resolve(new Response(JSON.stringify(data))))
  vi.stubGlobal("fetch", fetch)
  const wrapper = ({ children }: { children: ReactNode }) => <StrictMode>{children}</StrictMode>
  const { result, unmount } = renderHook(() => useExploration("new", "private-owner", null), {
    wrapper,
  })
  expect(result.current).toEqual({ status: "ready", data, error: null })
  expect(fetch).not.toHaveBeenCalled()
  unmount()
  const reopened = renderHook(() => useExploration("new", "private-owner", null))
  await waitFor(() => expect(reopened.result.current.status).toBe("ready"))
  expect(fetch).toHaveBeenCalledTimes(1)
})

it("never bootstraps share links, other capabilities, or another exploration", () => {
  rememberFreshExploration(created)
  expect(freshExploration("new", "private-owner", "share-token")).toBeNull()
  expect(freshExploration("new", "other-owner", null)).toBeNull()
  expect(freshExploration("other", "private-owner", null)).toBeNull()
  expect(freshExploration("new", null, null)).toBeNull()
})

it("expires bootstrap, ignores nonempty/incomplete hydration and supports older creation responses", () => {
  const now = Date.now()
  vi.spyOn(Date, "now").mockReturnValue(now)
  rememberFreshExploration(created)
  vi.mocked(Date.now).mockReturnValue(now + 60_001)
  expect(freshExploration("new", "private-owner", null)).toBeNull()
  rememberFreshExploration({
    ...created,
    bootstrap: { ...data, nodes: [{ ...data.nodes[0], turns_loaded: false }] },
  })
  expect(freshExploration("new", "private-owner", null)).toBeNull()
  const nonemptyRoot = {
    ...data.nodes[0],
    turns: [
      {
        id: "saved",
        node_id: "root",
        prompt: "Topic",
        response: "Saved answer",
        status: "completed" as const,
        error: null,
        created_at: "2026-01-01",
        completed_at: "2026-01-01",
      },
    ],
  }
  rememberFreshExploration({ ...created, bootstrap: { ...data, nodes: [nonemptyRoot] } })
  expect(freshExploration("new", "private-owner", null)).toBeNull()
  rememberFreshExploration({ ...created, bootstrap: undefined })
  expect(freshExploration("new", "private-owner", null)).toBeNull()
})

it("revalidates after capability changes rather than resurrecting the initial bootstrap", async () => {
  rememberFreshExploration(created)
  const fetch = vi.fn(() => Promise.resolve(new Response(JSON.stringify(data))))
  vi.stubGlobal("fetch", fetch)
  const { result, rerender } = renderHook(({ token }) => useExploration("new", token, null), {
    initialProps: { token: "private-owner" },
  })
  expect(result.current.status).toBe("ready")
  rerender({ token: "rotated-owner" })
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1))
  rerender({ token: "private-owner" })
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
})
