import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { ConversationPanel } from "../../../../apps/web/src/features/workspace/ConversationPanel"
import type { ConversationNode, Turn } from "../../../../apps/web/src/shared/lib/api"

const saved: Turn = {
  id: "old",
  node_id: "one",
  prompt: "Earlier question",
  response: "Earlier answer",
  status: "completed",
  error: null,
  created_at: "2026-01-01",
  completed_at: "2026-01-01",
}
const initial: ConversationNode = {
  id: "one",
  exploration_id: "chat",
  parent_id: null,
  title: "Topic",
  depth: 0,
  created_at: "2026-01-01",
  turns_loaded: true,
  turns: [saved],
}
const originalScrollTo = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollTo")
const scrollTo = vi.fn(function (this: HTMLElement, options: ScrollToOptions) {
  this.scrollTop = options.top ?? 0
})

beforeEach(() => {
  scrollTo.mockClear()
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: scrollTo })
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return {
      top: this.classList.contains("user-message") ? 900 : 100,
      left: 0,
      width: 500,
      height: 100,
      right: 500,
      bottom: 1000,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    }
  })
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  if (originalScrollTo) Object.defineProperty(HTMLElement.prototype, "scrollTo", originalScrollTo)
  else Reflect.deleteProperty(HTMLElement.prototype, "scrollTo")
})

function Harness({
  twoPanels = false,
  instantAnswer = false,
  blocked = false,
}: {
  twoPanels?: boolean
  instantAnswer?: boolean
  blocked?: boolean
}) {
  const [nodes, setNodes] = useState<ConversationNode[]>(
    twoPanels
      ? [
          initial,
          {
            ...initial,
            id: "two",
            title: "Other topic",
            turns: [{ ...saved, id: "other-old", node_id: "two" }],
          },
        ]
      : [initial],
  )
  function append(nodeId: string, prompt: string) {
    setNodes((current) =>
      current.map((node) =>
        node.id === nodeId
          ? {
              ...node,
              turns: [
                ...node.turns,
                {
                  ...saved,
                  id: "pending-1",
                  node_id: nodeId,
                  prompt,
                  response: instantAnswer ? "Fast answer" : "",
                  status: instantAnswer ? "completed" : "running",
                },
              ],
            }
          : node,
      ),
    )
  }
  return (
    <>
      <button onClick={() => append("one", "Remote question")}>Append from another tab</button>
      <button
        onClick={() =>
          setNodes((current) =>
            current.map((node) => ({
              ...node,
              turns: node.turns.map((turn) =>
                turn.id === "pending-1"
                  ? { ...turn, id: "saved-id", response: "Streaming answer" }
                  : turn,
              ),
            })),
          )
        }
      >
        Save ID and stream text
      </button>
      {nodes.map((node) => (
        <ConversationPanel
          key={node.id}
          node={node}
          nodes={nodes}
          canWrite
          active
          streamOwned={false}
          mutationPending={blocked}
          token="owner"
          share={null}
          actions={{ concept: vi.fn(), followUp: append, stop: vi.fn(), retry: vi.fn() }}
          onLoadRetry={vi.fn()}
        />
      ))}
    </>
  )
}

it("reveals the new user prompt once, without scrolling on typing, saved IDs or streaming", async () => {
  render(<Harness />)
  const user = userEvent.setup()
  const panel = screen.getByRole("article", { name: "Topic" })
  const list = panel.querySelector<HTMLElement>(".turns")!
  list.scrollTop = 100
  await user.type(within(panel).getByRole("textbox"), "New follow-up")
  expect(scrollTo).not.toHaveBeenCalled()
  await user.keyboard("{Enter}")
  expect(within(panel).getByText("New follow-up")).toBeInTheDocument()
  expect(scrollTo).toHaveBeenCalledExactlyOnceWith({ top: 888, behavior: "instant" })
  expect(scrollTo.mock.contexts[0]).toBe(list)
  // The user reads older messages while the answer continues; their input releases the pin.
  fireEvent.wheel(list, { deltaY: -200 })
  list.scrollTop = 20
  await user.click(screen.getByRole("button", { name: "Save ID and stream text" }))
  expect(scrollTo).toHaveBeenCalledTimes(1)
  expect(list.scrollTop).toBe(20)
})

