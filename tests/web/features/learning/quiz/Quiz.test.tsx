import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import { Quiz } from "../../../../../apps/web/src/features/learning/quiz/Quiz"
import { createQuiz, gradeQuiz } from "../../../../../apps/web/src/shared/lib/api"
import { deferred } from "../../../support/test-utils"

vi.mock("../../../../../apps/web/src/shared/lib/api", () => ({
  createQuiz: vi.fn(),
  gradeQuiz: vi.fn(),
}))
afterEach(() => {
  cleanup()
  vi.resetAllMocks()
})

function quizWithQuestions(count: number) {
  return {
    id: "quiz",
    turn_id: "turn",
    questions: Array.from({ length: count }, (_, index) => ({
      question: `Question ${index}`,
      choices: ["First", "Second", "Third", "Fourth"],
    })),
  }
}

it.each([3, 4, 5])(
  "generates %i questions on request and grades only after all choices are submitted",
  async (count) => {
    const user = userEvent.setup()
    vi.mocked(createQuiz).mockResolvedValue(quizWithQuestions(count))
    vi.mocked(gradeQuiz).mockResolvedValue({
      score: count,
      total: count,
      feedback: Array.from({ length: count }, () => ({
        correct: 0,
        selected: 0,
        explanation: "Specific feedback",
      })),
    })
    render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
    const trigger = screen.getByRole("button", { name: "Quiz" })
    await user.click(trigger)
    expect(createQuiz).not.toHaveBeenCalled()
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument()
    expect(
      screen.getByText(
        "Practice questions based on this saved answer version. Generated questions can contain mistakes.",
      ),
    ).toBeVisible()

    await user.click(screen.getByRole("button", { name: "Start quiz" }))
    await screen.findByText("1. Question 0")
    expect(createQuiz).toHaveBeenCalledWith(
      "exp",
      "turn",
      "owner",
      expect.any(AbortSignal),
      expect.any(Object),
      expect.any(Function),
    )
    expect(screen.getAllByRole("group")).toHaveLength(count)
    expect(screen.queryByText("Specific feedback")).not.toBeInTheDocument()
    const check = screen.getByRole("button", { name: "Check answers" })
    expect(check).toBeDisabled()
    const groups = screen.getAllByRole("group")
    for (const group of groups.slice(0, -1)) {
      await user.click(within(group).getByRole("radio", { name: "First" }))
    }
    expect(check).toBeDisabled()
    await user.click(within(groups.at(-1)!).getByRole("radio", { name: "First" }))
    expect(gradeQuiz).not.toHaveBeenCalled()
    await user.click(check)
    const result = await screen.findByRole("status")
    expect(result).toHaveTextContent(`Score: ${count} of ${count} correct`)
    expect(result).toHaveFocus()
    expect(gradeQuiz).toHaveBeenCalledWith(
      "exp",
      "quiz",
      Array(count).fill(0),
      "owner",
      expect.any(AbortSignal),
    )
    expect(screen.getAllByText("Specific feedback")).toHaveLength(count)

    await user.click(screen.getByRole("button", { name: "Practice again" }))
    expect(screen.queryByText("Specific feedback")).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Check answers" })).toBeDisabled()
    expect(screen.getAllByRole("radio")).toHaveLength(count * 4)
    expect(
      screen.getAllByRole("radio").every((radio) => !(radio as HTMLInputElement).checked),
    ).toBe(true)
    expect(createQuiz).toHaveBeenCalledTimes(1)
    fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }))
    expect(trigger).toHaveFocus()
  },
)

it("allows retry after an error and aborts the retried request when closed", async () => {
  const user = userEvent.setup()
  const pending = deferred<Awaited<ReturnType<typeof createQuiz>>>()
  vi.mocked(createQuiz)
    .mockRejectedValueOnce(new Error("Provider unavailable"))
    .mockReturnValueOnce(pending.promise)
  render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
  await user.click(screen.getByRole("button", { name: "Quiz" }))
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  expect(await screen.findByRole("alert")).toHaveTextContent("Provider unavailable")
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  expect(createQuiz).toHaveBeenCalledTimes(2)
  const signal = vi.mocked(createQuiz).mock.calls[1][3]!
  await user.click(screen.getByRole("button", { name: "Close learning activity" }))
  expect(signal.aborted).toBe(true)
  await act(async () => pending.resolve(quizWithQuestions(3)))
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
})

