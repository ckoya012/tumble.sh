import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it } from "vitest"
import { Help } from "../../../../apps/web/src/shared/ui/Help"

afterEach(cleanup)
it("opens guidance on demand and restores focus when closed", async () => {
  const user = userEvent.setup()
  render(<Help />)
  const trigger = screen.getByRole("button", { name: "Help" })
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
  await user.click(trigger)
  const dialog = screen.getByRole("dialog", { name: "Help & things to know" })
  expect(screen.getByText(/A citation is not a fact-check/)).toBeVisible()
  expect(screen.getByRole("heading", { name: "Recent articles" })).toBeVisible()
  expect(screen.getByText(/not a complete live feed/)).toBeVisible()
  expect(screen.getByText(/they do not switch the model’s knowledge off/)).toBeVisible()
  expect(screen.getByRole("button", { name: "Close help" })).toHaveFocus()
  await user.click(screen.getByRole("button", { name: "Close help" }))
  expect(dialog).not.toBeInTheDocument()
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute("aria-expanded", "false")
})
it("dismisses on native Escape cancellation without closing on content clicks", async () => {
  const user = userEvent.setup()
  render(<Help />)
  await user.click(screen.getByRole("button", { name: "Help" }))
  await user.click(screen.getByRole("heading", { name: "Read sources critically" }))
  const dialog = screen.getByRole("dialog")
  fireEvent(dialog, new Event("cancel", { cancelable: true }))
  expect(dialog).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Help" })).toHaveFocus()
})
