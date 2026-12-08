import { act, cleanup, renderHook } from "@testing-library/react"
import { afterEach, expect, it } from "vitest"
import { useRoadmapConversation } from "../../../../apps/web/src/features/roadmaps/use-roadmap-conversation"
import { projectRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/end-to-end-project"
import { saveTopicProgress } from "../../../../apps/web/src/features/roadmaps/roadmap-storage"
import { forgetExploration, rememberToken } from "../../../../apps/web/src/shared/lib/storage"
const topic = projectRoadmap.sections[0].topics[0]
afterEach(() => {
  cleanup()
  localStorage.clear()
})

it("recognizes only an owned linked roadmap conversation and reacts to unlinking", () => {
  rememberToken("breadcrumb-linked", "breadcrumb-owner")
  saveTopicProgress(projectRoadmap, topic.id, {
    status: "started",
    explorationId: "breadcrumb-linked",
    nodeId: "breadcrumb-root",
  })
  const { result } = renderHook(() => useRoadmapConversation("breadcrumb-linked"))
  expect(result.current).toBe(true)
  act(() => forgetExploration("breadcrumb-linked"))
  expect(result.current).toBe(false)
})

it("does not expose roadmap context for a missing capability or a shared/read-only caller", () => {
  saveTopicProgress(projectRoadmap, topic.id, {
    status: "started",
    explorationId: "breadcrumb-private",
    nodeId: "breadcrumb-root",
  })
  const { result, rerender } = renderHook(
    ({ id }: { id: string | null }) => useRoadmapConversation(id),
    { initialProps: { id: "breadcrumb-private" as string | null } },
  )
  expect(result.current).toBe(false)
  rememberToken("breadcrumb-private", "breadcrumb-private-owner")
  rerender({ id: null })
  expect(result.current).toBe(false)
})

it("does not add roadmap navigation to a normal owned conversation", () => {
  rememberToken("breadcrumb-normal", "breadcrumb-normal-owner")
  const { result } = renderHook(() => useRoadmapConversation("breadcrumb-normal"))
  expect(result.current).toBe(false)
})
