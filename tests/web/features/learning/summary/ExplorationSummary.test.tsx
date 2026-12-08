import { cleanup, render, screen, waitFor, act } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import { ExplorationSummary } from "../../../../../apps/web/src/features/learning/summary/ExplorationSummary"
import {
  createSummary,
  fetchSummary,
  type LearningSummary,
} from "../../../../../apps/web/src/shared/lib/api"

vi.mock("../../../../../apps/web/src/shared/lib/api", () => ({
  createSummary: vi.fn(),
  fetchSummary: vi.fn(),
}))

// Paused for MVP; keep coverage ready for the feature's return.
describe.skip("Exploration Summary — paused for MVP", () => {
  afterEach(() => {
    cleanup()
    vi.resetAllMocks()
  })

  const saved: LearningSummary = {
    id: "saved",
    created_at: "2026-01-01T12:00:00Z",
    stale: false,
    total_answers: 1,
    shortened: false,
    content: {
      concepts: [{ text: "Electrons move between carriers.", sources: [1] }],
      connections: [],
      next_steps: [],
    },
    sources: [
      {
        node_id: "node",
        turn_id: "turn",
        title: "Electron transport chain",
        question: "Explain the process",
        shortened: false,
      },
    ],
  }

  it("loads saved recaps without a model call and generates only after explicit action", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue(null)
    vi.mocked(createSummary).mockResolvedValue(saved)
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    await screen.findByRole("button", { name: "Create summary" })
    expect(
      screen.getByText(
        "A recap of your ideas and suggested next steps, based on up to 30 recent answers. Older, replaced, running and context-stale answers are excluded.",
      ),
    ).toBeVisible()
    expect(screen.queryByText(/not a measure of mastery/)).not.toBeInTheDocument()
    expect(createSummary).not.toHaveBeenCalled()
    await user.click(screen.getByRole("button", { name: "Create summary" }))
    expect(await screen.findByText("Electrons move between carriers.")).toBeVisible()
    expect(createSummary).toHaveBeenCalledWith("exp", "owner", expect.any(AbortSignal))
    expect(screen.getByText(/Based on 1 of 1 eligible/)).toBeVisible()
    await user.click(screen.getByRole("link", { name: "Summary source 1" }))
    expect(screen.getByRole("link", { name: "Electron transport chain" })).toHaveAttribute(
      "href",
      "/e/exp/node#turn=turn",
    )
    expect(screen.getByText("Answer version: turn")).toBeVisible()
  })

  it("shows saved coverage without a stale notice or automatic regeneration", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue({
      ...saved,
      stale: true,
      shortened: true,
      total_answers: 5,
    })
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    await screen.findByRole("button", { name: "Update summary" })
    expect(screen.queryByText(/This exploration has changed/)).not.toBeInTheDocument()
    expect(screen.getByText(/Based on 1 of 5 eligible saved answers/)).toBeVisible()
    expect(screen.queryByText(/Some answers were omitted or shortened/)).not.toBeInTheDocument()
    expect(createSummary).not.toHaveBeenCalled()
    await user.click(screen.getByRole("button", { name: "Close learning activity" }))
    expect(screen.getByRole("button", { name: "Summarize exploration" })).toHaveFocus()
  })

  it("keeps a saved summary visible when an explicit update fails", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue(saved)
    vi.mocked(createSummary).mockRejectedValue(new Error("Temporarily unavailable"))
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    await user.click(await screen.findByRole("button", { name: "Update summary" }))
    expect(await screen.findByRole("alert")).toHaveTextContent("Temporarily unavailable")
    expect(screen.getByText("Electrons move between carriers.")).toBeVisible()
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Update summary" })).toBeEnabled(),
    )
  })

  it("shows suggested next steps", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue({
      ...saved,
      content: {
        ...saved.content,
        next_steps: [{ text: "Explore proton gradients next.", sources: [1] }],
      },
    })
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    expect(await screen.findByRole("heading", { name: "Suggested next steps" })).toBeVisible()
    expect(screen.getByText("Explore proton gradients next.")).toBeVisible()
  })

  it("uses a single preparing message and spinner until the complete recap is ready", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue(null)
    let finish!: (value: LearningSummary) => void
    vi.mocked(createSummary).mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve
        }),
    )
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    await user.click(await screen.findByRole("button", { name: "Create summary" }))
    const button = screen.getByRole("button", { name: "Preparing summary…" })
    expect(button).toBeDisabled()
    expect(button).toHaveAttribute("aria-busy", "true")
    expect(button.querySelector(".summary-loading-spinner")).toHaveAttribute("aria-hidden", "true")
    expect(screen.getAllByText("Preparing summary…")).toHaveLength(1)
    expect(screen.queryByText("Preparing your exploration recap…")).not.toBeInTheDocument()
    expect(screen.queryByText("Loading summary…")).not.toBeInTheDocument()
    await act(async () => finish(saved))
    expect(screen.queryByText("Preparing summary…")).not.toBeInTheDocument()
    expect(document.querySelector(".summary-loading-spinner")).toBeNull()
    expect(screen.getByRole("heading", { name: "Concepts explored" })).toBeVisible()
  })

  it("places all summary guidance before the update action and generated content", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue({
      ...saved,
      stale: true,
      shortened: true,
      total_answers: 5,
    })
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    const update = await screen.findByRole("button", { name: "Update summary" })
    expect(screen.queryByText(/Source links open the answer location/)).not.toBeInTheDocument()
    const instructions = [
      screen.getByText(/Older, replaced, running and context-stale answers are excluded/),
      screen.getByText(/Based on 1 of 5 eligible saved answers/),
    ]
    for (const text of instructions)
      expect(text.compareDocumentPosition(update) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(
      update.compareDocumentPosition(screen.getByText("Electrons move between carriers.")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy()
  })

  it("renders source links once when a saved item repeats them in its text", async () => {
    const user = userEvent.setup()
    vi.mocked(fetchSummary).mockResolvedValue({
      ...saved,
      content: {
        ...saved.content,
        concepts: [{ text: "Electrons move between carriers. [Sources 1, 2]", sources: [1, 2] }],
      },
    })
    render(<ExplorationSummary explorationId="exp" token="owner" />)
    await user.click(screen.getByRole("button", { name: "Summarize exploration" }))
    expect(await screen.findByText("Electrons move between carriers.")).toBeVisible()
    expect(screen.queryByText(/\[Sources 1, 2\]/)).not.toBeInTheDocument()
    expect(screen.getAllByRole("link", { name: "Summary source 1" })).toHaveLength(1)
    expect(screen.getAllByRole("link", { name: "Summary source 2" })).toHaveLength(1)
  })
})
