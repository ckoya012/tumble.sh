import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import { LearningDialog } from "../../../../apps/web/src/shared/ui/LearningDialog"

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

// jsdom does not enforce modal inertness. Record the ordering explicitly so these
// checks cannot pass by focusing a background control while the modal is open.
function observeFocus(target: HTMLElement, dialog: HTMLDialogElement) {
  const modalStates: boolean[] = []
  const focus = target.focus.bind(target)
  vi.spyOn(target, "focus").mockImplementation((options) => {
    modalStates.push(dialog.open)
    if (!dialog.open) focus(options)
  })
  return modalStates
}

it.each(["button", "cancel"])(
  "returns focus only after closing the native modal (%s)",
  async (dismissal) => {
    const user = userEvent.setup()
    render(
      <LearningDialog label="Quiz" title="Practice">
        <p>Activity content</p>
      </LearningDialog>,
    )
    const trigger = screen.getByRole("button", { name: "Quiz" })
    await user.click(trigger)
    const dialog = screen.getByRole<HTMLDialogElement>("dialog", { name: "Practice" })
    const states = observeFocus(trigger, dialog)

    if (dismissal === "button") {
      await user.click(screen.getByRole("button", { name: "Close learning activity" }))
    } else {
      fireEvent(dialog, new Event("cancel", { cancelable: true }))
    }

    expect(states).toEqual([false])
    expect(dialog.open).toBe(false)
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    expect(trigger).toHaveFocus()
    expect(trigger).toHaveAttribute("aria-expanded", "false")
  },
)

it("returns focus to the summary when its activity trigger is inside a closed disclosure", async () => {
  const user = userEvent.setup()
  render(
    <details open>
      <summary>More conversation options</summary>
      <LearningDialog label="Sketchboard" title="Sketch">
        <p>Saved drawing</p>
      </LearningDialog>
    </details>,
  )
  await user.click(screen.getByRole("button", { name: "Sketchboard" }))
  const summary = screen.getByText("More conversation options")
  expect(summary.closest("details")).not.toHaveAttribute("open")
  const dialog = screen.getByRole<HTMLDialogElement>("dialog", { name: "Sketch" })
  const states = observeFocus(summary, dialog)
  await user.click(screen.getByRole("button", { name: "Close learning activity" }))

  expect(states).toEqual([false])
  expect(summary).toHaveFocus()
  expect(summary.closest("details")).not.toHaveAttribute("open")
})

it("keeps the modal open when the unsaved-work guard declines dismissal", async () => {
  const user = userEvent.setup()
  const beforeClose = vi.fn().mockReturnValueOnce(false).mockReturnValue(true)
  render(
    <LearningDialog label="Sketchboard" title="Sketch" beforeClose={beforeClose}>
      <p>Unsaved drawing</p>
    </LearningDialog>,
  )
  const trigger = screen.getByRole("button", { name: "Sketchboard" })
  await user.click(trigger)
  const dialog = screen.getByRole<HTMLDialogElement>("dialog", { name: "Sketch" })
  const states = observeFocus(trigger, dialog)
  const close = screen.getByRole("button", { name: "Close learning activity" })
  await user.click(close)
  expect(dialog.open).toBe(true)
  expect(close).toHaveFocus()
  expect(states).toEqual([])

  fireEvent(dialog, new Event("cancel", { cancelable: true }))
  expect(beforeClose).toHaveBeenCalledTimes(2)
  expect(states).toEqual([false])
  expect(trigger).toHaveFocus()
})
