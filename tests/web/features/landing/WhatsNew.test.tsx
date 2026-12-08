import { jsonResponse as response } from "../../support/test-utils"
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { WhatsNew } from "../../../../apps/web/src/features/landing/WhatsNew"
import { Landing } from "../../../../apps/web/src/features/landing/Landing"
import { readRecent, readWriteToken } from "../../../../apps/web/src/shared/lib/storage"

const item = {
  hn_id: 42,
  title: "NVIDIA GPU architecture",
  question: "How do transformer models learn language?",
  article_url: "https://example.com/gpu",
  discussion_url: "https://news.ycombinator.com/item?id=42",
  shared_at: "2026-11-12T12:00:00Z",
  published_at: "2026-11-11T12:00:00Z",
}

afterEach(() => {
  cleanup()
  localStorage.clear()
  window.history.replaceState(null, "", "/")
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it("shows source dates distinctly and safe external article links without question buttons", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => response({ status: "ready", items: [item] })),
  )
  render(<WhatsNew />)
  expect(screen.getByText("Loading articles…")).toBeInTheDocument()
  await screen.findByRole("link", { name: `${item.title} (opens in a new tab)` })
  expect(screen.queryByRole("button")).not.toBeInTheDocument()
  expect(screen.getByText(/Published/)).toHaveTextContent("Nov 11, 2026")
  expect(screen.queryByText(/Shared on HN/)).not.toBeInTheDocument()
  expect(screen.queryByText("Explore")).not.toBeInTheDocument()
  expect(screen.getByRole("link", { name: `${item.title} (opens in a new tab)` })).toHaveAttribute(
    "rel",
    "noopener noreferrer",
  )
  expect(fetch).toHaveBeenCalledWith(
    "/api/article-suggestions",
    expect.objectContaining({ signal: expect.any(AbortSignal) }),
  )
})

it("does not fabricate suggestions when empty or unavailable and never blocks the composer", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => response({ status: "ready", items: [] })),
  )
  const view = render(<Landing />)
  expect(await screen.findByText(/No saved articles available yet/)).toBeInTheDocument()
  expect(screen.getByPlaceholderText("For example, how does a battery store energy?")).toBeEnabled()
  expect(screen.queryByRole("heading", { name: "Recent questions" })).not.toBeInTheDocument()
  view.unmount()
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => {
      throw new Error("offline")
    }),
  )
  render(<WhatsNew />)
  expect(await screen.findByText(/Unavailable right now/)).toBeInTheDocument()
})

it("bounds visible articles and rejects unsafe links", async () => {
  const items = [
    { ...item, hn_id: 1, article_url: "javascript:alert(1)" },
    ...[2, 3, 4, 5].map((id) => ({
      ...item,
      hn_id: id,
      title: `Article ${id}`,
      question: `Question ${id}?`,
    })),
  ]
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => response({ status: "ready", items })),
  )
  render(<WhatsNew />)
  await screen.findByRole("link", { name: "Article 2 (opens in a new tab)" })
  expect(screen.queryByRole("button", { name: "Question 2?" })).not.toBeInTheDocument()
  expect(screen.getAllByRole("link")).toHaveLength(3)
  expect(screen.queryByRole("link", { name: "Article 5" })).not.toBeInTheDocument()
  expect(screen.queryByRole("button")).not.toBeInTheDocument()
  expect(
    screen.queryByRole("link", { name: `${item.title} (opens in a new tab)` }),
  ).not.toBeInTheDocument()
})

it("aborts the pending read on unmount", () => {
  let signal: AbortSignal | undefined
  vi.stubGlobal(
    "fetch",
    vi.fn((_url, init) => {
      signal = init.signal
      return new Promise(() => {})
    }),
  )
  const view = render(<WhatsNew />)
  view.unmount()
  expect(signal?.aborted).toBe(true)
})

it("keeps article discovery independent from the draft until explicit submission", async () => {
  const calls: { path: string; init?: RequestInit }[] = []
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      calls.push({ path, init })
      if (path === "/api/article-suggestions") return response({ status: "ready", items: [item] })
      if (path === "/api/explorations")
        return response({
          exploration_id: "article-new",
          root_node_id: "article-root",
          write_token: "fixture-owner",
        })
      throw new Error("Unexpected network request")
    }),
  )
  render(<Landing />)
  const prompt = screen.getByLabelText("What do you want to understand?")
  fireEvent.input(prompt, { target: { value: "My unsent biology question" } })
  await screen.findByRole("link", { name: `${item.title} (opens in a new tab)` })
  expect(prompt).toHaveValue("My unsent biology question")
  expect(window.location.pathname).toBe("/")
  expect(calls).toHaveLength(1)
  expect(readWriteToken("article-new")).toBeNull()
  expect(readRecent()).toHaveLength(0)
  expect(screen.queryByRole("button", { name: "Remove General knowledge" })).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Knowledge base" })).toHaveAccessibleDescription(
    "None selected",
  )
  fireEvent.click(screen.getByRole("button", { name: "Start learning" }))
  await waitFor(() => expect(window.location.pathname).toBe("/e/article-new/article-root"))
  expect(
    JSON.parse(calls.find((call) => call.path === "/api/explorations")!.init!.body as string),
  ).toEqual({ topic: "My unsent biology question" })
  expect(calls).toHaveLength(2)
  expect(readWriteToken("article-new")).toBe("fixture-owner")
})

