import { cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import {
  breadcrumbItems,
  ConversationBreadcrumbs,
} from "../../../../apps/web/src/features/workspace/ConversationBreadcrumbs"
import type { ConversationNode } from "../../../../apps/web/src/shared/lib/api"
const path = Array.from(
  { length: 5 },
  (_, index) => ({ id: String(index), title: `Topic ${index}` }) as ConversationNode,
)
afterEach(cleanup)
it("keeps short paths and compacts deep paths to root, map, parent and current", () => {
  expect(breadcrumbItems(path.slice(0, 3))).toEqual(path.slice(0, 3))
  expect(breadcrumbItems(path)).toEqual([path[0], "ellipsis", path[3], path[4]])
})
it("labels the root and current topic and provides an accessible map shortcut", () => {
  render(
    <ConversationBreadcrumbs
      path={path}
      activeId="4"
      mapId="map"
      mapOpen={false}
      onNavigate={vi.fn()}
      onOpenMap={vi.fn()}
    />,
  )
  expect(screen.getByRole("button", { name: 'Root: "Topic 0"' })).toHaveTextContent("Root")
  expect(screen.getByRole("button", { name: 'Open "Topic 4", current topic' })).toHaveAttribute(
    "aria-current",
    "page",
  )
  expect(screen.getByRole("button", { name: "Open full conversation map" })).toHaveAttribute(
    "aria-controls",
    "map",
  )
  expect(screen.queryByText("Topic 1")).not.toBeInTheDocument()
})

it("reveals authorized child branches on hover and supports keyboard navigation", () => {
  const navigate = vi.fn()
  const nodes = path.map((node, index) => ({
    ...node,
    parent_id: index ? String(index - 1) : null,
  }))
  render(
    <ConversationBreadcrumbs
      nodes={nodes}
      path={nodes.slice(0, 3)}
      activeId="2"
      mapId="map"
      mapOpen={false}
      onNavigate={navigate}
      onOpenMap={vi.fn()}
    />,
  )
  const root = screen.getByRole("button", { name: 'Root: "Topic 0"' })
  fireEvent.mouseEnter(root)
  const popup = screen.getByRole("region", { name: 'Branches from "Topic 0"' })
  expect(within(popup).getByRole("button", { name: 'Open "Topic 1"' })).toBeInTheDocument()
  expect(within(popup).queryByRole("button", { name: 'Open "Topic 2"' })).not.toBeInTheDocument()
  fireEvent.click(within(popup).getByRole("button", { name: 'Open "Topic 1"' }))
  expect(navigate).toHaveBeenCalledWith("1")
  expect(screen.queryByRole("region")).not.toBeInTheDocument()
})

it("shows a compact branch chevron only on topics with children", () => {
  const nodes = path
    .slice(0, 3)
    .map((node, index) => ({ ...node, parent_id: index ? String(index - 1) : null }))
  render(
    <ConversationBreadcrumbs
      nodes={nodes}
      path={nodes}
      activeId="2"
      mapId="map"
      mapOpen={false}
      onNavigate={vi.fn()}
      onOpenMap={vi.fn()}
    />,
  )
  for (const name of ['Root: "Topic 0"', 'Open "Topic 1"']) {
    const chevron = screen.getByRole("button", { name }).querySelector(".breadcrumb-branch-chevron")
    expect(chevron).toHaveAttribute("aria-hidden", "true")
  }
  expect(
    screen
      .getByRole("button", { name: 'Open "Topic 2", current topic' })
      .querySelector(".breadcrumb-branch-chevron"),
  ).toBeNull()
})

it("prefixes roadmap conversations with All Roadmaps before Root", () => {
  render(
    <ConversationBreadcrumbs
      showRoadmaps
      path={path}
      activeId="4"
      mapId="map"
      mapOpen={false}
      onNavigate={vi.fn()}
      onOpenMap={vi.fn()}
    />,
  )
  const nav = screen.getByRole("navigation", { name: "Current conversation path" })
  const items = within(nav).getAllByRole("listitem")
  expect(within(items[0]).getByRole("link", { name: "All Roadmaps" })).toHaveAttribute(
    "href",
    "/roadmaps",
  )
  expect(within(items[1]).getByRole("button", { name: 'Root: "Topic 0"' })).toHaveTextContent(
    "Root",
  )
  expect(
    within(nav).getByRole("button", { name: 'Open "Topic 4", current topic' }),
  ).toBeInTheDocument()
})

it("leaves ordinary conversation breadcrumbs unchanged", () => {
  render(
    <ConversationBreadcrumbs
      path={path.slice(0, 1)}
      activeId="0"
      mapId="map"
      mapOpen={false}
      onNavigate={vi.fn()}
      onOpenMap={vi.fn()}
    />,
  )
  expect(screen.queryByRole("link", { name: "All Roadmaps" })).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: 'Root: "Topic 0", current topic' })).toHaveTextContent(
    "Root",
  )
})
