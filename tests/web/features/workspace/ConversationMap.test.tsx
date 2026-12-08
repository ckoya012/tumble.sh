import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import {
  ConversationMap,
  conversationForest,
  flowPlacement,
  currentMapPath,
  branchOrigin,
  type ConversationMapBranch,
} from "../../../../apps/web/src/features/workspace/ConversationMap"
import type { ConversationNode } from "../../../../apps/web/src/shared/lib/api"

function node(id: string, title: string, parent_id: string | null = null): ConversationNode {
  return {
    id,
    title,
    parent_id,
    exploration_id: "chat",
    depth: 0,
    created_at: "2026-01-01",
    turns: [],
    turns_loaded: false,
  }
}
const root = node("root", "Root question")
const first = node("first", "Attention", "root")
const leaf = node("leaf", "Multi-head attention", "first")
const other = node("other", "Other topic", "root")
const props = {
  id: "map",
  rootId: "root",
  activeId: "leaf",
  nodes: [root, first, leaf, other],
  shared: false,
  hrefFor: (id: string) => `#topic=${id}&share=reader`,
  onNavigate: vi.fn(),
  onClose: vi.fn(),
}
function ids(forest: ConversationMapBranch[]): string[] {
  return forest.flatMap((branch) => [branch.node.id, ...ids(branch.children)])
}
afterEach(() => {
  cleanup()
  vi.clearAllMocks()
  window.history.replaceState(null, "", "/")
})

it("builds root-first parent groups without depending on the input array order", () => {
  const forest = conversationForest([leaf, other, root, first], "root")
  expect(forest).toHaveLength(1)
  expect(forest[0].node.id).toBe("root")
  expect(forest[0].children.map((branch) => branch.node.id)).toEqual(["other", "first"])
  expect(forest[0].children[1].children[0].node.id).toBe("leaf")
})

it("guards duplicate ids and cycles and keeps authorized disconnected nodes available", () => {
  const cyclic = [node("a", "A", "b"), node("b", "B", "a")]
  const forest = conversationForest(
    [root, first, { ...first, title: "Duplicate" }, node("orphan", "Orphan", "missing"), ...cyclic],
    "root",
  )
  expect(ids(forest).sort()).toEqual(["a", "b", "first", "orphan", "root"])
  expect(conversationForest([], "missing")).toEqual([])
})

it("renders nested navigable topics, focuses the current one and makes no network requests", () => {
  const fetch = vi.fn()
  vi.stubGlobal("fetch", fetch)
  try {
    render(<ConversationMap {...props} />)
    const dialog = screen.getByRole("dialog", { name: "Conversation map" })
    expect(dialog).toHaveAttribute("open")
    const current = within(dialog).getByRole("link", {
      name: 'Open "Multi-head attention", current topic',
    })
    expect(current).toHaveAttribute("aria-current", "page")
    expect(current).toHaveFocus()
    expect(within(dialog).getByRole("link", { name: 'Open "Root question"' })).toHaveAttribute(
      "href",
      "#topic=root&share=reader",
    )
    expect(within(dialog).getByText("Root")).toBeVisible()
    expect(within(dialog).getByText("Current")).toBeVisible()
    expect(within(dialog).getByText("4 topics in this conversation")).toBeVisible()
    expect(fetch).not.toHaveBeenCalled()
  } finally {
    vi.unstubAllGlobals()
  }
})

it("navigates via links without creating nodes and preserves modified-link browser behavior", async () => {
  render(<ConversationMap {...props} />)
  const link = screen.getByRole("link", { name: 'Open "Other topic"' })
  fireEvent.click(link, { ctrlKey: true })
  expect(props.onNavigate).not.toHaveBeenCalled()
  link.focus()
  await userEvent.setup().keyboard("{Enter}")
  expect(props.onNavigate).toHaveBeenCalledExactlyOnceWith("other")
})

it("supports close, native Escape cancellation and backdrop dismissal but not inside clicks", async () => {
  render(<ConversationMap {...props} />)
  const dialog = screen.getByRole("dialog", { name: "Conversation map" })
  const user = userEvent.setup()
  await user.click(within(dialog).getByRole("heading", { name: "Conversation map" }))
  expect(props.onClose).not.toHaveBeenCalled()
  await user.click(within(dialog).getByRole("button", { name: "Close conversation map" }))
  expect(props.onClose).toHaveBeenCalledTimes(1)
  fireEvent(dialog, new Event("cancel", { cancelable: true }))
  expect(props.onClose).toHaveBeenCalledTimes(2)
  fireEvent.click(dialog)
  expect(props.onClose).toHaveBeenCalledTimes(3)
})