it("retains the typed question and source selection if explicit submission fails", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) =>
      path === "/api/article-suggestions"
        ? response({ status: "ready", items: [item] })
        : response({ error: "Please try again shortly." }, 503),
    ),
  )
  render(<Landing />)
  const prompt = screen.getByLabelText("What do you want to understand?")
  await screen.findByRole("link", { name: `${item.title} (opens in a new tab)` })
  fireEvent.input(prompt, { target: { value: "My unsent biology question" } })
  expect(screen.queryByRole("alert")).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: "Start learning" }))
  expect(await screen.findByRole("alert")).toHaveTextContent("Please try again shortly.")
  expect(prompt).toHaveValue("My unsent biology question")
  expect(screen.queryByRole("button", { name: "Remove General knowledge" })).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Knowledge base" })).toHaveAccessibleDescription(
    "None selected",
  )
})

it("allows explicit submission after clearing the final optional knowledge base", async () => {
  const fetch = vi.fn(async (path: string, _init?: RequestInit) =>
    path === "/api/knowledge-bases"
      ? response([
          {
            id: "hacker_news",
            name: "Hacker News articles",
            description: "Articles shared on Hacker News.",
            available: true,
          },
        ])
      : path === "/api/article-suggestions"
        ? response({ status: "disabled", items: [] })
        : response({
            exploration_id: "baseline-new",
            root_node_id: "baseline-root",
            write_token: "baseline-owner",
          }),
  )
  vi.stubGlobal("fetch", fetch)
  render(<Landing />)
  const select = screen.getByRole("button", { name: "Knowledge base" })
  fireEvent.click(select)
  fireEvent.click(await screen.findByRole("button", { name: /^Hacker News articles/ }))
  fireEvent.click(screen.getByRole("button", { name: "Remove Hacker News articles" }))
  fireEvent.input(screen.getByLabelText("What do you want to understand?"), {
    target: { value: "Explain electrons" },
  })
  const submit = screen.getByRole("button", { name: "Start learning" })
  expect(submit).toBeEnabled()
  fireEvent.click(submit)
  await waitFor(() => expect(window.location.pathname).toBe("/e/baseline-new/baseline-root"))
  const create = fetch.mock.calls.find(([path]) => path === "/api/explorations")
  expect(create).toBeDefined()
  expect(JSON.parse(create![1]!.body as string)).toEqual({ topic: "Explain electrons" })
  expect(select).toHaveAccessibleDescription("None selected")
})

it("renders Archive articles identity and publication date without an HN discussion or fake HN ID", async () => {
  const archive = {
    id: "archive:document",
    provider: "archive",
    source_name: "Archive articles",
    hn_id: null,
    title: "World reporting",
    question: "Unused compatibility prompt",
    article_url: "https://example.org/archive/story",
    discussion_url: null,
    shared_at: "2026-11-14T10:00:00Z",
    published_at: "2026-11-14T10:00:00Z",
  }
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => response({ status: "ready", items: [archive] })),
  )
  render(<WhatsNew />)
  expect(
    await screen.findByRole("link", { name: "World reporting (opens in a new tab)" }),
  ).toHaveAttribute("href", archive.article_url)
  expect(screen.getByText(/Archive articles · Published/)).toBeVisible()
  expect(screen.queryByText(/Shared on HN/)).not.toBeInTheDocument()
})

it("labels a collected README as Added rather than inventing a publication date", async () => {
  const readme = {
    id: "github_trending:repo",
    provider: "github_trending",
    source_name: "GitHub Trending",
    hn_id: null,
    title: "example/project",
    question: "Unused compatibility prompt",
    article_url: "https://github.com/example/project",
    discussion_url: null,
    shared_at: "2026-11-14T10:00:00Z",
    published_at: null,
  }
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => response({ status: "ready", items: [readme] })),
  )
  render(<WhatsNew />)
  expect(
    await screen.findByRole("link", { name: "example/project (opens in a new tab)" }),
  ).toHaveAttribute("href", readme.article_url)
  expect(screen.getByText(/GitHub Trending · Added/)).toBeVisible()
  expect(screen.queryByText(/Published/)).not.toBeInTheDocument()
})
