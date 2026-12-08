import type { KnowledgeBaseOption } from "../../../../apps/web/src/shared/lib/api"
const defaultKnowledgeBases: KnowledgeBaseOption[] = [
  {
    id: "hacker_news",
    name: "Hacker News articles",
    description: "Articles shared on Hacker News, with source links.",
    available: true,
  },
]
import { cleanup, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterEach, expect, it, vi } from "vitest"
import type { KnowledgeBase } from "../../../../apps/web/src/shared/lib/api"
import { KnowledgeBaseSelect } from "../../../../apps/web/src/features/knowledge-bases/KnowledgeBaseSelect"

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})
function Example({
  initial = "general",
  options = defaultKnowledgeBases,
}: {
  initial?: KnowledgeBase
  options?: typeof defaultKnowledgeBases
}) {
  const [value, setValue] = useState<KnowledgeBase>(initial)
  return (
    <>
      <label htmlFor="sources">Knowledge bases</label>
      <KnowledgeBaseSelect id="sources" value={value} onChange={setValue} options={options} />
      <output data-testid="policy">{Array.isArray(value) ? JSON.stringify(value) : value}</output>
    </>
  )
}
it("uses an implicit baseline and never offers or selects General knowledge", async () => {
  render(<Example />)
  const user = userEvent.setup()
  const trigger = screen.getByRole("button", { name: "Knowledge bases" })
  expect(trigger).toHaveAccessibleDescription("None selected")
  expect(screen.queryByRole("button", { name: "Remove General knowledge" })).not.toBeInTheDocument()
  await user.click(trigger)
  expect(trigger).toHaveAttribute("aria-expanded", "true")
  await user.click(screen.getByRole("button", { name: /^Hacker News articles/ }))
  expect(screen.getByTestId("policy")).toHaveTextContent(/^hacker_news$/)
  expect(trigger).toHaveAccessibleDescription("Hacker News articles")
  expect(trigger).toHaveAttribute("aria-expanded", "false")
  expect(trigger).toHaveFocus()
  await user.click(screen.getByRole("button", { name: "Remove Hacker News articles" }))
  expect(screen.getByTestId("policy")).toHaveTextContent(/^general$/)
  expect(trigger).toHaveAccessibleDescription("None selected")
})
it("supports keyboard selection, Escape and removal back to a valid empty optional selection", async () => {
  render(<Example />)
  const user = userEvent.setup()
  const trigger = screen.getByRole("button", { name: "Knowledge bases" })
  trigger.focus()
  await user.keyboard("{Enter}")
  await user.tab()
  expect(screen.getByRole("button", { name: /^Hacker News articles/ })).toHaveFocus()
  await user.keyboard(" ")
  expect(screen.getByTestId("policy")).toHaveTextContent(/^hacker_news$/)
  expect(trigger).toHaveFocus()
  expect(trigger).toHaveAttribute("aria-expanded", "false")
  await user.keyboard("{Enter}")
  await user.keyboard("{Escape}")
  expect(trigger).toHaveAttribute("aria-expanded", "false")
  expect(trigger).toHaveFocus()
  await user.click(screen.getByRole("button", { name: "Remove Hacker News articles" }))
  expect(screen.getByTestId("policy")).toHaveTextContent(/^general$/)
})
it("filters baseline entries from old catalogs while preserving unavailable source explanations", async () => {
  render(
    <KnowledgeBaseSelect
      id="sources"
      value="general"
      onChange={() => {}}
      options={[
        {
          id: "general",
          name: "General knowledge",
          description: "Legacy baseline",
          available: true,
        },
        {
          id: "hacker_news",
          name: "Hacker News articles",
          description: "Not configured",
          available: false,
        },
      ]}
    />,
  )
  await userEvent.setup().click(screen.getByRole("button", { name: "None selected" }))
  expect(screen.queryByRole("button", { name: /^General knowledge/ })).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: /^Hacker News articles/ })).toBeDisabled()
})

it("selects Archive articles and HN independently and preserves the other chip when removing one", async () => {
  const options = [
    ...defaultKnowledgeBases,
    { id: "archive", name: "Archive articles", description: "Test-only source.", available: true },
  ]
  render(<Example options={options} />)
  const user = userEvent.setup()
  await user.click(screen.getByRole("button", { name: "Knowledge bases" }))
  await user.click(screen.getByRole("button", { name: /^Archive articles/ }))
  expect(screen.getByRole("group", { name: "Available knowledge bases" })).toBeVisible()
  expect(screen.queryByRole("button", { name: /^Archive articles/ })).not.toBeInTheDocument()
  await user.click(screen.getByRole("button", { name: /^Hacker News articles/ }))
  expect(screen.getByTestId("policy")).toHaveTextContent('["archive","hacker_news"]')
  expect(screen.queryByRole("group", { name: "Available knowledge bases" })).not.toBeInTheDocument()
  expect(screen.getByRole("button", { name: "Remove Archive articles" })).toBeVisible()
  await user.click(screen.getByRole("button", { name: "Remove Hacker News articles" }))
  expect(screen.getByTestId("policy")).toHaveTextContent('["archive"]')
  await user.click(screen.getByRole("button", { name: "Remove Archive articles" }))
  expect(screen.getByTestId("policy")).toHaveTextContent(/^general$/)
})

it("shows the server explanation for an unavailable catalog source", async () => {
  render(
    <Example
      options={[
        ...defaultKnowledgeBases,
        {
          id: "archive",
          name: "Archive articles",
          description: "Test-only source.",
          available: false,
          unavailable_reason: "Archive service is disabled.",
        },
      ]}
    />,
  )
  await userEvent.setup().click(screen.getByRole("button", { name: "Knowledge bases" }))
  expect(screen.getByRole("button", { name: /^Archive articles/ })).toBeDisabled()
  expect(screen.getByText("Archive service is disabled.")).toBeVisible()
})
