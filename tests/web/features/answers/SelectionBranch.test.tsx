import { cleanup, fireEvent, render, screen, waitFor, act } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { SelectionBranch } from "../../../../apps/web/src/features/answers/SelectionBranch"

afterEach(() => {
  window.getSelection()?.removeAllRanges()
  vi.restoreAllMocks()
  cleanup()
})

function select(start: Node, end = start) {
  const range = document.createRange()
  range.setStart(start, 0)
  range.setEnd(end, end.textContent?.length ?? 0)
  window.getSelection()?.removeAllRanges()
  window.getSelection()?.addRange(range)
  fireEvent(document, new Event("selectionchange"))
}

function setup(enabled = true, text = "query vectors") {
  const onBranch = vi.fn()
  render(
    <>
      <SelectionBranch enabled={enabled} onBranch={onBranch}>
        <p>{text}</p>
      </SelectionBranch>
      <p>Outside answer</p>
    </>,
  )
  return { onBranch, node: screen.getByText(text).firstChild! }
}

describe("selection branching", () => {
  it("keeps confirmation pending until branch creation finishes", async () => {
    let finish!: () => void
    const onBranch = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve
        }),
    )
    render(
      <SelectionBranch enabled onBranch={onBranch}>
        <p>Pending phrase</p>
      </SelectionBranch>,
    )
    select(screen.getByText("Pending phrase").firstChild!)
    fireEvent.click(screen.getByRole("button", { name: "Branch" }))
    expect(screen.getByRole("button", { name: "Opening branch…" })).toBeDisabled()
    expect(onBranch).toHaveBeenCalledTimes(1)
    await act(async () => finish())
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
  })

  it("clamps measured popup geometry inside the visual viewport", () => {
    const rectSpy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({ width: 240, height: 60 } as DOMRect)
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value: () => [{ left: 300, top: 120, bottom: 140, width: 30 }],
    })
    const viewport = new EventTarget()
    Object.assign(viewport, { offsetLeft: 20, offsetTop: 90, width: 300, height: 200 })
    const descriptor = Object.getOwnPropertyDescriptor(window, "visualViewport")
    Object.defineProperty(window, "visualViewport", { configurable: true, value: viewport })
    try {
      const { node } = setup()
      select(node)
      expect(screen.getByLabelText("Branch from selection")).toHaveStyle({
        left: "192px",
        top: "148px",
        maxWidth: "284px",
      })
    } finally {
      if (descriptor) Object.defineProperty(window, "visualViewport", descriptor)
      else delete (window as { visualViewport?: unknown }).visualViewport
      delete (Range.prototype as { getClientRects?: unknown }).getClientRects
      rectSpy.mockRestore()
    }
  })

  it("positions the floating actions above the highlighted text and tracks scrolling", () => {
    let top = 180
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value: vi.fn(() => [{ left: 200, top, bottom: top + 20, width: 100 }]),
    })
    const { node } = setup()
    select(node)
    const prompt = screen.getByLabelText("Branch from selection")
    expect(prompt).toHaveStyle({ left: "250px", top: "172px", transform: "translate(-50%, -100%)" })
    top = 20
    fireEvent.scroll(document)
    expect(prompt).toHaveStyle({ top: "48px", transform: "translateX(-50%)" })
    delete (Range.prototype as { getClientRects?: unknown }).getClientRects
  })

  it("anchors an overlong multiline selection to its first visible text line", () => {
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value: () => [
        { left: 0, top: 0, bottom: 0, width: 0 },
        { left: 40, top: -100, bottom: -80, width: 400 },
        { left: 40, top: 180, bottom: 500, width: 600 },
        { left: 100, top: 180, bottom: 200, width: 300 },
        { left: 100, top: 204, bottom: 224, width: 250 },
      ],
    })
    try {
      const { node } = setup(true, "a".repeat(250))
      select(node)
      expect(screen.getByLabelText("Branch from selection")).toHaveStyle({
        left: "250px",
        top: "172px",
      })
      expect(screen.getByRole("status")).toHaveTextContent("200 characters")
      expect(screen.getByRole("button", { name: "Branch" })).toBeDisabled()
    } finally {
      delete (Range.prototype as { getClientRects?: unknown }).getClientRects
    }
  })

  it("hides the tooltip when the highlighted text scrolls out of view", () => {
    let top = 180
    Object.defineProperty(Range.prototype, "getClientRects", {
      configurable: true,
      value: () => [{ left: 100, top, bottom: top + 20, width: 100 }],
    })
    try {
      const { node } = setup(true, "a".repeat(250))
      select(node)
      expect(screen.getByLabelText("Branch from selection")).toBeInTheDocument()
      top = -100
      fireEvent.scroll(document)
      expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
    } finally {
      delete (Range.prototype as { getClientRects?: unknown }).getClientRects
    }
  })

  it("asks for confirmation and branches only on explicit action", async () => {
    const { node, onBranch } = setup()
    select(node)
    expect(screen.getByLabelText("Branch from selection")).toBeInTheDocument()
    expect(onBranch).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole("button", { name: "Branch" }))
    expect(onBranch).toHaveBeenCalledWith("query vectors")
    await waitFor(() =>
      expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument(),
    )
  })

  it("dismisses without branching and supports Escape", () => {
    const { node, onBranch } = setup()
    select(node)
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }))
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
    fireEvent(document, new Event("selectionchange"))
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
    window.getSelection()?.removeAllRanges()
    fireEvent(document, new Event("selectionchange"))
    select(node)
    fireEvent.keyUp(document, { key: "Escape" })
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
    expect(onBranch).not.toHaveBeenCalled()
  })

  it("rejects a selection spanning outside the answer", () => {
    const { node } = setup()
    select(node, screen.getByText("Outside answer").firstChild!)
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
  })

  it("does not offer branches in read-only answers", () => {
    const { node } = setup(false)
    select(node)
    expect(screen.queryByLabelText("Branch from selection")).not.toBeInTheDocument()
  })

  it("explains overlong selections without truncating or submitting", () => {
    const { node, onBranch } = setup(true, "a".repeat(201))
    select(node)
    expect(screen.getByRole("status")).toHaveTextContent("200 characters")
    expect(screen.getByRole("button", { name: "Branch" })).toBeDisabled()
    expect(onBranch).not.toHaveBeenCalled()
  })
})
