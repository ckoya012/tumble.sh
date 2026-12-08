import { jsonResponse as reply } from "../../support/test-utils"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { LearningSearch } from "../../../../apps/web/src/features/sidebar/LearningSearch"
import { rememberExploration, rememberToken } from "../../../../apps/web/src/shared/lib/storage"

const hit = (id: string, turn = "turn-1") => ({
  exploration_id: id,
  exploration_title: "GPU learning",
  node_id: "branch",
  node_title: "Memory bandwidth",
  turn_id: turn,
  kind: "exchange",
  excerpt: [
    { text: "Literal <script>never execute</script> and ", matched: false },
    { text: "memory bandwidth", matched: true },
  ],
})

function save(id: string) {
  rememberExploration({ explorationId: id, nodeId: "branch", title: `Topic ${id}` })
  rememberToken(id, `owner-${id}`)
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  localStorage.clear()
  window.history.replaceState(null, "", "/")
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it("renders excerpts safely and links to the answer without owner capabilities or query in the URL", async () => {
  save("one")
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => reply({ items: [hit("one")], next_cursor: null })),
  )
  render(<LearningSearch onClose={vi.fn()} />)
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "memory bandwidth" } })
  const result = await screen.findByRole("link", { name: /Memory bandwidth/ })
  expect(result).toHaveAttribute("href", "/e/one/branch#turn=turn-1")
  expect(result.querySelector("script")).toBeNull()
  expect(result.querySelector("mark")).toHaveTextContent("memory bandwidth")
  expect(result).toHaveTextContent('In "GPU learning"')
  expect(fetch).toHaveBeenCalledWith(
    "/api/explorations/one/search",
    expect.objectContaining({
      method: "POST",
      headers: expect.objectContaining({ Authorization: "Bearer owner-one" }),
      body: JSON.stringify({ query: "memory bandwidth", cursor: null, limit: 5 }),
    }),
  )
})

it("continues past empty exploration batches automatically while keeping concurrency at two", async () => {
  for (let i = 0; i < 10; i++) save(`scope-${i}`)
  let active = 0,
    peak = 0
  const fetch = vi.fn(async (url: string) => {
    active++
    peak = Math.max(peak, active)
    // Yield once so both workers can start; concurrency must not depend on wall-clock delays.
    await Promise.resolve()
    active--
    return reply({
      items: url.includes("scope-5/search") ? [hit("scope-5")] : [],
      next_cursor: null,
    })
  })
  vi.stubGlobal("fetch", fetch)
  render(<LearningSearch initialQuery="memory" onClose={vi.fn()} />)
  const result = await screen.findByRole("link", { name: /Memory bandwidth/ })
  expect(result).toHaveAttribute("href", "/e/scope-5/branch#turn=turn-1")
  expect(fetch).toHaveBeenCalledTimes(8)
  expect(peak).toBe(2)
  fireEvent.click(screen.getByRole("button", { name: "Load more" }))
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(10))
  await waitFor(() =>
    expect(screen.queryByRole("button", { name: "Load more" })).not.toBeInTheDocument(),
  )
  expect(screen.getByRole("link", { name: /Memory bandwidth/ })).toBeInTheDocument()
})

it("exhausts empty exploration batches without requiring Load more and shows a real empty state", async () => {
  for (let i = 0; i < 6; i++) save(`scope-${i}`)
  const fetch = vi.fn(async () => reply({ items: [], next_cursor: null }))
  vi.stubGlobal("fetch", fetch)
  render(<LearningSearch initialQuery="missing" onClose={vi.fn()} />)
  expect(
    await screen.findByText("No matches found.", { selector: ".learning-search-empty" }),
  ).toBeVisible()
  expect(fetch).toHaveBeenCalledTimes(6)
  expect(screen.queryByRole("button", { name: "Load more" })).not.toBeInTheDocument()
})

it("uses cursors for further results and excludes private scopes in shared mode", async () => {
  save("private")
  const cursor = {
    query_hash: "a".repeat(64),
    exploration_id: "shared",
    created_at: "2026-01-01T00:00:00Z",
    id: "turn-1",
    row_type: 1,
  }
  const fetch = vi.fn(async (_url: string, options: RequestInit) => {
    const body = JSON.parse(options.body as string)
    return reply({
      items: [hit("shared", body.cursor ? "turn-2" : "turn-1")],
      next_cursor: body.cursor ? null : cursor,
    })
  })
  vi.stubGlobal("fetch", fetch)
  render(
    <LearningSearch
      shared={{ explorationId: "shared", token: "path-share" }}
      initialQuery="memory"
      onClose={vi.fn()}
    />,
  )
  await screen.findByRole("link", { name: /Memory bandwidth/ })
  fireEvent.click(screen.getByRole("button", { name: "Load more" }))
  await waitFor(() => expect(screen.getAllByRole("link")).toHaveLength(2))
  for (const [url, options] of fetch.mock.calls) {
    expect(url).toBe("/api/explorations/shared/search")
    expect(options.headers).toEqual(expect.objectContaining({ "X-Share-Token": "path-share" }))
    expect(options.headers).not.toHaveProperty("Authorization")
  }
  expect(screen.getAllByRole("link")[0]).toHaveAttribute(
    "href",
    "/e/shared/branch#share=path-share&turn=turn-1",
  )
})

