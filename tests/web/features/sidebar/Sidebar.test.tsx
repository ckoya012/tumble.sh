import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, expect, it } from "vitest"
import { Sidebar } from "../../../../apps/web/src/features/sidebar/Sidebar"
import {
  forgetExploration,
  readRecent,
  rememberExploration,
} from "../../../../apps/web/src/shared/lib/storage"
import { navigate } from "../../../../apps/web/src/app/use-location"

afterEach(() => {
  cleanup()
  localStorage.clear()
  window.history.replaceState(null, "", "/")
})
function save(id: string, title: string, nodeId = "root") {
  rememberExploration({ explorationId: id, title, nodeId })
}
function history() {
  return within(screen.getByRole("navigation", { name: "Saved explorations" }))
}

it("keeps saved branches visible without a redundant title-only search", () => {
  save("one", "GPU chips", "branch")
  save("two", "Transformers")
  render(
    <Sidebar>
      <main>Current workspace</main>
    </Sidebar>,
  )
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  expect(
    screen.queryByText("Saved in this browser. Search matches chat titles."),
  ).not.toBeInTheDocument()
  expect(screen.queryByRole("searchbox")).not.toBeInTheDocument()
  expect(history().getByRole("link", { name: 'Open "GPU chips"' })).toHaveAttribute(
    "href",
    "/e/one/branch",
  )
  expect(history().getByRole("link", { name: 'Open "Transformers"' })).toBeInTheDocument()
  fireEvent.click(history().getByRole("link", { name: 'Open "GPU chips"' }))
  expect(window.location.pathname).toBe("/e/one/branch")
  expect(history().getByRole("link", { name: 'Open "GPU chips"' })).toHaveAttribute(
    "aria-current",
    "page",
  )
  expect(screen.getByText("Current workspace")).toBeInTheDocument()
})

it("refreshes same-tab and cross-tab history, including deletion", () => {
  render(
    <Sidebar>
      <main />
    </Sidebar>,
  )
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  act(() => save("one", "New question"))
  expect(history().getByRole("link", { name: 'Open "New question"' })).toBeInTheDocument()
  act(() => forgetExploration("one"))
  expect(history().queryByRole("link")).not.toBeInTheDocument()
  localStorage.setItem(
    "tumble:recent",
    JSON.stringify([
      {
        explorationId: "two",
        nodeId: "node",
        title: "Other tab",
        updatedAt: new Date().toISOString(),
      },
    ]),
  )
  fireEvent(window, new StorageEvent("storage", { key: "tumble:recent" }))
  expect(history().getByRole("link", { name: 'Open "Other tab"' })).toBeInTheDocument()
})

it("starts collapsed on a new page load and expands without unmounting", () => {
  const { unmount } = render(
    <Sidebar>
      <input aria-label="Draft" defaultValue="Keep this" />
    </Sidebar>,
  )
  expect(screen.getByRole("button", { name: "Expand sidebar" })).toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  expect(screen.getByLabelText("Draft")).toHaveValue("Keep this")
  expect(localStorage.getItem("tumble:sidebar-collapsed")).toBeNull()
  expect(screen.getByRole("button", { name: "Collapse sidebar" })).toHaveFocus()
  unmount()
  render(
    <Sidebar>
      <main />
    </Sidebar>,
  )
  expect(screen.getByRole("button", { name: "Expand sidebar" })).toBeInTheDocument()
})

it("opens a modal drawer and dismisses on Escape or navigation", () => {
  save("one", "Saved chat")
  render(
    <Sidebar>
      <main />
    </Sidebar>,
  )
  const trigger = screen.getByRole("button", { name: "Open saved explorations" })
  fireEvent.click(trigger)
  const drawer = screen.getByRole("dialog", { name: "Saved explorations" })
  expect(drawer).toHaveAttribute("open")
  fireEvent(drawer, new Event("cancel", { bubbles: false, cancelable: true }))
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute("aria-expanded", "false")
  fireEvent.click(trigger)
  fireEvent.click(
    within(screen.getByRole("dialog")).getByRole("link", { name: 'Open "Saved chat"' }),
  )
  expect(trigger).toHaveAttribute("aria-expanded", "false")
})

it("does not expose private history on shared routes", () => {
  save("private", "Private topic")
  window.history.replaceState(null, "", "/e/shared/root#share=read-only")
  render(
    <Sidebar>
      <main />
    </Sidebar>,
  )
  expect(screen.queryByRole("link", { name: 'Open "Private topic"' })).not.toBeInTheDocument()
  expect(screen.queryByRole("searchbox")).not.toBeInTheDocument()
  act(() => navigate("/"))
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  expect(history().getByRole("link", { name: 'Open "Private topic"' })).toBeInTheDocument()
})

it("retains up to 200 future chats, deduplicates and preserves resume location", () => {
  for (let i = 0; i < 205; i++) save(String(i), `Topic ${i}`)
  save("204", "Topic 204", "latest-branch")
  expect(readRecent()).toHaveLength(200)
  expect(readRecent()[0]).toMatchObject({ explorationId: "204", nodeId: "latest-branch" })
  expect(readRecent().some((item) => item.explorationId === "0")).toBe(false)
})

it("supports bounded keyboard resizing, persistence and collapse without losing the draft", () => {
  render(
    <Sidebar>
      <input aria-label="Draft" defaultValue="Keep this question" />
    </Sidebar>,
  )
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  const separator = screen.getByRole("separator", { name: "Resize sidebar" })
  expect(separator).toHaveAttribute("aria-valuenow", "300")
  fireEvent.keyDown(separator, { key: "ArrowRight" })
  expect(separator).toHaveAttribute("aria-valuenow", "316")
  expect(localStorage.getItem("tumble:sidebar-width")).toBe("316")
  fireEvent.keyDown(separator, { key: "End" })
  expect(separator).toHaveAttribute("aria-valuenow", "480")
  fireEvent.keyDown(separator, { key: "Home" })
  expect(separator).toHaveAttribute("aria-valuenow", "260")
  fireEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }))
  expect(screen.queryByRole("separator")).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
  expect(screen.getByRole("separator")).toHaveAttribute("aria-valuenow", "260")
  expect(screen.getByLabelText("Draft")).toHaveValue("Keep this question")
})

it("opens the unified full-content search from the collapsed rail", () => {
  save("one", "GPU chips")
  render(
    <Sidebar>
      <textarea id="topic" aria-label="Question" />
    </Sidebar>,
  )
  fireEvent.click(screen.getByRole("button", { name: "Search explorations" }))
  expect(screen.getByRole("dialog", { name: "Search explorations" })).toBeInTheDocument()
  expect(screen.getByPlaceholderText("Search explorations")).toHaveFocus()
})

it("focuses the homepage composer from the rail without conflating the home and expand actions", () => {
  render(
    <Sidebar>
      <textarea id="topic" aria-label="Question" defaultValue="My draft" />
    </Sidebar>,
  )
  const rail = screen.getByRole("complementary", { name: "Learning navigation" })
  expect(within(rail).getByRole("button", { name: "Tumble home" })).toBeInTheDocument()
  expect(within(rail).getByRole("button", { name: "Expand sidebar" })).toBeInTheDocument()
  fireEvent.click(within(rail).getByRole("button", { name: "New exploration" }))
  expect(screen.getByLabelText("Question")).toHaveFocus()
  expect(screen.getByLabelText("Question")).toHaveValue("My draft")
  expect(window.location.pathname).toBe("/")
})
