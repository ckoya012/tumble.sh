import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import {
  ApiRequestError,
  assessSketch,
  fetchSketchboard,
  recognizeSketch,
  saveSketchboard,
  type SketchBoard,
  type SketchStroke,
} from "../../../../../apps/web/src/shared/lib/api"
import { Sketchboard } from "../../../../../apps/web/src/features/learning/sketchboard/Sketchboard"
import { SketchboardActivity } from "../../../../../apps/web/src/features/learning/sketchboard/SketchboardActivity"

vi.mock("../../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../../apps/web/src/shared/lib/api")>()),
  fetchSketchboard: vi.fn(),
  saveSketchboard: vi.fn(),
  recognizeSketch: vi.fn(),
  assessSketch: vi.fn(),
}))

vi.mock("../../../../../apps/web/src/features/learning/sketchboard/SketchCanvas", () => ({
  SketchCanvas: ({
    onStroke,
    disabled,
  }: {
    onStroke: (stroke: SketchStroke) => void
    disabled: boolean
  }) => (
    <button
      disabled={disabled}
      onClick={() => onStroke({ tool: "pen", color: "#202722", points: [[0.1, 0.2]] })}
    >
      Draw test stroke
    </button>
  ),
}))

vi.mock(
  "../../../../../apps/web/src/features/learning/sketchboard/sketch-drawing",
  async (original) => ({
    ...(await original<
      typeof import("../../../../../apps/web/src/features/learning/sketchboard/sketch-drawing")
    >()),
    sketchPng: () => "data:image/png;base64,test",
  }),
)