it("reports inaccessible scopes without reflecting backend diagnostics", async () => {
  save("one")
  const close = vi.fn()
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => reply({ error: "Private raw diagnostics" }, 404)),
  )
  render(<LearningSearch initialQuery="memory" onClose={close} />)
  await screen.findByText("No matches in the explorations that could be searched.")
  expect(screen.getByRole("button", { name: "Retry search" })).toBeVisible()
  expect(screen.queryByText("Private raw diagnostics")).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: "Close learning search" }))
  expect(close).toHaveBeenCalledOnce()
})

it("aborts old searches and ignores their delayed results", async () => {
  save("one")
  let firstSignal: AbortSignal | undefined
  let finishFirst!: (value: Response) => void
  vi.stubGlobal(
    "fetch",
    vi.fn((_url: string, options: RequestInit) => {
      if (JSON.parse(options.body as string).query === "old") {
        firstSignal = options.signal as AbortSignal
        return new Promise<Response>((resolve) => {
          finishFirst = resolve
        })
      }
      return Promise.resolve(reply({ items: [hit("one", "new-turn")], next_cursor: null }))
    }),
  )
  render(<LearningSearch initialQuery="old" onClose={vi.fn()} />)
  await waitFor(() => expect(firstSignal).toBeDefined())
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "new" } })
  const result = await screen.findByRole("link", { name: /Memory bandwidth/ })
  expect(firstSignal?.aborted).toBe(true)
  await act(async () => finishFirst(reply({ items: [hit("one", "old-turn")], next_cursor: null })))
  expect(result).toHaveAttribute("href", "/e/one/branch#turn=new-turn")
  expect(screen.getAllByRole("link")).toHaveLength(1)
})

it("opens with a focused search field and icon-only close, without redundant headings", () => {
  render(<LearningSearch onClose={vi.fn()} />)
  expect(screen.getByRole("dialog", { name: "Search explorations" })).toBeInTheDocument()
  expect(screen.getByPlaceholderText("Search explorations")).toHaveFocus()
  expect(screen.queryByRole("heading")).not.toBeInTheDocument()
  expect(screen.queryByText("Topics, questions and answers")).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Close learning search" })).toHaveTextContent("")
})

it("shows the in-field spinner while search is queued and hides it immediately on completion", async () => {
  vi.useFakeTimers()
  save("one")
  let finish!: (response: Response) => void
  vi.stubGlobal(
    "fetch",
    vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          finish = resolve
        }),
    ),
  )
  const view = render(<LearningSearch initialQuery="memory" onClose={vi.fn()} />)
  const spinner = view.container.querySelector(".learning-search-spinner-slot")!
  expect(spinner).toHaveAttribute("data-visible", "true")
  expect(fetch).not.toHaveBeenCalled()
  await act(async () => {
    vi.advanceTimersByTime(350)
  })
  expect(fetch).toHaveBeenCalledOnce()
  expect(spinner).toHaveAttribute("data-visible", "true")
  await act(async () => {
    finish(reply({ items: [], next_cursor: null }))
  })
  expect(spinner).not.toHaveAttribute("data-visible")
  expect(screen.queryByRole("progressbar")).not.toBeInTheDocument()
})

it("hides owned results immediately when changing to a shared search scope", async () => {
  save("private")
  let finish!: (value: Response) => void
  const fetch = vi.fn((_url: string, options: RequestInit) => {
    if ((options.headers as Record<string, string>)["X-Share-Token"])
      return new Promise<Response>((resolve) => {
        finish = resolve
      })
    return Promise.resolve(reply({ items: [hit("private")], next_cursor: null }))
  })
  vi.stubGlobal("fetch", fetch)
  const { rerender } = render(<LearningSearch initialQuery="memory" onClose={vi.fn()} />)
  expect(await screen.findByRole("link", { name: /Memory bandwidth/ })).toHaveAttribute(
    "href",
    "/e/private/branch#turn=turn-1",
  )
  rerender(
    <LearningSearch
      initialQuery="memory"
      shared={{ explorationId: "shared", token: "share-only" }}
      onClose={vi.fn()}
    />,
  )
  expect(screen.queryByRole("link")).not.toBeInTheDocument()
  await waitFor(() => expect(finish).toBeDefined())
  await act(async () => finish(reply({ items: [hit("shared")], next_cursor: null })))
  expect(screen.getByRole("link", { name: /Memory bandwidth/ })).toHaveAttribute(
    "href",
    "/e/shared/branch#share=share-only&turn=turn-1",
  )
})
