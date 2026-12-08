import { publishKnowledgeCatalog } from "../../../../apps/web/src/shared/lib/knowledge-catalog"
import { jsonResponse as json } from "../../support/test-utils"
import { act, cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { KnowledgeBasePicker } from "../../../../apps/web/src/features/knowledge-bases/KnowledgeBasePicker"

beforeEach(() => publishKnowledgeCatalog([]))

const catalog = [
  {
    id: "general",
    name: "General knowledge",
    description: "General model knowledge.",
    available: true,
  },
  {
    id: "hacker_news",
    name: "Hacker News articles",
    description: "Supplement answers with articles.",
    available: true,
  },
]
const settings = {
  exploration_id: "e",
  knowledge_base: "general",
  nodes: [{ id: "n", knowledge_base: "hacker_news" }],
}
const props = {
  explorationId: "e",
  nodeId: "n",
  nodeTitle: "Neural networks",
  current: "general" as const,
  token: "owner",
  onApplied: vi.fn(),
  onBusyChange: vi.fn(),
}

function mock() {
  const fetch = vi.fn((_url: RequestInfo | URL, init?: RequestInit) =>
    Promise.resolve(json(init?.method === "PATCH" ? settings : catalog)),
  )
  vi.stubGlobal("fetch", fetch)
  return fetch
}
async function confirmSources({ selectHn = true } = {}) {
  const user = userEvent.setup()
  await user.click(screen.getByLabelText("Change knowledge base"))
  const input = await screen.findByRole("button", { name: "Knowledge base" })
  // One label (the title) and no separate scope line; the scope is chosen by the buttons.
  expect(screen.queryByText("Knowledge bases")).not.toBeInTheDocument()
  expect(screen.queryByText(/Applies to this panel/)).not.toBeInTheDocument()
  await user.click(input)
  expect(screen.queryByRole("button", { name: "Remove General knowledge" })).not.toBeInTheDocument()
  if (selectHn) await user.click(screen.getByRole("button", { name: /^Hacker News articles/ }))
  return user
}
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.clearAllMocks()
  window.localStorage.clear()
})

it("loads lazily and asks for scope before making a branch-only authenticated mutation", async () => {
  const fetch = mock()
  render(<KnowledgeBasePicker {...props} />)
  expect(fetch).not.toHaveBeenCalled()
  const trigger = screen.getByLabelText("Change knowledge base")
  expect(trigger.querySelector("svg")).toHaveAttribute("aria-hidden", "true")
  expect(trigger).not.toHaveTextContent("KB")
  expect(trigger).toHaveAttribute("title", "Knowledge base: No additional sources")
  const user = await confirmSources()
  expect(fetch).toHaveBeenCalledTimes(1)
  expect(fetch.mock.calls.some(([, init]) => init?.method === "PATCH")).toBe(false)
  const branch = screen.getByRole("button", { name: /^Apply to this branch/ })
  expect(branch).toHaveTextContent('Only "Neural networks". Other panels keep their settings.')
  expect(screen.getByText(/Saved answers and citations stay unchanged/)).toBeVisible()
  await user.click(branch)
  await waitFor(() =>
    expect(props.onApplied).toHaveBeenCalledWith(
      settings,
      'Hacker News articles will be used for future answers in "Neural networks".',
    ),
  )
  expect(JSON.parse(String(fetch.mock.calls[1][1]?.body))).toEqual({
    scope: "branch",
    node_id: "n",
    knowledge_base: "hacker_news",
  })
  expect(fetch.mock.calls[1][1]?.headers).toMatchObject({ Authorization: "Bearer owner" })
  expect(screen.getByLabelText("Change knowledge base")).toHaveFocus()
})

it("can apply the already-current KB to the entire conversation to clear other overrides", async () => {
  const fetch = mock()
  render(<KnowledgeBasePicker {...props} current="hacker_news" />)
  expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: hacker_news",
  )
  const user = await confirmSources({ selectHn: false })
  expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: Hacker News articles",
  )
  await user.click(screen.getByRole("button", { name: /^Apply to entire conversation/ }))
  await waitFor(() => expect(props.onApplied).toHaveBeenCalled())
  expect(JSON.parse(String(fetch.mock.calls[1][1]?.body))).toEqual({
    scope: "conversation",
    knowledge_base: "hacker_news",
  })
})

it("does not save on Cancel, Escape, outside dismissal or panel navigation", async () => {
  const fetch = mock()
  const { rerender } = render(<KnowledgeBasePicker {...props} />)
  const user = await confirmSources()
  await user.click(screen.getByRole("button", { name: "Cancel" }))
  await user.click(screen.getByLabelText("Change knowledge base"))
  await user.keyboard("{Escape}")
  expect(screen.getByLabelText("Change knowledge base").closest("details")).not.toHaveAttribute(
    "open",
  )
  await user.click(screen.getByLabelText("Change knowledge base"))
  await user.click(document.body)
  expect(screen.getByLabelText("Change knowledge base").closest("details")).not.toHaveAttribute(
    "open",
  )
  await user.click(screen.getByLabelText("Change knowledge base"))
  await screen.findByRole("button", { name: /^Apply to this branch/ })
  rerender(<KnowledgeBasePicker {...props} nodeId="other" nodeTitle="Other topic" />)
  expect(screen.getByLabelText("Change knowledge base").closest("details")).not.toHaveAttribute(
    "open",
  )
  expect(fetch.mock.calls.every(([, init]) => init?.method !== "PATCH")).toBe(true)
})