// Paused for MVP; keep coverage ready for the feature's return.
describe.skip("Sketchboard — paused for MVP", () => {
  const empty: SketchBoard = {
    revision: 0,
    document: { strokes: [], focus: "", interpretation: "" },
    recognition: null,
    recognition_stale: false,
    assessment: null,
    assessment_stale: false,
    assessment_sources: [],
    assessment_total_answers: 0,
    assessment_shortened: false,
    vision_available: false,
    vision_provider: null,
    assessment_available: true,
    updated_at: null,
  }

  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
    vi.resetAllMocks()
  })

  it("supports manual review without recognition and persists before assessing", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSketchboard).mockResolvedValue(empty)
    vi.mocked(saveSketchboard).mockImplementation(async (_id, _revision, document) => ({
      ...empty,
      revision: 1,
      document,
    }))
    vi.mocked(assessSketch).mockResolvedValue({
      ...empty,
      revision: 2,
      document: { ...empty.document, interpretation: "A connects to B" },
      assessment: { correct: [{ text: "A useful connection", sources: [1] }], improvements: [] },
    })
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Interpretation" })).toBeEnabled(),
    )
    expect(screen.queryByText(/Drawing recognition isn’t configured/)).not.toBeInTheDocument()
    expect(recognizeSketch).not.toHaveBeenCalled()
    expect(screen.getByRole("button", { name: "Check understanding" })).toBeDisabled()
    await user.type(screen.getByRole("textbox", { name: "Interpretation" }), "A connects to B")
    expect(screen.getByRole("button", { name: "Check understanding" })).toBeEnabled()
    await user.click(screen.getByRole("button", { name: "Check understanding" }))
    expect(await screen.findByText("A useful connection")).toBeVisible()
    await waitFor(() =>
      expect(screen.getByLabelText("Sketch understanding feedback")).toHaveFocus(),
    )
    expect(saveSketchboard).toHaveBeenCalledWith(
      "exp",
      0,
      expect.objectContaining({ interpretation: "A connects to B" }),
      "owner",
      expect.any(AbortSignal),
    )
    expect(assessSketch).toHaveBeenCalledWith("exp", 1, true, "owner", expect.any(AbortSignal))
    await user.type(screen.getByRole("textbox", { name: "Interpretation" }), " and C")
    expect(screen.queryByRole("checkbox", { name: /I reviewed/ })).not.toBeInTheDocument()
    expect(screen.getByText(/This feedback describes an earlier sketch/)).toBeVisible()
  })

  it("requires image consent and never assesses a recognized interpretation automatically", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSketchboard).mockResolvedValue({ ...empty, vision_available: true })
    vi.mocked(saveSketchboard).mockImplementation(async (_id, _revision, document) => ({
      ...empty,
      vision_available: true,
      revision: 1,
      document,
    }))
    vi.mocked(recognizeSketch).mockResolvedValue({
      ...empty,
      revision: 2,
      vision_available: true,
      document: { ...empty.document, interpretation: "Possibly A to B" },
      recognition: { interpretation: "Possibly A to B", uncertainties: ["Arrow unclear"] },
    })
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Draw test stroke" })).toBeEnabled(),
    )
    await user.click(screen.getByRole("button", { name: "Draw test stroke" }))
    expect(screen.getByRole("button", { name: "Recognize drawing" })).toBeDisabled()
    await user.click(
      screen.getByRole("checkbox", { name: "Allow sending this drawing for recognition" }),
    )
    await user.click(screen.getByRole("button", { name: "Recognize drawing" }))
    expect(await screen.findByDisplayValue("Possibly A to B")).toBeVisible()
    expect(screen.getByText("Arrow unclear")).toBeVisible()
    expect(assessSketch).not.toHaveBeenCalled()
    expect(screen.queryByRole("checkbox", { name: /I reviewed/ })).not.toBeInTheDocument()
  })

  it("retains unsaved work on conflict and requires confirmation to discard it on close", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSketchboard).mockResolvedValue(empty)
    vi.mocked(saveSketchboard).mockRejectedValue(new ApiRequestError("Changed in another tab", 409))
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false)
    render(<Sketchboard explorationId="exp" token="owner" />)
    const trigger = screen.getByRole("button", { name: "Sketchboard" })
    await user.click(trigger)
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Interpretation" })).toBeEnabled(),
    )
    await user.type(screen.getByRole("textbox", { name: "Interpretation" }), "Keep my work")
    await user.click(screen.getByRole("button", { name: "Save sketchboard" }))
    expect(await screen.findByRole("alert")).toHaveTextContent("Changed in another tab")
    expect(screen.getByDisplayValue("Keep my work")).toBeVisible()
    await user.click(screen.getByRole("button", { name: "Close learning activity" }))
    expect(confirm).toHaveBeenCalled()
    expect(screen.getByRole("dialog")).toBeVisible()
    confirm.mockReturnValue(true)
    fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }))
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    expect(trigger).toHaveFocus()
  })

  it("keeps a concise lead and moves drawing instructions behind an info icon", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSketchboard).mockResolvedValue(empty)
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    expect(
      screen.getByText(
        "Draw concepts and connections, review what was recognized, then check your understanding.",
      ),
    ).toBeVisible()
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Interpretation" })).toBeEnabled(),
    )
    expect(screen.queryByText(/Use a mouse, finger or stylus/)).not.toBeInTheDocument()
    expect(screen.queryByText(/Drawing recognition isn’t configured/)).not.toBeInTheDocument()
    expect(screen.queryByText(/Checks use saved exploration answers/)).not.toBeInTheDocument()
    expect(screen.getByRole("textbox", { name: "Interpretation" })).toHaveAttribute(
      "placeholder",
      "Describe the concepts, labels, arrow directions and relationships in your sketch.",
    )
    const info = screen.getByRole("button", { name: "Drawing tips" })
    await user.click(info)
    expect(screen.getByRole("tooltip")).toHaveTextContent(
      "Use a mouse, finger or stylus. Scroll outside the drawing area. Undo/redo works one stroke at a time; redo history lasts until you close the board.",
    )
    expect(info).toHaveAccessibleDescription(/Use a mouse, finger or stylus/)
    await user.keyboard("{Escape}")
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
    expect(
      screen.queryByRole("checkbox", { name: /I reviewed this interpretation/ }),
    ).not.toBeInTheDocument()
  })

  it("shows assessment progress only on the checking button", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSketchboard).mockResolvedValue({
      ...empty,
      revision: 1,
      document: { ...empty.document, interpretation: "A connects to B" },
    })
    vi.mocked(assessSketch).mockImplementation(() => new Promise(() => {}))
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Check understanding" })).toBeEnabled(),
    )
    expect(document.querySelector(".sketch-check-spinner")).toBeNull()
    await user.click(screen.getByRole("button", { name: "Check understanding" }))
    const checking = screen.getByRole("button", { name: "Checking…" })
    expect(checking).toBeDisabled()
    expect(checking).toHaveAttribute("aria-busy", "true")
    expect(checking.querySelector(".sketch-check-spinner")).toHaveAttribute("aria-hidden", "true")
    expect(screen.queryByText("Checking understanding…")).not.toBeInTheDocument()
  })

  it("shows only correct relationships and actionable improvements without overview or empty sections", async () => {
    vi.mocked(fetchSketchboard).mockResolvedValue({
      ...empty,
      revision: 1,
      assessment: {
        correct: [{ text: "You correctly identified acetyl-CoA.", sources: [1] }],
        improvements: [
          { text: "Acetyl-CoA combines with oxaloacetate to form citrate.", sources: [1] },
        ],
      },
    })
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    expect(await screen.findByRole("heading", { name: "Feedback" })).toBeVisible()
    expect(screen.getByRole("heading", { name: "Correct relationships" })).toBeVisible()
    expect(screen.getByRole("heading", { name: "Improvements" })).toBeVisible()
    expect(screen.getByText("Acetyl-CoA combines with oxaloacetate to form citrate.")).toBeVisible()
    for (const heading of ["Possible gaps", "Relationships to revisit", "Suggested next steps"])
      expect(screen.queryByRole("heading", { name: heading })).not.toBeInTheDocument()
    expect(screen.queryByText("None identified from the included answers.")).not.toBeInTheDocument()
    expect(screen.getAllByRole("link", { name: "Sketch feedback source 1" })).toHaveLength(2)
    expect(assessSketch).not.toHaveBeenCalled()
  })

  it("hides empty feedback categories", async () => {
    vi.mocked(fetchSketchboard).mockResolvedValue({
      ...empty,
      revision: 1,
      assessment: {
        correct: [],
        improvements: [{ text: "Clarify the arrow direction.", sources: [1] }],
      },
    })
    render(<SketchboardActivity explorationId="exp" token="owner" />)
    expect(await screen.findByRole("heading", { name: "Improvements" })).toBeVisible()
    expect(screen.queryByRole("heading", { name: "Correct relationships" })).not.toBeInTheDocument()
    expect(screen.queryByText("None identified from the included answers.")).not.toBeInTheDocument()
  })
})
