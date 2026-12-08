import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { AnswerGrounding } from "../../../../apps/web/src/features/answers/AnswerGrounding"
import { fetchKnowledgeBases, type KnowledgeSource } from "../../../../apps/web/src/shared/lib/api"
import { jsonResponse } from "../../support/test-utils"

beforeEach(async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      jsonResponse([
        {
          id: "hacker_news",
          name: "Hacker News articles",
          description: "Articles shared on Hacker News, with source links.",
          available: true,
        },
        {
          id: "github_trending",
          name: "GitHub Trending",
          description: "README files collected from daily trending repositories.",
          available: true,
        },
      ]),
    ),
  )
  await fetchKnowledgeBases()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

it("replaces the paragraph with a label and explains it on focus/tap", async () => {
  const user = userEvent.setup()
  render(
    <>
      <AnswerGrounding status="no_matches" />
      <button>Elsewhere</button>
    </>,
  )
  const label = screen.getByRole("button", { name: "General knowledge" })
  expect(screen.queryByRole("note")).not.toBeInTheDocument()
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  await user.tab()
  expect(label).toHaveFocus()
  expect(screen.getByRole("tooltip")).toHaveTextContent(
    "No relevant knowledge-base sources were found for this answer.",
  )
  expect(label).toHaveAccessibleDescription(
    "No relevant knowledge-base sources were found for this answer.",
  )
  await user.keyboard("{Escape}")
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  await user.click(label)
  expect(screen.getByRole("tooltip")).toBeInTheDocument()
  await user.click(screen.getByRole("button", { name: "Elsewhere" }))
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
})

it.each(["window", "document", "answer"] as const)(
  "dismisses a hovered tooltip when %s scrolls",
  async (target) => {
    const user = userEvent.setup()
    vi.stubGlobal(
      "matchMedia",
      vi.fn(() => ({ matches: true })),
    )
    const { container } = render(<AnswerGrounding status="no_matches" />)
    await user.hover(screen.getByRole("button", { name: "General knowledge" }))
    expect(screen.getByRole("tooltip")).toBeInTheDocument()
    fireEvent.scroll(target === "window" ? window : target === "document" ? document : container)
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  },
)

const source = (provider: string, number = 1): KnowledgeSource => ({
  provider,
  metadata: {},
  number,
  title: "Saved article",
  article_url: "https://example.org/article",
  excerpt: "Saved passage.",
  score: 0.8,
})

it("shows one tag per KB that returned sources, not one per article", () => {
  render(
    <AnswerGrounding
      status="matched"
      sources={[source("github_trending"), source("hacker_news", 2), source("github_trending", 3)]}
    />,
  )
  expect(
    screen.getByRole("list", { name: "Knowledge bases that returned sources" }),
  ).toBeInTheDocument()
  expect(screen.getAllByRole("listitem")).toHaveLength(2)
  expect(screen.getByText("GitHub Trending")).toBeInTheDocument()
  expect(screen.getByText("Hacker News articles")).toBeInTheDocument()
  expect(screen.queryByText("General knowledge")).not.toBeInTheDocument()
})

it("uses catalog descriptions with the same focus, tap and dismissal behavior as General knowledge", async () => {
  const user = userEvent.setup()
  render(
    <AnswerGrounding
      status="matched"
      sources={[source("hacker_news"), source("github_trending", 2)]}
    />,
  )
  const hn = screen.getByRole("button", { name: "Hacker News articles" })
  await user.tab()
  expect(hn).toHaveFocus()
  expect(hn).toHaveAccessibleDescription("Articles shared on Hacker News, with source links.")
  await user.keyboard("{Escape}")
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  await user.click(screen.getByRole("button", { name: "GitHub Trending" }))
  expect(screen.getByRole("tooltip")).toHaveTextContent(
    "README files collected from daily trending repositories.",
  )
  fireEvent.scroll(window)
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
})

it("updates tags with the displayed answer sources and omits KBs without evidence", () => {
  const { rerender } = render(
    <AnswerGrounding status="matched" sources={[source("github_trending")]} />,
  )
  expect(screen.queryByText("Hacker News articles")).not.toBeInTheDocument()
  rerender(<AnswerGrounding status="matched" sources={[source("hacker_news")]} />)
  expect(screen.getByText("Hacker News articles")).toBeInTheDocument()
  expect(screen.queryByText("GitHub Trending")).not.toBeInTheDocument()
})

it("labels legacy HN sources and preserves unknown provider names", () => {
  const legacy: KnowledgeSource = {
    number: 1,
    hn_id: 42,
    discussion_url: "https://news.ycombinator.com/item?id=42",
    title: "Legacy",
    article_url: "https://example.org/legacy",
    excerpt: "Passage",
    score: 0.8,
  }
  render(<AnswerGrounding status="matched" sources={[legacy, source("future_source", 2)]} />)
  expect(screen.getByText("Hacker News articles")).toBeInTheDocument()
  expect(screen.getByText("future_source")).toBeInTheDocument()
})

it.each(["matched", "not_requested", undefined] as const)(
  "does not claim an unsuccessful search for %s",
  (status) => {
    render(<AnswerGrounding status={status} />)
    expect(screen.queryByRole("button", { name: "General knowledge" })).not.toBeInTheDocument()
    expect(screen.queryByRole("note")).not.toBeInTheDocument()
  },
)
