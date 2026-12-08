import { useRevisionHistory } from "../../../../apps/web/src/features/answers/use-revision-history"
import { act, cleanup, render, renderHook, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import type { Turn } from "../../../../apps/web/src/shared/lib/api"
import {
  AnswerVersions,
  answerVersions,
} from "../../../../apps/web/src/features/answers/RevisionHistory"

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function turn(id: string, previous?: string, prompt = "Question"): Turn {
  return {
    id,
    node_id: "node",
    prompt,
    response: `Response ${id}`,
    status: "completed",
    error: null,
    created_at: "2026-11-11T00:00:00Z",
    completed_at: "2026-11-11T00:00:01Z",
    revises_turn_id: previous,
  }
}
const first = turn("first")
const second = turn("second", "first", "Edited question")
const latest = turn("latest", "second", "Edited question")

function View({
  current = latest,
  loading = false,
  error = false,
  retry = vi.fn(),
}: {
  current?: Turn
  loading?: boolean
  error?: boolean
  retry?: () => void
}) {
  return (
    <AnswerVersions
      key={current.id}
      turn={current}
      history={[first, second]}
      loading={loading}
      error={error}
      onRetry={retry}
    >
      {(answer, historical, pager) => (
        <>
          <p>{answer.response}</p>
          <p>{answer.prompt}</p>
          <span>{historical ? "Historical" : "Latest"}</span>
          {pager}
        </>
      )}
    </AnswerVersions>
  )
}

it("groups by ancestry, preserves edited prompts, and rejects unrelated or cyclic history", () => {
  const unrelated = turn("unrelated", undefined, "Edited question")
  const otherPanel = { ...first, node_id: "other" }
  expect(answerVersions(latest, [unrelated, second, first]).map((t) => t.id)).toEqual([
    "first",
    "second",
    "latest",
  ])
  expect(answerVersions(latest, [second, otherPanel]).map((t) => t.id)).toEqual([
    "second",
    "latest",
  ])
  expect(
    answerVersions(latest, [{ ...first, revises_turn_id: "latest" }, second]).map((t) => t.id),
  ).toEqual(["first", "second", "latest"])
})

it("shows the latest response by default and uses small bounded previous/next controls", async () => {
  render(<View />)
  const user = userEvent.setup()
  expect(screen.getByText("3 / 3")).toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Next answer version" })).toBeDisabled()
  await user.click(screen.getByRole("button", { name: "Previous answer version" }))
  expect(screen.getByText("Response second")).toBeInTheDocument()
  expect(screen.getByText("2 / 3")).toBeInTheDocument()
  await user.click(screen.getByRole("button", { name: "Previous answer version" }))
  expect(screen.getByText("Response first")).toBeInTheDocument()
  expect(screen.getByText("Question")).toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Previous answer version" })).toBeDisabled()
  expect(screen.getByText("1 / 3")).toBeInTheDocument()
  expect(screen.getByText("Earlier version. Follow-ups use the latest answer.")).toBeInTheDocument()
  await user.click(screen.getByRole("button", { name: "Next answer version" }))
  expect(screen.getByText("Response second")).toBeInTheDocument()
  expect(screen.getByText("Answer version 2 of 3")).toBeInTheDocument()
})

it.each(["latest", "replacement"])(
  "shows a running revision instead of a historical selection (id=%s)",
  async (id) => {
    const { rerender } = render(<View />)
    await userEvent.setup().click(screen.getByRole("button", { name: "Previous answer version" }))
    const running: Turn = { ...latest, id, response: "Active stream", status: "running" }
    rerender(<View current={running} />)
    expect(screen.getByText("Active stream")).toBeInTheDocument()
    expect(screen.queryByText("Historical")).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Previous answer version" })).toBeDisabled()
  },
)

it("leaves the latest answer readable during loading/errors and offers history retry", async () => {
  const retry = vi.fn()
  const { rerender } = render(<View loading />)
  expect(screen.getByText("Response latest")).toBeInTheDocument()
  expect(screen.getByText("Loading answer versions…")).toBeInTheDocument()
  rerender(<View error retry={retry} />)
  await userEvent.setup().click(screen.getByRole("button", { name: "Retry" }))
  expect(retry).toHaveBeenCalledOnce()
  expect(screen.getByText("Response latest")).toBeInTheDocument()
  rerender(<View current={first} />)
  expect(screen.queryByRole("group", { name: "Answer versions" })).not.toBeInTheDocument()
})

it("loads history once per revised panel, retries failures, and never fetches unmodified panels", async () => {
  const fetch = vi
    .fn()
    .mockRejectedValueOnce(new Error("Offline"))
    .mockResolvedValueOnce(
      new Response(JSON.stringify([first, second]), {
        headers: { "Content-Type": "application/json" },
      }),
    )
  vi.stubGlobal("fetch", fetch)
  const args = {
    explorationId: "exp",
    nodeId: "node",
    token: "private-token",
    share: null,
    revisionKey: "latest",
    enabled: false,
  }
  const { result, rerender } = renderHook((props) => useRevisionHistory(props), {
    initialProps: args,
  })
  expect(fetch).not.toHaveBeenCalled()
  rerender({ ...args, enabled: true })
  await waitFor(() => expect(result.current.error).toBe(true))
  act(() => result.current.retry())
  await waitFor(() => expect(result.current.turns).toHaveLength(2))
  expect(fetch).toHaveBeenCalledTimes(2)
  rerender({ ...args, enabled: true })
  expect(fetch).toHaveBeenCalledTimes(2)
  expect(fetch.mock.calls[0][1].headers.Authorization).toBe("Bearer private-token")
})

it("aborts stale owner history and clears it immediately when the authorization scope changes", async () => {
  let resolveOwner!: (response: Response) => void
  let resolveShare!: (response: Response) => void
  const fetch = vi
    .fn()
    .mockImplementationOnce(
      () =>
        new Promise<Response>((resolve) => {
          resolveOwner = resolve
        }),
    )
    .mockImplementationOnce(
      () =>
        new Promise<Response>((resolve) => {
          resolveShare = resolve
        }),
    )
  vi.stubGlobal("fetch", fetch)
  const args: Parameters<typeof useRevisionHistory>[0] = {
    explorationId: "exp",
    nodeId: "node",
    token: "owner",
    share: null,
    revisionKey: "latest",
    enabled: true,
  }
  const { result, rerender } = renderHook((props) => useRevisionHistory(props), {
    initialProps: args,
  })
  const ownerSignal = fetch.mock.calls[0][1].signal as AbortSignal
  rerender({ ...args, token: null, share: "reader" })
  expect(ownerSignal.aborted).toBe(true)
  expect(result.current.turns).toEqual([])
  expect(fetch.mock.calls[1][1].headers["X-Share-Token"]).toBe("reader")
  expect(fetch.mock.calls[1][1].headers.Authorization).toBeUndefined()
  await act(async () => resolveOwner(new Response(JSON.stringify([first, second]))))
  expect(result.current.turns).toEqual([])
  await act(async () => resolveShare(new Response(JSON.stringify([second]))))
  await waitFor(() => expect(result.current.turns).toEqual([second]))
})

it("clears a replacement immediately while retaining the old answer for uncertain failure recovery", () => {
  const pending: Turn = {
    ...latest,
    id: "pending-revision",
    prompt: "New edited question",
    response: "",
    status: "running",
    optimistic_previous: latest,
  }
  const { rerender } = render(<View current={pending} />)
  expect(screen.queryByText(latest.response)).not.toBeInTheDocument()
  expect(screen.getByText("New edited question")).toBeInTheDocument()
  expect(pending.optimistic_previous?.response).toBe(latest.response)
  rerender(<View current={{ ...pending, status: "failed", error: "Response lost" }} />)
  expect(screen.getByText(latest.response)).toBeInTheDocument()
})
