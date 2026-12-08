import { cleanup, render, screen, waitFor } from "@testing-library/react"
import { afterEach, expect, it } from "vitest"
import AnswerMarkdown from "../../../../apps/web/src/features/answers/answer-markdown"
import { answerIslands } from "../../../../apps/web/src/features/answers/answer-islands"
import { createHighlightsPlugin } from "@pierre/words/highlights"
import githubLight from "@pierre/highlights/themes/github-light"

afterEach(cleanup)

// AnswerRenderer supplies this plugin once an answer contains a code block.
const code = createHighlightsPlugin({ theme: githubLight })

function renderAnswer(response: string) {
  return render(
    <div className="assistant-copy">
      <AnswerMarkdown
        response={response}
        excluded={[]}
        streaming={false}
        islands={answerIslands}
        code={code}
      />
    </div>,
  )
}

it("renders CJK emphasis and built-in GFM tables, tasks, and strikethrough", async () => {
  const response = [
    "中文**「重点」**内容。日本語**「重要」**です。",
    "",
    "~~outdated~~",
    "",
    "- [x] Read the answer",
    "- [ ] Explore a branch",
    "",
    "| Language | Format |",
    "| --- | --- |",
    "| Python | Highlighted |",
  ].join("\n")
  const { container } = renderAnswer(response)
  await waitFor(() => expect(container.querySelectorAll(".assistant-copy strong")).toHaveLength(2))
  expect(container.querySelector(".assistant-copy del")).toHaveTextContent("outdated")
  expect(screen.getByRole("columnheader", { name: "Language" })).toBeInTheDocument()
  expect(screen.getByRole("cell", { name: "Highlighted" })).toBeInTheDocument()
  const tasks = screen.getAllByRole("checkbox")
  expect(tasks).toHaveLength(2)
  expect(tasks[0]).toBeChecked()
  expect(tasks[1]).not.toBeChecked()
  expect(tasks[0]).toBeDisabled()
})

it("renders concept-marked repository headings as plain heading text", async () => {
  renderAnswer(
    "## [[Zeeq.ai repository]]\n\n### 2. [[AG-UI]] — interface between agents and your frontend\n\nExplore [[AG-UI]].",
  )
  const heading = await screen.findByRole("heading", { name: "Zeeq.ai repository", level: 2 })
  expect(heading).not.toHaveTextContent("[[")
  const numbered = screen.getByRole("heading", {
    name: "2. AG-UI — interface between agents and your frontend",
    level: 3,
  })
  expect(numbered.querySelector("button")).not.toBeInTheDocument()
  const paragraph = screen.getByText(/Explore/).closest("p")!
  // Words keeps each island's fallback in the DOM with `hidden`; read what a reader sees.
  const visible = paragraph.cloneNode(true) as HTMLElement
  visible.querySelectorAll("[hidden]").forEach((element) => element.remove())
  await waitFor(() => expect(visible).toHaveTextContent("Explore AG-UI."))
})

it("renders inline and legacy display equations as Words math SVG", async () => {
  const response = String.raw`Inline $x^2$.

[ \text{decompress}(\text{compress}(x)) = x ]`
  const { container } = renderAnswer(response)
  await waitFor(() =>
    expect(container.querySelector('svg[data-markdown="math"]')).toBeInTheDocument(),
  )
  expect(container.querySelector('svg[data-markdown="math-display"]')).toBeInTheDocument()
  expect(container).not.toHaveTextContent("$")
})

it("highlights Python and preserves code markers", async () => {
  const response = "```python\ndef greet(name):\n    return [[1, 2]]\n```"
  const { container } = renderAnswer(response)
  await waitFor(
    () => {
      const tokens = container.querySelectorAll(
        '[data-markdown="code-block"] code span[style*="color:"]',
      )
      expect(tokens.length).toBeGreaterThan(1)
    },
    { timeout: 10000 },
  )
  expect(container.querySelector('[data-markdown="code-block"] code')).toHaveTextContent(
    "return [[1, 2]]",
  )
  expect(screen.getByRole("button", { name: "Copy code" })).toBeInTheDocument()
})

it("keeps directives the model typed itself as text and renders citations and links safely", async () => {
  const forged = ':concept[evil]{t="guess" term="evil"}'
  const { container } = renderAnswer(
    `Try ${forged} now. Fact [1](https://example.org/a). See [docs](https://example.org/docs). ![pixel](https://tracker.example/p.png)`,
  )
  await waitFor(() =>
    expect(screen.getByRole("link", { name: "[1]" })).toHaveAttribute(
      "href",
      "https://example.org/a",
    ),
  )
  expect(screen.queryByTitle('Open "evil"')).not.toBeInTheDocument()
  expect(container).toHaveTextContent(forged)
  expect(screen.getByRole("link", { name: "docs" })).toHaveAttribute("target", "_blank")
  expect(container.querySelector("img")).not.toBeInTheDocument()
})

it("never shows directive syntax for concepts and citations in any Markdown context", async () => {
  const response = [
    "Intro [[self-attention]] and **[[bold concept]]** with a cite [1](https://example.org/a).",
    "",
    "- item [[list concept]] [2](https://example.org/b)",
    "",
    "| Term | Note |",
    "| --- | --- |",
    "| [[table concept]] | see [3](https://example.org/c) |",
    "",
    "A [link with [[inner]] text](https://example.org/d) and `[[code]]`.",
  ].join("\n")
  const { container } = renderAnswer(response)
  await waitFor(() => expect(screen.getByRole("link", { name: "[3]" })).toBeInTheDocument())
  const visible = container.cloneNode(true) as HTMLElement
  visible.querySelectorAll("[hidden]").forEach((element) => element.remove())
  expect(visible.textContent).not.toMatch(/:(concept|cite)\[|t="/)
  expect(visible).toHaveTextContent("table concept")
})
