import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import { RoadmapTopicActions } from "../../../../apps/web/src/features/roadmaps/RoadmapTopicActions"

const base = {
  title: "Python",
  completed: false,
  linked: true,
  disabled: false,
  onToggleComplete: vi.fn(),
  onReset: vi.fn(),
}
afterEach(() => {
  cleanup()
  vi.clearAllMocks()
})

it("uses a labeled, pressed check-circle without visible completion text", () => {
  const { rerender } = render(<RoadmapTopicActions {...base} />)
  const complete = screen.getByRole("button", { name: 'Mark completed: "Python"' })
  expect(complete).toHaveAttribute("title", 'Mark completed: "Python"')
  expect(complete).toHaveAttribute("aria-pressed", "false")
  expect(complete).not.toHaveTextContent("Mark completed")
  expect(complete.querySelector("circle")).toHaveAttribute("fill", "none")
  fireEvent.click(complete)
  expect(base.onToggleComplete).toHaveBeenCalledTimes(1)
  rerender(<RoadmapTopicActions {...base} completed />)
  const incomplete = screen.getByRole("button", { name: 'Mark incomplete: "Python"' })
  expect(incomplete).toHaveAttribute("aria-pressed", "true")
  expect(incomplete.querySelector("circle")).toHaveAttribute("fill", "currentColor")
})

it("reveals reset only in the menu and explains that the saved chat is retained", () => {
  render(<RoadmapTopicActions {...base} />)
  expect(screen.queryByRole("menuitem")).not.toBeInTheDocument()
  fireEvent.click(screen.getByRole("button", { name: 'More actions for "Python"' }))
  const reset = screen.getByRole("menuitem", { name: 'Reset conversation link for "Python"' })
  expect(reset).toHaveTextContent("Reset conversation")
  expect(reset).toHaveAccessibleDescription(
    "Keeps the saved chat. Your next visit starts a new conversation.",
  )
  expect(reset).toHaveFocus()
  fireEvent.click(reset)
  expect(base.onReset).toHaveBeenCalledTimes(1)
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: 'Mark completed: "Python"' })).toHaveFocus()
})

it("supports arrow-key opening, Escape focus return and outside dismissal", () => {
  render(<RoadmapTopicActions {...base} />)
  const trigger = screen.getByRole("button", { name: 'More actions for "Python"' })
  fireEvent.keyDown(trigger, { key: "ArrowDown" })
  expect(trigger).toHaveAttribute("aria-expanded", "true")
  fireEvent.keyDown(screen.getByRole("menuitem"), { key: "Escape" })
  expect(trigger).toHaveFocus()
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
  fireEvent.click(trigger)
  fireEvent.pointerDown(document.body)
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
})

it("omits overflow for unlinked topics and disables actions during creation", () => {
  const { rerender } = render(<RoadmapTopicActions {...base} linked={false} />)
  expect(
    screen.queryByRole("button", { name: 'More actions for "Python"' }),
  ).not.toBeInTheDocument()
  rerender(<RoadmapTopicActions {...base} disabled />)
  expect(screen.getByRole("button", { name: 'Mark completed: "Python"' })).toBeDisabled()
  expect(screen.getByRole("button", { name: 'More actions for "Python"' })).toBeDisabled()
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
})

it("does not reopen an old menu after actions become available again", () => {
  const { rerender } = render(<RoadmapTopicActions {...base} />)
  fireEvent.click(screen.getByRole("button", { name: 'More actions for "Python"' }))
  expect(screen.getByRole("menu")).toBeInTheDocument()
  rerender(<RoadmapTopicActions {...base} disabled />)
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
  rerender(<RoadmapTopicActions {...base} />)
  expect(screen.queryByRole("menu")).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: 'More actions for "Python"' })).toHaveAttribute(
    "aria-expanded",
    "false",
  )
})
