import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import { Sidebar } from "../../../../apps/web/src/features/sidebar/Sidebar"
import {
  rememberExploration,
  rememberToken,
  readRecent,
  readWriteToken,
} from "../../../../apps/web/src/shared/lib/storage"
import { jsonResponse } from "../../support/test-utils"

const json = (body: unknown, status = 200) => Promise.resolve(jsonResponse(body, status))

afterEach(() => {
  cleanup()
  localStorage.clear()
  window.history.replaceState(null, "", "/")
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe("saved exploration deletion", () => {
  function saved(id = "saved-1", title = "Saved question") {
    rememberExploration({ explorationId: id, nodeId: "root", title })
    rememberToken(id, `write-${id}`)
  }
  it("confirms permanent deletion, waits for success, and forgets only the selected chat", async () => {
    saved("saved-2", "Another question")
    saved()
    let finish!: (response: Response) => void
    const fetch = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          finish = resolve
        }),
    )
    vi.stubGlobal("fetch", fetch)
    render(
      <Sidebar>
        <main />
      </Sidebar>,
    )
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
    const user = userEvent.setup()
    const button = screen.getByRole("button", {
      name: 'Delete saved exploration: "Saved question"',
    })
    expect(button.querySelector("svg")).toHaveAttribute("aria-hidden", "true")
    expect(button).toHaveAttribute("title", "Delete saved exploration")
    await user.click(button)
    const dialog = screen.getByRole("dialog", { name: "Delete this exploration?" })
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus()
    expect(dialog).toHaveTextContent("All answers, branches and shared links")
    expect(fetch).not.toHaveBeenCalled()
    await user.click(within(dialog).getByRole("button", { name: "Delete exploration" }))
    expect(button).toBeDisabled()
    expect(button).toHaveAttribute("aria-busy", "true")
    expect(within(dialog).getByRole("button", { name: "Deleting…" })).toBeDisabled()
    fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }))
    fireEvent.click(dialog)
    expect(dialog).toBeInTheDocument()
    expect(readRecent()).toHaveLength(2)
    expect(fetch).toHaveBeenCalledWith("/api/explorations/saved-1", {
      method: "DELETE",
      headers: { Authorization: "Bearer write-saved-1" },
    })
    await act(async () => {
      finish(new Response(null, { status: 204 }))
    })
    expect(screen.queryByRole("link", { name: /Saved question/ })).not.toBeInTheDocument()
    expect(readRecent().map((item) => item.explorationId)).toEqual(["saved-2"])
    expect(readWriteToken("saved-1")).toBeNull()
    expect(readWriteToken("saved-2")).toBe("write-saved-2")
    await waitFor(() =>
      expect(
        within(screen.getByRole("navigation", { name: "Saved explorations" })).getByRole("link", {
          name: 'Open "Another question"',
        }),
      ).toHaveFocus(),
    )
    expect(screen.getByText("Exploration deleted.")).toBeVisible()
  })
  it("shows a success toast and dismisses it after four seconds", async () => {
    vi.useFakeTimers()
    try {
      saved()
      vi.stubGlobal(
        "fetch",
        vi.fn(() => Promise.resolve(new Response(null, { status: 204 }))),
      )
      render(
        <Sidebar>
          <main />
        </Sidebar>,
      )
      fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
      fireEvent.click(
        screen.getByRole("button", { name: 'Delete saved exploration: "Saved question"' }),
      )
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Delete exploration" }))
      })
      expect(screen.getByRole("status")).toHaveTextContent("Exploration deleted.")
      expect(screen.getByRole("status")).toBeVisible()
      act(() => {
        vi.advanceTimersByTime(4000)
      })
      expect(screen.queryByText("Exploration deleted.")).not.toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })
  it("does nothing when confirmation is cancelled", async () => {
    saved()
    const fetch = vi.fn()
    vi.stubGlobal("fetch", fetch)
    render(
      <Sidebar>
        <main />
      </Sidebar>,
    )
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
    await userEvent
      .setup()
      .click(screen.getByRole("button", { name: 'Delete saved exploration: "Saved question"' }))
    await userEvent.setup().click(screen.getByRole("button", { name: "Cancel" }))
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: 'Delete saved exploration: "Saved question"' }),
      ).toHaveFocus(),
    )
    expect(fetch).not.toHaveBeenCalled()
    expect(readRecent()).toHaveLength(1)
    expect(readWriteToken("saved-1")).toBe("write-saved-1")
  })
  it("dismisses the modal with Escape without deleting", async () => {
    saved()
    const fetch = vi.fn()
    vi.stubGlobal("fetch", fetch)
    render(
      <Sidebar>
        <main />
      </Sidebar>,
    )
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
    const trigger = screen.getByRole("button", {
      name: 'Delete saved exploration: "Saved question"',
    })
    await userEvent.setup().click(trigger)
    fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }))
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    expect(fetch).not.toHaveBeenCalled()
    await waitFor(() => expect(trigger).toHaveFocus())
  })
  it("keeps the saved entry and token after failure, allowing a retry", async () => {
    saved()
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json({ message: "Service unavailable" }, 503)),
    )
    render(
      <Sidebar>
        <main />
      </Sidebar>,
    )
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
    await userEvent
      .setup()
      .click(screen.getByRole("button", { name: 'Delete saved exploration: "Saved question"' }))
    await userEvent.setup().click(screen.getByRole("button", { name: "Delete exploration" }))
    expect(await screen.findByRole("alert")).toHaveTextContent("Service unavailable")
    expect(readRecent()).toHaveLength(1)
    expect(readWriteToken("saved-1")).toBe("write-saved-1")
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Delete exploration" })).toBeEnabled()
  })
  it("explicitly removes only the local saved link when write access is absent", async () => {
    rememberExploration({ explorationId: "shared", nodeId: "root", title: "Old link" })
    const fetch = vi.fn()
    vi.stubGlobal("fetch", fetch)
    render(
      <Sidebar>
        <main />
      </Sidebar>,
    )
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }))
    await userEvent
      .setup()
      .click(screen.getByRole("button", { name: 'Remove saved link: "Old link"' }))
    const dialog = screen.getByRole("dialog", { name: "Remove saved link?" })
    expect(dialog).toHaveTextContent("exploration itself will not be deleted")
    await userEvent.setup().click(within(dialog).getByRole("button", { name: "Remove link" }))
    expect(fetch).not.toHaveBeenCalled()
    expect(readRecent()).toHaveLength(0)
    expect(screen.queryByRole("link", { name: 'Open "Old link"' })).not.toBeInTheDocument()
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Search explorations" })).toHaveFocus(),
    )
  })
})