it("does not scroll on initial history or turns arriving from another tab", async () => {
  render(<Harness />)
  expect(scrollTo).not.toHaveBeenCalled()
  await userEvent.setup().click(screen.getByRole("button", { name: "Append from another tab" }))
  expect(screen.getByText("Remote question")).toBeInTheDocument()
  expect(scrollTo).not.toHaveBeenCalled()
})

it("scrolls only the panel where the prompt was submitted", async () => {
  render(<Harness twoPanels />)
  const user = userEvent.setup()
  const first = screen.getByRole("article", { name: "Topic" }).querySelector<HTMLElement>(".turns")!
  const other = screen.getByRole("article", { name: "Other topic" })
  const second = other.querySelector<HTMLElement>(".turns")!
  first.scrollTop = 42
  await user.type(within(other).getByRole("textbox"), "Other panel question")
  await user.click(within(other).getByRole("button", { name: "Send follow-up" }))
  expect(scrollTo).toHaveBeenCalledTimes(1)
  expect(scrollTo.mock.contexts[0]).toBe(second)
  expect(first.scrollTop).toBe(42)
})

it("still reveals a message when a provider finishes before a running state renders", async () => {
  render(<Harness instantAnswer />)
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox"), "Fast question")
  await user.click(screen.getByRole("button", { name: "Send follow-up" }))
  expect(scrollTo).toHaveBeenCalledTimes(1)
})

it("does not leave a pending scroll intent when sending is blocked", async () => {
  render(<Harness blocked />)
  const user = userEvent.setup()
  await user.type(screen.getByRole("textbox"), "Draft during settings save")
  await user.keyboard("{Enter}")
  expect(screen.getByRole("textbox")).toHaveValue("Draft during settings save")
  await user.click(screen.getByRole("button", { name: "Append from another tab" }))
  expect(scrollTo).not.toHaveBeenCalled()
})

it("uses labeled icon-only answer controls and retains prompt editing", async () => {
  render(<Harness />)
  const panel = screen.getByRole("article", { name: "Topic" })
  const actions = within(panel).getByRole("group", { name: "Answer actions" })
  expect(
    within(actions)
      .getAllByRole("button")
      .map((button) => button.getAttribute("aria-label")),
  ).toEqual(["Copy answer", "Regenerate answer", "Quiz"])
  const promptActions = within(panel).getByRole("group", { name: "Prompt actions" })
  expect(
    within(promptActions)
      .getAllByRole("button")
      .map((button) => button.getAttribute("aria-label")),
  ).toEqual(["Copy prompt", "Edit prompt"])
  expect(promptActions.closest(".user-message")).toBeNull()
  expect(promptActions.previousElementSibling).toHaveClass("user-message")
  expect(promptActions.nextElementSibling).toHaveClass("assistant-message")
  const quizIcon = within(actions).getByRole("button", { name: "Quiz" }).querySelector("svg")!
  expect(quizIcon.querySelectorAll("circle")).toHaveLength(3)
  expect(quizIcon.querySelector("rect")).toBeNull()
  expect(within(actions).queryByRole("button", { name: "Edit prompt" })).not.toBeInTheDocument()
  for (const [name, icon] of [
    ["Copy prompt", "copy"],
    ["Copy answer", "copy"],
    ["Regenerate answer", "regenerate"],
    ["Edit prompt", "edit"],
    ["Quiz", "quiz"],
  ]) {
    const button = within(panel).getByRole("button", { name })
    expect(button).toHaveAttribute("title", name)
    expect(button).toHaveTextContent("")
    expect(button.querySelector(`svg[data-icon="${icon}"]`)).toHaveAttribute("aria-hidden", "true")
  }
  const edit = within(panel).getByRole("button", { name: "Edit prompt" })
  edit.focus()
  await userEvent.setup().keyboard("{Enter}")
  expect(within(panel).getByRole("textbox", { name: "Edit user prompt" })).toHaveValue(
    "Earlier question",
  )
})

