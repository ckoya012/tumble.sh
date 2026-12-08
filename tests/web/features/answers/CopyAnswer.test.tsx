import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { CopyAnswer } from "../../../../apps/web/src/features/answers/CopyAnswer"

const clipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard")
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  if (clipboardDescriptor) Object.defineProperty(navigator, "clipboard", clipboardDescriptor)
  else delete (navigator as { clipboard?: unknown }).clipboard
})

describe("local copy feedback", () => {
  it("resets confirmation after two seconds and cleans up its timer", async () => {
    vi.useFakeTimers()
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    })
    const { unmount } = render(<CopyAnswer response="An answer" />)
    const button = screen.getByRole("button", { name: "Copy answer" })
    expect(button).toHaveAttribute("title", "Copy answer")
    expect(button).toHaveTextContent("")
    expect(button.querySelector('svg[data-icon="copy"]')).toHaveAttribute("aria-hidden", "true")
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Copy answer" }))
    })
    expect(screen.getByRole("button", { name: "Copied" })).toHaveAttribute("title", "Copied")
    expect(
      screen.getByRole("button", { name: "Copied" }).querySelector('svg[data-icon="check"]'),
    ).toBeInTheDocument()
    act(() => {
      vi.advanceTimersByTime(2000)
    })
    expect(screen.getByRole("button", { name: "Copy answer" })).toBeInTheDocument()
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Copy answer" }))
    })
    unmount()
    expect(vi.getTimerCount()).toBe(0)
  })

  it("confirms success at the button without a global notice", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } })
    const { container } = render(<CopyAnswer response="An answer" />)
    fireEvent.click(screen.getByRole("button", { name: "Copy answer" }))
    await screen.findByRole("button", { name: "Copied" })
    expect(writeText).toHaveBeenCalledWith("An answer")
    expect(screen.getByRole("status")).toHaveTextContent("Answer copied")
    expect(container.querySelector(".notice")).not.toBeInTheDocument()
  })

  it("keeps failures local and allows retry", async () => {
    const writeText = vi
      .fn()
      .mockRejectedValueOnce(new Error("Denied"))
      .mockResolvedValue(undefined)
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } })
    render(<CopyAnswer response="An answer" />)
    fireEvent.click(screen.getByRole("button", { name: "Copy answer" }))
    await screen.findByRole("alert")
    expect(screen.getByRole("button", { name: "Retry copying answer" })).toHaveAttribute(
      "title",
      "Retry copying answer",
    )
    fireEvent.click(screen.getByRole("button", { name: "Retry copying answer" }))
    await screen.findByRole("button", { name: "Copied" })
    expect(screen.queryByRole("alert")).not.toBeInTheDocument()
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(2))
  })
})

it("copies prompt text with prompt-specific labels and feedback", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined)
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } })
  render(<CopyAnswer response="Why do batteries work?" kind="prompt" />)
  fireEvent.click(screen.getByRole("button", { name: "Copy prompt" }))
  await screen.findByRole("button", { name: "Copied" })
  expect(writeText).toHaveBeenCalledWith("Why do batteries work?")
  expect(screen.getByRole("status")).toHaveTextContent("Prompt copied to clipboard.")
})