it("retains the choice and retries after a save failure without changing displayed settings", async () => {
  const fetch = mock()
  fetch
    .mockImplementationOnce(() => Promise.resolve(json(catalog)))
    .mockImplementationOnce(() => Promise.resolve(json({ error: "Could not save settings" }, 503)))
  render(<KnowledgeBasePicker {...props} />)
  const user = await confirmSources()
  await user.click(screen.getByRole("button", { name: /^Apply to this branch/ }))
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not save settings")
  expect(props.onApplied).not.toHaveBeenCalled()
  expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: No additional sources",
  )
  await user.click(screen.getByRole("button", { name: /^Apply to this branch/ }))
  await waitFor(() => expect(props.onApplied).toHaveBeenCalledTimes(1))
})

it("lists unavailable sources disabled and supports catalog loading retries", async () => {
  const fetch = mock()
  fetch
    .mockImplementationOnce(() => Promise.reject(new Error("Offline")))
    .mockImplementationOnce(() =>
      Promise.resolve(json([catalog[0], { ...catalog[1], available: false }])),
    )
  render(<KnowledgeBasePicker {...props} />)
  const user = userEvent.setup()
  await user.click(screen.getByLabelText("Change knowledge base"))
  expect(await screen.findByRole("alert")).toHaveTextContent("Offline")
  await user.click(screen.getByRole("button", { name: "Retry loading knowledge bases" }))
  await user.click(await screen.findByRole("button", { name: "Knowledge base" }))
  expect(screen.getByRole("button", { name: /^Hacker News articles/ })).toBeDisabled()
  expect(screen.queryByRole("button", { name: "Remove General knowledge" })).not.toBeInTheDocument()
})

it("bounds concurrent saves and keeps the current request scoped to the panel where it started", async () => {
  let resolve!: (value: Response) => void
  const fetch = mock()
  fetch
    .mockImplementationOnce(() => Promise.resolve(json(catalog)))
    .mockImplementationOnce(
      () =>
        new Promise<Response>((finish) => {
          resolve = finish
        }),
    )
  const { rerender } = render(<KnowledgeBasePicker {...props} />)
  const user = await confirmSources()
  const button = screen.getByRole("button", { name: /^Apply to this branch/ })
  await user.dblClick(button)
  expect(fetch.mock.calls.filter(([, init]) => init?.method === "PATCH")).toHaveLength(1)
  expect(screen.getByRole("button", { name: /^Apply to entire conversation/ })).toBeDisabled()
  rerender(<KnowledgeBasePicker {...props} nodeId="other" nodeTitle="Other topic" />)
  await act(async () => resolve(json(settings)))
  expect(props.onApplied).toHaveBeenCalledWith(
    settings,
    'Hacker News articles will be used for future answers in "Neural networks".',
  )
  expect(JSON.parse(String(fetch.mock.calls[1][1]?.body)).node_id).toBe("n")
  expect(props.onBusyChange).toHaveBeenLastCalledWith(false)
})

it("allows clearing optional sources and explicitly saves the baseline after choosing a scope", async () => {
  const fetch = mock()
  render(<KnowledgeBasePicker {...props} current="hacker_news" />)
  const user = userEvent.setup()
  await user.click(screen.getByLabelText("Change knowledge base"))
  await screen.findByRole("button", { name: "Knowledge base" })
  await user.click(screen.getByRole("button", { name: "Remove Hacker News articles" }))
  expect(fetch.mock.calls.some(([, init]) => init?.method === "PATCH")).toBe(false)
  await user.click(screen.getByRole("button", { name: /^Apply to entire conversation/ }))
  await waitFor(() => expect(props.onApplied).toHaveBeenCalled())
  expect(JSON.parse(String(fetch.mock.calls[1][1]?.body))).toEqual({
    scope: "conversation",
    knowledge_base: "general",
  })
})

it("keeps catalog failures retryable when a pending load outlives its original panel", async () => {
  let reject!: (cause: Error) => void
  const fetch = mock()
  fetch.mockImplementationOnce(
    () =>
      new Promise<Response>((_resolve, fail) => {
        reject = fail
      }),
  )
  const { rerender } = render(<KnowledgeBasePicker {...props} />)
  const user = userEvent.setup()
  await user.click(screen.getByLabelText("Change knowledge base"))
  await screen.findByText("Loading knowledge bases…")
  rerender(<KnowledgeBasePicker {...props} nodeId="other" nodeTitle="Other topic" />)
  await user.click(screen.getByLabelText("Change knowledge base"))
  await act(async () => reject(new Error("Offline")))
  expect(await screen.findByRole("alert")).toHaveTextContent("Offline")
  await user.click(screen.getByRole("button", { name: "Retry loading knowledge bases" }))
  expect(await screen.findByRole("button", { name: "Knowledge base" })).toBeInTheDocument()
  expect(fetch).toHaveBeenCalledTimes(2)
})