it("reveals and focuses the edited prompt once and uses compact Send/Cancel actions", async () => {
  render(<Harness />)
  const user = userEvent.setup()
  const panel = screen.getByRole("article", { name: "Topic" })
  const list = panel.querySelector<HTMLElement>(".turns")!
  await user.click(within(panel).getByRole("button", { name: "Edit prompt" }))
  const editor = within(panel).getByRole("textbox", { name: "Edit user prompt" })
  expect(editor).toHaveFocus()
  expect(editor).toHaveValue("Earlier question")
  expect(scrollTo).toHaveBeenCalledTimes(1)
  expect(scrollTo.mock.contexts[0]).toBe(list)
  expect(within(panel).getByRole("button", { name: "Send edited prompt" })).toHaveTextContent(
    "Send",
  )
  expect(within(panel).queryByText("Save & regenerate")).not.toBeInTheDocument()
  await user.type(editor, " with more detail")
  expect(scrollTo).toHaveBeenCalledTimes(1)
  expect(within(panel).queryByRole("button", { name: "Edit prompt" })).not.toBeInTheDocument()
  expect(editor).toHaveValue("Earlier question with more detail")
  expect(editor).toHaveFocus()
  expect(scrollTo).toHaveBeenCalledTimes(1)
  await user.keyboard("{Escape}")
  expect(within(panel).queryByRole("textbox", { name: "Edit user prompt" })).not.toBeInTheDocument()
  expect(within(panel).getByText("Earlier question")).toBeInTheDocument()
  await user.click(within(panel).getByRole("button", { name: "Edit prompt" }))
  await user.clear(within(panel).getByRole("textbox", { name: "Edit user prompt" }))
  expect(within(panel).getByRole("button", { name: "Send edited prompt" })).toBeDisabled()
  await user.click(within(panel).getByRole("button", { name: "Cancel" }))
  expect(within(panel).getByText("Earlier question")).toBeInTheDocument()
})

function SearchTargetHarness({ target = "old" }: { target?: string | null }) {
  return (
    <ConversationPanel
      node={initial}
      nodes={[initial]}
      canWrite
      active
      streamOwned={false}
      searchTurnId={target}
      token="owner"
      share={null}
      actions={{ concept: vi.fn(), followUp: vi.fn(), stop: vi.fn(), retry: vi.fn() }}
      onLoadRetry={vi.fn()}
    />
  )
}
it("focuses and outlines the exact searched exchange without using document scroll", () => {
  render(<SearchTargetHarness />)
  const target = screen.getByRole("region", { name: "Saved answer 1" })
  expect(target).toHaveAttribute("data-search-target", "true")
  expect(target).toHaveFocus()
  expect(scrollTo).not.toHaveBeenCalled()
})
it("explains when a searched revision is no longer current", () => {
  render(<SearchTargetHarness target="no-longer-current" />)
  expect(
    screen.getByText(
      "The searched answer changed or is no longer current. Showing the latest saved answers.",
    ),
  ).toHaveAttribute("role", "status")
})

it("blocks unchanged and whitespace-only prompt edits, including direct form submission", async () => {
  render(<Harness />)
  const user = userEvent.setup()
  await user.click(screen.getByRole("button", { name: "Edit prompt" }))
  const editor = screen.getByRole("textbox", { name: "Edit user prompt" })
  const send = screen.getByRole("button", { name: "Send edited prompt" })
  expect(send).toBeDisabled()
  fireEvent.submit(editor.closest("form")!)
  expect(editor).toBeInTheDocument()
  await user.keyboard("{Control>}{Enter}{/Control}")
  expect(editor).toBeInTheDocument()
  fireEvent.change(editor, { target: { value: "  Earlier question  " } })
  expect(send).toBeDisabled()
  fireEvent.submit(editor.closest("form")!)
  expect(editor).toBeInTheDocument()
  fireEvent.change(editor, { target: { value: "Earlier question revised" } })
  expect(send).toBeEnabled()
  fireEvent.change(editor, { target: { value: "Earlier question" } })
  expect(send).toBeDisabled()
})

it("supports repeated search reveals and clears the target when leaving search navigation", () => {
  const { rerender } = render(<SearchTargetHarness />)
  const target = screen.getByRole("region", { name: "Saved answer 1" })
  const outside = document.createElement("button")
  document.body.append(outside)
  outside.focus()
  fireEvent(
    window,
    new CustomEvent("tumble:reveal-answer", { detail: { nodeId: "one", turnId: "old" } }),
  )
  expect(target).toHaveFocus()
  expect(target).toHaveAttribute("data-search-target", "true")
  rerender(<SearchTargetHarness target={null} />)
  expect(target).not.toHaveAttribute("data-search-target")
  outside.focus()
  fireEvent(
    window,
    new CustomEvent("tumble:reveal-answer", { detail: { nodeId: "one", turnId: "old" } }),
  )
  expect(outside).toHaveFocus()
  outside.remove()
})
