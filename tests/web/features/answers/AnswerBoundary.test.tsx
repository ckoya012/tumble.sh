import { act, cleanup, render, screen } from "@testing-library/react"
import { lazy } from "react"
import { afterEach, describe, expect, it } from "vitest"
import { AnswerBoundary } from "../../../../apps/web/src/features/answers/AnswerBoundary"

afterEach(cleanup)

describe("formatted answer loading", () => {
  it("shows a styled placeholder, not raw response text, until the renderer is ready", async () => {
    let ready!: (module: { default: () => React.ReactElement }) => void
    const Renderer = lazy(
      () =>
        new Promise<{ default: () => React.ReactElement }>((resolve) => {
          ready = resolve
        }),
    )
    render(
      <AnswerBoundary>
        <Renderer />
      </AnswerBoundary>,
    )
    expect(screen.getByRole("status", { name: "Loading formatted answer" })).toHaveClass(
      "answer-loading",
    )
    expect(screen.queryByText("**Saved answer**")).not.toBeInTheDocument()
    await act(async () => {
      ready({ default: () => <strong>Saved answer</strong> })
    })
    expect(screen.getByText("Saved answer").tagName).toBe("STRONG")
    expect(screen.queryByRole("status")).not.toBeInTheDocument()
  })
})
