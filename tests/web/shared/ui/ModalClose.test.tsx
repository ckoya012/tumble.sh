import { cleanup, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import { createRef } from "react"
import { ModalClose } from "../../../../apps/web/src/shared/ui/ModalClose"
import { DeleteChatDialog } from "../../../../apps/web/src/features/sidebar/DeleteChatDialog"

afterEach(cleanup)

it("uses a named icon-only control and preserves refs", async () => {
  const user = userEvent.setup()
  const close = vi.fn()
  const ref = createRef<HTMLButtonElement>()
  render(<ModalClose label="Close help" ref={ref} onClick={close} />)
  const button = screen.getByRole("button", { name: "Close help" })
  expect(button.textContent).toBe("")
  expect(button.querySelector("svg")).toHaveAttribute("aria-hidden", "true")
  expect(button).toHaveAttribute("title", "Close help")
  expect(ref.current).toBe(button)
  await user.click(button)
  expect(close).toHaveBeenCalledOnce()
})

it("adds a deletion dismiss icon without changing initial safe focus or pending protection", async () => {
  const user = userEvent.setup()
  const cancel = vi.fn()
  const { rerender } = render(
    <DeleteChatDialog
      title="Topic"
      localOnly={false}
      pending={false}
      error={null}
      onCancel={cancel}
      onConfirm={vi.fn()}
    />,
  )
  expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus()
  const close = screen.getByRole("button", { name: "Close deletion confirmation" })
  await user.click(close)
  expect(cancel).toHaveBeenCalledOnce()
  rerender(
    <DeleteChatDialog
      title="Topic"
      localOnly={false}
      pending={true}
      error={null}
      onCancel={cancel}
      onConfirm={vi.fn()}
    />,
  )
  expect(close).toBeDisabled()
  await user.click(close)
  expect(cancel).toHaveBeenCalledOnce()
})