it("shows preparation feedback and reveals all questions together when ready", async () => {
  const user = userEvent.setup()
  const pending = deferred<Awaited<ReturnType<typeof createQuiz>>>()
  vi.mocked(createQuiz).mockReturnValue(pending.promise)
  render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
  await user.click(screen.getByRole("button", { name: "Quiz" }))
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  const loading = screen.getByRole("button", { name: "Preparing quiz…" })
  expect(loading).toBeDisabled()
  expect(loading).toHaveAttribute("aria-busy", "true")
  expect(loading.querySelector(".quiz-loading-spinner")).toHaveAttribute("aria-hidden", "true")
  expect(screen.queryByRole("radio")).not.toBeInTheDocument()
  await act(async () => pending.resolve(quizWithQuestions(3)))
  expect(document.querySelector(".quiz-loading-spinner")).toBeNull()
  expect(screen.getAllByRole("group")).toHaveLength(3)
  expect(screen.getByRole("button", { name: "Check answers" })).toBeDisabled()
})

it("allows choosing streamed options before explanations finish and preserves choices on ready", async () => {
  const user = userEvent.setup()
  const pending = deferred<Awaited<ReturnType<typeof createQuiz>>>()
  vi.mocked(createQuiz).mockImplementation((_id, _turn, _token, _signal, _timing, onQuestions) => {
    onQuestions?.({ ...quizWithQuestions(3), id: "provisional" })
    return pending.promise
  })
  render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
  await user.click(screen.getByRole("button", { name: "Quiz" }))
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  for (const group of screen.getAllByRole("group"))
    await user.click(within(group).getByRole("radio", { name: "First" }))
  expect(screen.getByRole("button", { name: "Finishing quiz…" })).toBeDisabled()
  expect(gradeQuiz).not.toHaveBeenCalled()
  await act(async () => pending.resolve(quizWithQuestions(3)))
  expect(screen.getAllByRole("radio", { checked: true })).toHaveLength(3)
  expect(screen.getByRole("button", { name: "Check answers" })).toBeEnabled()
})

it("discards a failed provisional quiz and offers retry", async () => {
  const user = userEvent.setup()
  vi.mocked(createQuiz).mockImplementation(
    async (_id, _turn, _token, _signal, _timing, onQuestions) => {
      onQuestions?.(quizWithQuestions(3))
      throw new Error("Generation interrupted")
    },
  )
  render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
  await user.click(screen.getByRole("button", { name: "Quiz" }))
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  expect(await screen.findByRole("alert")).toHaveTextContent("Generation interrupted")
  expect(screen.queryByRole("radio")).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Start quiz" })).toBeEnabled()
})

it("distinguishes incorrect results and clears result styling when practicing again", async () => {
  const user = userEvent.setup()
  vi.mocked(createQuiz).mockResolvedValue(quizWithQuestions(3))
  vi.mocked(gradeQuiz).mockResolvedValue({
    score: 2,
    total: 3,
    feedback: [
      { selected: 0, correct: 1, explanation: "Second is the right answer." },
      { selected: 0, correct: 0, explanation: "First is correct." },
      { selected: 0, correct: 0, explanation: "First is correct." },
    ],
  })
  render(<Quiz explorationId="exp" turnId="turn" token="owner" />)
  await user.click(screen.getByRole("button", { name: "Quiz" }))
  await user.click(screen.getByRole("button", { name: "Start quiz" }))
  const groups = await screen.findAllByRole("group")
  for (const group of groups) await user.click(within(group).getByRole("radio", { name: "First" }))
  await user.click(screen.getByRole("button", { name: "Check answers" }))
  await screen.findByText("Not quite.")
  expect(groups[0]).toHaveAttribute("data-outcome", "incorrect")
  expect(groups[1]).toHaveAttribute("data-outcome", "correct")
  expect(within(groups[0]).getByText(/Correct answer:/)).toHaveTextContent("Second")
  await user.click(screen.getByRole("button", { name: "Practice again" }))
  for (const group of groups) expect(group).not.toHaveAttribute("data-outcome")
})
