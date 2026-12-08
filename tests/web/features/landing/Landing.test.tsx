import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it, vi } from "vitest"
import { Landing } from "../../../../apps/web/src/features/landing/Landing"

// Discovery has its own network/state tests in WhatsNew.test.tsx.
vi.mock("../../../../apps/web/src/features/landing/WhatsNew", () => ({ WhatsNew: () => null }))

afterEach(() => {
  cleanup()
  localStorage.clear()
  window.history.replaceState(null, "", "/")
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it("enables explicit submission when the labeled question field is filled", async () => {
  render(<Landing />)
  const user = userEvent.setup()
  const submit = screen.getByRole("button", { name: /start learning/i })
  expect(submit).toBeDisabled()
  await user.type(
    screen.getByLabelText("What do you want to understand?"),
    "Why does cooperation evolve in living organisms?",
  )
  expect(screen.getByLabelText("What do you want to understand?")).toHaveValue(
    "Why does cooperation evolve in living organisms?",
  )
  expect(submit).toBeEnabled()
  expect(screen.getByText("48 / 500")).toBeInTheDocument()
})

it("places the full-width KB first with the submit action inside the homepage composer", () => {
  render(<Landing />)
  expect(screen.getByRole("button", { name: "Start learning" }).querySelector("svg")).toBeNull()
  const topic = screen.getByLabelText("What do you want to understand?")
  const textbox = topic.closest(".prompt-card")!
  expect(textbox.querySelectorAll("textarea")).toHaveLength(1)
  expect(textbox.querySelectorAll("select")).toHaveLength(0)
  expect(screen.getByRole("button", { name: "Start learning" }).closest(".prompt-card")).toBe(
    textbox,
  )
  expect(screen.queryByText("Private by default")).not.toBeInTheDocument()
  expect(screen.queryByText("Explore any idea in an answer.")).not.toBeInTheDocument()
  expect(screen.getByLabelText("Knowledge base").closest(".prompt-card")).toBeNull()
})

it("submits the homepage chat with Enter but preserves Shift+Enter and composition", async () => {
  const fetch = vi.fn(() => new Promise<Response>(() => {}))
  vi.stubGlobal("fetch", fetch)
  render(<Landing />)
  const topic = screen.getByLabelText("What do you want to understand?")
  fireEvent.input(topic, { target: { value: "Explain packet routing" } })
  fireEvent.keyDown(topic, { key: "Enter", shiftKey: true })
  fireEvent.keyDown(topic, { key: "Enter", isComposing: true })
  expect(fetch).not.toHaveBeenCalled()
  fireEvent.keyDown(topic, { key: "Enter" })
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1))
  expect(topic).toBeDisabled()
})

it("shows a persistent visible Knowledge base label instead of the generic explanatory sentence", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(
          JSON.stringify([
            {
              id: "hacker_news",
              name: "Hacker News articles",
              description: "Articles shared on Hacker News.",
              available: true,
            },
          ]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
    ),
  )
  render(<Landing />)
  const label = screen.getByText("Knowledge base", { selector: "label" })
  const select = screen.getByRole("button", { name: "Knowledge base" })
  expect(label).toBeVisible()
  expect(label).not.toHaveClass("sr-only")
  expect(label).toHaveAttribute("for", select.id)
  expect(select).toHaveAccessibleDescription("None selected")
  expect(
    screen.queryByText("Explore using the model’s general knowledge and any attached reference."),
  ).not.toBeInTheDocument()
  const user = userEvent.setup()
  await user.click(label)
  expect(select).toHaveFocus()
  await user.click(await screen.findByRole("button", { name: /^Hacker News articles/ }))
  await user.click(screen.getByRole("button", { name: "About knowledge bases" }))
  expect(screen.getByRole("button", { name: "About knowledge bases" })).toHaveAccessibleDescription(
    /The model always uses its general knowledge/,
  )
  expect(label).toBeVisible()
})