it("shows only supplied shared metadata, including long Unicode titles and root-only maps", () => {
  const title = "多頭注意機構🧠".repeat(30)
  const { rerender } = render(
    <ConversationMap {...props} shared nodes={[root, { ...first, title }]} activeId="first" />,
  )
  const dialog = screen.getByRole("dialog", { name: "Conversation map" })
  expect(
    within(dialog).getByText("Only topics included in this shared conversation are shown."),
  ).toBeVisible()
  expect(
    within(dialog).getByRole("link", { name: `Open "${title}", current topic` }),
  ).toBeInTheDocument()
  expect(within(dialog).queryByRole("link", { name: 'Open "Other topic"' })).not.toBeInTheDocument()
  expect(within(dialog).getByText("2 topics in this share")).toBeVisible()
  rerender(<ConversationMap {...props} nodes={[root]} activeId="root" />)
  expect(within(dialog).getByText("1 topic in this conversation")).toBeVisible()
})

it("handles empty metadata with a focused close control", () => {
  render(<ConversationMap {...props} nodes={[]} activeId="missing" />)
  expect(screen.getByText("No saved topics are available.")).toBeVisible()
  expect(screen.getByRole("button", { name: "Close conversation map" })).toHaveFocus()
})

it("wraps keyboard focus between the dialog's first and last controls", async () => {
  render(<ConversationMap {...props} />)
  const user = userEvent.setup()
  const close = screen.getByRole("button", { name: "Close conversation map" })
  close.focus()
  await user.tab({ shift: true })
  expect(screen.getByRole("link", { name: 'Open "Other topic"' })).toHaveFocus()
  await user.tab()
  expect(close).toHaveFocus()
})

it("centers parents across leaf columns and removes collapsed descendants", () => {
  const forest = conversationForest(props.nodes, "root")
  const expanded = flowPlacement(forest, new Set())
  expect(expanded.columns).toBe(2)
  expect(expanded.items.map(({ depth, start, end }) => [depth, start, end])).toEqual([
    [0, 1, 3],
    [1, 1, 2],
    [2, 1, 2],
    [1, 2, 3],
  ])
  expect(flowPlacement(forest, new Set(["root"])).items).toHaveLength(1)
  expect([...currentMapPath(props.nodes, "leaf")]).toEqual(["leaf", "first", "root"])
})

it("uses immutable origin metadata even when the parent history is unloaded", () => {
  expect(
    branchOrigin({ ...leaf, origin_prompt: "Original question", origin_turn_number: 2 }, first),
  ).toEqual({ parent: "Attention", prompt: "Original question", number: 2 })
  expect(branchOrigin(leaf, first)).toEqual({
    parent: "Attention",
    prompt: undefined,
    number: undefined,
  })
})

it("collapses and expands saved subtrees and provides bounded zoom", async () => {
  render(<ConversationMap {...props} />)
  const user = userEvent.setup()
  await user.click(screen.getByRole("button", { name: "Collapse all" }))
  expect(screen.getAllByRole("link")).toHaveLength(1)
  await user.click(screen.getByRole("button", { name: "Expand all" }))
  expect(screen.getAllByRole("link")).toHaveLength(4)
  await user.click(screen.getByRole("button", { name: "Zoom out" }))
  expect(screen.getByRole("button", { name: "Reset map zoom" })).toHaveTextContent("75%")
})

it("keeps ancestry highlighting without redundant parent labels or triangle markers", () => {
  const { container } = render(<ConversationMap {...props} />)
  expect(screen.queryByText("On your path")).not.toBeInTheDocument()
  expect(screen.queryByText(/^From /)).not.toBeInTheDocument()
  expect(container.querySelector("marker, [marker-end]")).toBeNull()
  expect(container.querySelector('[data-map-node="first"]')).toHaveAttribute("data-on-path", "true")
})

it("shows only an arrow and count on branch toggles while retaining explicit accessible actions", async () => {
  render(<ConversationMap {...props} />)
  const toggle = screen.getByRole("button", { name: 'Collapse branches from "Root question"' })
  expect(toggle).toHaveTextContent(/^2 branches$/)
  expect(toggle).toHaveAttribute("title", 'Collapse branches from "Root question"')
  expect(toggle).toHaveAttribute("aria-expanded", "true")
  await userEvent.setup().click(toggle)
  expect(
    screen.getByRole("button", { name: 'Expand branches from "Root question"' }),
  ).toHaveTextContent(/^2 branches$/)
  expect(toggle).toHaveAttribute("aria-expanded", "false")
})

it("shows the original question without an answer-number prefix", () => {
  const { container } = render(
    <ConversationMap
      {...props}
      nodes={[
        root,
        first,
        { ...leaf, origin_prompt: "Why use multiple attention heads?", origin_turn_number: 2 },
        other,
      ]}
    />,
  )
  const preview = container.querySelector(".conversation-map-origin")
  expect(preview).toHaveTextContent(/^Why use multiple attention heads\?$/)
  expect(preview).toHaveAttribute("title", "Why use multiple attention heads?")
  expect(screen.queryByText(/Answer 2:/)).not.toBeInTheDocument()
})
