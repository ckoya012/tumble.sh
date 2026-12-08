import { cleanup, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, expect, it } from "vitest"
import { KnowledgeBaseInfo } from "../../../../apps/web/src/features/knowledge-bases/KnowledgeBaseInfo"

afterEach(cleanup)
it("explains sources on focus or click and dismisses with Escape or outside focus", async () => {
  render(
    <>
      <KnowledgeBaseInfo />
      <button>Elsewhere</button>
    </>,
  )
  const user = userEvent.setup()
  const trigger = screen.getByRole("button", { name: "About knowledge bases" })
  expect(trigger.querySelector("svg")).toHaveAttribute("aria-hidden", "true")
  expect(trigger.querySelector("svg")).toHaveAttribute("width", "18")
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  await user.tab()
  expect(trigger).toHaveFocus()
  expect(screen.getByRole("tooltip")).toHaveTextContent(
    "Select knowledge bases to add supporting sources",
  )
  expect(trigger).toHaveAccessibleDescription(/The model always uses its general knowledge/)
  await user.keyboard("{Escape}")
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
  await user.click(trigger)
  expect(screen.getByRole("tooltip")).toHaveTextContent(
    "change knowledge bases later in your exploration",
  )
  await user.click(screen.getByRole("button", { name: "Elsewhere" }))
  expect(screen.queryByRole("tooltip")).not.toBeInTheDocument()
})
