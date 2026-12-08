import { deferred, jsonResponse } from "../support/test-utils"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import App from "../../../apps/web/src/app/App"
import { rememberToken } from "../../../apps/web/src/shared/lib/storage"
import type { ConversationNode, ExplorationData } from "../../../apps/web/src/shared/lib/api"

vi.mock("../../../apps/web/src/shared/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../apps/web/src/shared/lib/api")>()),
  fetchArticleSuggestions: vi.fn(async () => ({ status: "disabled", items: [] })),
}))

const root: ConversationNode = {
  id: "root-node",
  exploration_id: "exp-1",
  parent_id: null,
  title: "How do transformers learn?",
  depth: 0,
  created_at: "2026-09-09T00:00:00Z",
  turns: [],
}

function json(data: unknown, status = 200) {
  return Promise.resolve(jsonResponse(data, status))
}

function sse(events: string) {
  return Promise.resolve(new Response(events, { headers: { "Content-Type": "text/event-stream" } }))
}

function exploration(nodes: ConversationNode[] = [root], canWrite = true): ExplorationData {
  return {
    exploration: {
      id: "exp-1",
      title: "How do transformers learn?",
      root_node_id: "root-node",
      created_at: "2026-09-09T00:00:00Z",
    },
    nodes,
    can_write: canWrite,
  }
}

const rootStream = [
  'event: start\ndata: {"turn_id":"turn-1"}\n\n',
  'event: text\ndata: {"text":"They compare tokens using "}\n\n',
  'event: concept\ndata: {"text":"self-attention"}\n\n',
  'event: text\ndata: {"text":"."}\n\n',
  'event: done\ndata: {"turn_id":"turn-1"}\n\n',
].join("")

function startAt(path = "/") {
  window.history.replaceState(null, "", path)
}

afterEach(() => {
  cleanup()
  window.localStorage.clear()
  startAt()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe("the tumble workspace", () => {
  it("creates a Korean concept branch between separate inline code spans", async () => {
    const response =
      "예를 들어 `DEFLATE`는 [[LZ77]] 계열의 백레퍼런스와 [[허프만 부호화]]를 결합한다. `ZIP`과 gzip은 흔히 DEFLATE를 사용한다."
    const node = {
      ...root,
      turns: [
        {
          id: "korean-turn",
          node_id: root.id,
          prompt: "Explain DEFLATE",
          response,
          status: "completed" as const,
          error: null,
          created_at: root.created_at,
          completed_at: root.created_at,
        },
      ],
    }
    const child = {
      ...root,
      id: "korean-child",
      parent_id: root.id,
      title: "허프만 부호화",
      depth: 1,
      origin_turn_id: "korean-turn",
    }
    const requests: unknown[] = []
    const branch = deferred<Response>()
    vi.stubGlobal(
      "fetch",
      vi.fn((input: string | URL | Request, init?: RequestInit) => {
        if (String(input).endsWith("/nodes")) {
          requests.push(JSON.parse(String(init?.body)))
          return branch.promise
        }
        if (String(input).endsWith("/turns"))
          return sse(
            'event: start\ndata: {"turn_id":"korean-answer"}\n\nevent: text\ndata: {"text":"빈도가 높은 기호에 짧은 코드를 할당합니다."}\n\nevent: done\ndata: {"turn_id":"korean-answer"}\n\n',
          )
        return json(exploration([node]))
      }),
    )
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    startAt("/e/exp-1/root-node")
    render(<App />)
    expect(await screen.findByRole("button", { name: "LZ77" })).toBeEnabled()
    await userEvent.setup().click(screen.getByRole("button", { name: "허프만 부호화" }))
    expect(screen.getByText("Opening branch…")).toHaveAttribute("role", "status")
    expect(screen.getByRole("button", { name: "허프만 부호화" })).toBeDisabled()
    await act(async () => branch.resolve(jsonResponse({ ...child, created: true })))
    await screen.findByRole("heading", { name: "허프만 부호화" })
    expect(requests).toEqual([
      { parent_id: root.id, concept: "허프만 부호화", origin_turn_id: "korean-turn" },
    ])
    expect(window.location.pathname).toBe("/e/exp-1/korean-child")
  })

  it("quotes embedded topics in branch controls and follow-up labels without changing topic text", async () => {
    const title = "R&D <Attention> — 日本語"
    const parent = { ...root, title }
    const child = {
      ...root,
      id: "quoted-child",
      parent_id: root.id,
      title: 'A "quoted" topic',
      depth: 1,
    }
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(exploration([parent, child], true))),
    )
    startAt("/e/exp-1/quoted-child")
    render(<App />)
    const followup = await screen.findByLabelText(`Ask a follow-up about "${child.title}"`)
    expect(followup).toBeInTheDocument()
    expect(screen.getByRole("button", { name: `Root: "${title}"` })).toBeInTheDocument()
    await userEvent.setup().click(screen.getByRole("button", { name: "Open conversation map" }))
    expect(
      screen.getByRole("button", { name: `Collapse branches from "${title}"` }),
    ).toBeInTheDocument()
    expect(
      screen.getByRole("link", { name: `Open "${child.title}", current topic` }),
    ).toBeInTheDocument()
    expect(screen.getByRole("heading", { name: title })).toBeInTheDocument()
    expect(screen.getByRole("heading", { name: child.title })).toBeInTheDocument()
  })

  it("shows concise breadcrumbs and navigates saved alternatives through the map", async () => {
    const attention = { ...root, id: "attention", parent_id: root.id, title: "Attention", depth: 1 }
    const positions = {
      ...root,
      id: "positions",
      parent_id: root.id,
      title: "Positional encoding",
      depth: 1,
    }
    const fetchMock = vi.fn(() => json(exploration([root, attention, positions], false)))
    vi.stubGlobal("fetch", fetchMock)
    startAt("/e/exp-1/attention#share=example")
    render(<App />)
    await screen.findByRole("heading", { name: "Attention" })
    const nav = screen.getByRole("navigation", { name: "Current conversation path" })
    expect(within(nav).getByRole("button", { name: `Root: "${root.title}"` })).toHaveTextContent(
      "Root",
    )
    expect(
      within(nav).getByRole("button", { name: 'Open "Attention", current topic' }),
    ).toHaveAttribute("aria-current", "page")
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: "Open conversation map" }))
    await user.click(screen.getByRole("link", { name: 'Open "Positional encoding"' }))
    await screen.findByRole("heading", { name: "Positional encoding" })
    expect(window.location.pathname).toBe("/e/exp-1/positions")
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it("shows one full panel initially and only the last two panels deeper in a path", async () => {
    const second = { ...root, id: "second", parent_id: root.id, title: "Second", depth: 1 }
    const third = { ...root, id: "third", parent_id: second.id, title: "Third", depth: 2 }
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(exploration([root, second, third], false))),
    )
    startAt("/e/exp-1/root-node#share=example")
    const { container } = render(<App />)
    await screen.findByRole("heading", { name: root.title })
    expect(container.querySelector(".panel-track")).toHaveAttribute("data-panel-count", "1")
    window.history.pushState(null, "", "/e/exp-1/third#share=example")
    window.dispatchEvent(new PopStateEvent("popstate"))
    await screen.findByRole("heading", { name: "Third" })
    expect(container.querySelector(".panel-track")).toHaveAttribute("data-panel-count", "2")
    expect(screen.getAllByRole("article")).toHaveLength(2)
    expect(screen.queryByRole("article", { name: root.title })).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: `Root: "${root.title}"` })).toBeInTheDocument()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: "Previous panel" }))
    await screen.findByRole("heading", { name: "Second" })
    expect(screen.getByRole("button", { name: "Next panel" })).toBeEnabled()
    await user.click(screen.getByRole("button", { name: "Next panel" }))
    await screen.findByRole("heading", { name: "Third" })
  })
  it("creates an exploration, streams a marked concept, and opens its child panel", async () => {
    const child: ConversationNode = {
      ...root,
      id: "child-node",
      parent_id: "root-node",
      title: "self-attention",
      depth: 1,
      turns: [],
    }
    let childCreates = 0
    let childTurns = 0
    const fetchMock = vi.fn((input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost").pathname
      if (url.endsWith("/api/explorations") && init?.method === "POST") {
        return json({
          exploration_id: "exp-1",
          root_node_id: "root-node",
          write_token: "write-secret",
        })
      }
      if (url.endsWith("/api/explorations/exp-1") && !init?.method) return json(exploration())
      if (url.endsWith("/api/explorations/exp-1/nodes") && init?.method === "POST") {
        childCreates += 1
        return json({ ...child, created: childCreates === 1 })
      }
      if (url.endsWith("/root-node/turns")) return sse(rootStream)
      if (url.endsWith("/child-node/turns")) {
        childTurns += 1
        return sse(
          'event: start\ndata: {"turn_id":"turn-2"}\n\nevent: text\ndata: {"text":"Each token weighs the others."}\n\nevent: done\ndata: {"turn_id":"turn-2"}\n\n',
        )
      }
      return json({ message: "Missing" }, 404)
    })
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)

    await user.type(
      screen.getByLabelText("What do you want to understand?"),
      "How do transformers learn?",
    )
    await user.click(screen.getByRole("button", { name: /Start learning/i }))

    const concept = await screen.findByRole("button", { name: "self-attention" })
    expect(window.localStorage.getItem("tumble:write:exp-1")).toBe("write-secret")
    expect(fetchMock).toHaveBeenCalledWith(
      expect.stringContaining("/root-node/turns"),
      expect.objectContaining({
        headers: expect.objectContaining({ Authorization: "Bearer write-secret" }),
      }),
    )

    await user.click(concept)
    expect(fetchMock).toHaveBeenCalledWith(
      expect.stringContaining("/api/explorations/exp-1/nodes"),
      expect.objectContaining({
        body: JSON.stringify({
          parent_id: root.id,
          concept: "self-attention",
          origin_turn_id: "turn-1",
        }),
      }),
    )
    const childHeading = await screen.findByRole("heading", { name: "self-attention" })
    const childPanel = childHeading.closest("article")!
    expect(childPanel.querySelector(".user-prompt")).toHaveTextContent(/^self-attention$/)
    expect(within(childPanel).getByText("Each token weighs the others.")).toBeInTheDocument()
    expect(screen.getAllByRole("article")).toHaveLength(2)
    expect(window.location.pathname).toBe("/e/exp-1/child-node")

    await user.click(concept)
    expect(childCreates).toBe(1)
    expect(childTurns).toBe(1)
    expect(within(childPanel).getByText("Each token weighs the others.")).toBeInTheDocument()
  })

  it("opens a concept branch while its parent response is still streaming", async () => {
    const child: ConversationNode = {
      ...root,
      id: "live-child",
      parent_id: root.id,
      title: "neural networks",
      depth: 1,
      turns: [],
    }
    const encoder = new TextEncoder()
    let finishRoot: (() => void) | undefined
    const fetchMock = vi.fn((input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost").pathname
      if (url.endsWith("/api/explorations") && init?.method === "POST") {
        return json({ exploration_id: "exp-1", root_node_id: root.id, write_token: "write-secret" })
      }
      if (url.endsWith("/api/explorations/exp-1") && !init?.method) return json(exploration())
      if (url.endsWith("/api/explorations/exp-1/nodes") && init?.method === "POST") {
        return json({ ...child, created: true })
      }
      if (url.endsWith("/root-node/turns")) {
        return Promise.resolve(
          new Response(
            new ReadableStream<Uint8Array>({
              start(controller) {
                controller.enqueue(
                  encoder.encode(
                    [
                      'event: start\ndata: {"turn_id":"live-root"}\n\n',
                      'event: text\ndata: {"text":"Start with "}\n\n',
                      'event: concept\ndata: {"text":"neural networks"}\n\n',
                      'event: text\ndata: {"text":" while this answer continues"}\n\n',
                    ].join(""),
                  ),
                )
                finishRoot = () => {
                  controller.enqueue(
                    encoder.encode('event: done\ndata: {"turn_id":"live-root"}\n\n'),
                  )
                  controller.close()
                }
              },
            }),
          ),
        )
      }
      if (url.endsWith("/live-child/turns")) {
        return sse(
          'event: start\ndata: {"turn_id":"live-child-turn"}\n\nevent: text\ndata: {"text":"Branched immediately."}\n\nevent: done\ndata: {"turn_id":"live-child-turn"}\n\n',
        )
      }
      return json({ message: "Missing" }, 404)
    })
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)

    await user.type(screen.getByLabelText("What do you want to understand?"), root.title)
    await user.click(screen.getByRole("button", { name: /Start learning/i }))
    const concept = await screen.findByRole("button", { name: "neural networks" })
    expect(screen.getByRole("button", { name: /Stop/i })).toBeInTheDocument()

    await user.click(concept)
    expect(await screen.findByText("Branched immediately.")).toBeInTheDocument()
    expect(screen.getByRole("button", { name: /Stop/i })).toBeInTheDocument()
    expect(window.location.pathname).toBe("/e/exp-1/live-child")

    finishRoot?.()
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: /Stop/i })).not.toBeInTheDocument(),
    )
  })

  it("hydrates persisted markers as safe buttons and keeps a shared exploration read-only", async () => {
    const child: ConversationNode = {
      ...root,
      id: "child-node",
      parent_id: "root-node",
      title: "self-attention",
      depth: 1,
      turns: [
        {
          id: "turn-2",
          node_id: "child-node",
          prompt: "self-attention",
          response: "It builds a weighted map.",
          status: "completed",
          error: null,
          created_at: "2026-09-09T00:01:00Z",
          completed_at: "2026-09-09T00:01:01Z",
        },
      ],
    }
    const persistedRoot = {
      ...root,
      turns: [
        {
          id: "turn-1",
          node_id: "root-node",
          prompt: "How do transformers learn?",
          response:
            "They use [[self-attention]] rather than <script>alert(1)</script>.\n\n```mermaid\ngraph TD\n  Tokens --> Attention\n```",
          status: "completed" as const,
          error: null,
          created_at: "2026-09-09T00:00:00Z",
          completed_at: "2026-09-09T00:00:01Z",
        },
      ],
    }
    startAt("/e/exp-1/root-node#share=read-secret")
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(exploration([persistedRoot, child], false))),
    )
    const user = userEvent.setup()
    const { container } = render(<App />)

    const concept = await screen.findByTitle('Open "self-attention"')
    expect(container.querySelector("script")).toBeNull()
    await waitFor(() =>
      expect(container.querySelector('[data-markdown="mermaid"] svg')).toBeInTheDocument(),
    )
    expect(screen.queryByLabelText(/Ask a follow-up/)).not.toBeInTheDocument()
    expect(screen.getByText("READ-ONLY CONVERSATION")).toBeInTheDocument()

    await user.click(concept)
    expect(await screen.findByRole("heading", { name: "self-attention" })).toBeInTheDocument()
    expect(window.location.hash).toBe("#share=read-secret")
    expect(screen.getAllByRole("article")).toHaveLength(2)
  })

  it("reuses saved branches and switches through the map without requests", async () => {
    const turn = (id: string, nodeId: string, prompt: string, response: string) => ({
      id,
      node_id: nodeId,
      prompt,
      response,
      status: "completed" as const,
      error: null,
      created_at: "2026-09-09T00:00:00Z",
      completed_at: "2026-09-09T00:00:01Z",
    })
    const persistedRoot = {
      ...root,
      turns: [
        turn(
          "turn-root",
          root.id,
          root.title,
          "Compare [[NEURAL NETWORKS]], [[RLHF]], and [[failure modes]].",
        ),
      ],
    }
    const neural = {
      ...root,
      id: "neural-node",
      parent_id: root.id,
      title: "Neural Networks",
      depth: 1,
      turns: [turn("turn-neural", "neural-node", "Neural Networks", "Saved neural response.")],
    }
    const rlhf = {
      ...root,
      id: "rlhf-node",
      parent_id: root.id,
      title: "RLHF",
      depth: 1,
      turns: [turn("turn-rlhf", "rlhf-node", "RLHF", "Saved RLHF response.")],
    }
    const failure = { ...neural, id: "failure-1", title: "Failure Modes", turns: [] }
    const duplicateFailure = { ...neural, id: "failure-2", title: " failure modes ", turns: [] }
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    const fetchMock = vi.fn(() =>
      json(exploration([persistedRoot, neural, rlhf, failure, duplicateFailure])),
    )
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)

    await user.click(await screen.findByRole("button", { name: "NEURAL NETWORKS" }))
    expect(await screen.findByText("Saved neural response.")).toBeInTheDocument()
    expect(window.location.pathname).toBe("/e/exp-1/neural-node")

    await user.click(screen.getByRole("button", { name: "Open conversation map" }))
    expect(screen.getByRole("link", { name: 'Open "Failure Modes"' })).toBeInTheDocument()
    expect(screen.getByRole("link", { name: 'Open " failure modes "' })).toBeInTheDocument()
    await user.click(screen.getByRole("link", { name: 'Open "RLHF"' }))
    expect(await screen.findByText("Saved RLHF response.")).toBeInTheDocument()
    expect(screen.queryByText("Saved neural response.")).not.toBeInTheDocument()
    expect(window.location.pathname).toBe("/e/exp-1/rlhf-node")
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it("recovers an empty root on reload and replaces the visible turn with a new answer version", async () => {
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    const fetchMock = vi.fn((input: string | URL | Request) => {
      const url = new URL(String(input), "http://localhost").pathname
      if (url.endsWith("/api/explorations/exp-1")) return json(exploration())
      if (url.endsWith("/root-node/turns")) return sse(rootStream)
      if (url.endsWith("/turns/turn-1/revise")) {
        return sse(
          'event: start\ndata: {"turn_id":"turn-1"}\n\nevent: text\ndata: {"text":"Revised."}\n\nevent: done\ndata: {"turn_id":"turn-1"}\n\n',
        )
      }
      return json({ message: "Missing" }, 404)
    })
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)
    expect(await screen.findByRole("button", { name: "self-attention" })).toBeInTheDocument()
    expect(fetchMock).toHaveBeenCalledWith(
      expect.stringContaining("/root-node/turns"),
      expect.objectContaining({
        body: JSON.stringify({ prompt: root.title }),
      }),
    )
    await user.click(screen.getByRole("button", { name: /Edit prompt/ }))
    const editor = screen.getByRole("textbox", { name: "Edit user prompt" })
    await user.clear(editor)
    await user.type(editor, "Revised question")
    await user.click(screen.getByRole("button", { name: "Send edited prompt" }))
    expect(await screen.findByText("Revised.")).toBeInTheDocument()
    expect(screen.getAllByText("Revised question")).toHaveLength(1)
    expect(screen.getAllByText("YOU / 01")).toHaveLength(1)
    expect(fetchMock).toHaveBeenCalledWith(
      expect.stringContaining("/turns/turn-1/revise"),
      expect.objectContaining({
        body: JSON.stringify({ prompt: "Revised question" }),
      }),
    )
  })

  it.each(["Current path", "All paths"])(
    "copies %s sharing links without displaying their URL",
    async (scopeLabel) => {
      startAt("/e/exp-1/root-node")
      window.localStorage.setItem("tumble:write:exp-1", "write-secret")
      const requests: unknown[] = []
      vi.stubGlobal(
        "fetch",
        vi.fn((input: string | URL | Request, init?: RequestInit) => {
          if (String(input).endsWith("/share")) {
            requests.push(JSON.parse(String(init?.body)))
            return json({ share_token: "new-share" })
          }
          if (String(input).endsWith("/shares")) return json([])
          return json(
            exploration([
              {
                ...root,
                turns: [
                  {
                    id: "t1",
                    node_id: root.id,
                    prompt: "Question",
                    response: "Answer",
                    status: "completed",
                    error: null,
                    created_at: root.created_at,
                    completed_at: root.created_at,
                  },
                ],
              },
            ]),
          )
        }),
      )
      const user = userEvent.setup()
      const write = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined)
      render(<App />)
      await screen.findByRole("heading", { name: root.title })
      await user.click(screen.getByLabelText("Share read-only"))
      await user.click(screen.getByRole("button", { name: scopeLabel }))
      expect(await screen.findByText("Read-only link copied to clipboard.")).toHaveAttribute(
        "role",
        "status",
      )
      expect(write).toHaveBeenCalledWith(
        expect.stringContaining("/e/exp-1/root-node#share=new-share"),
      )
      expect(screen.queryByLabelText("Read-only share URL")).not.toBeInTheDocument()
      expect(document.body).not.toHaveTextContent("new-share")
      expect(requests).toEqual([
        scopeLabel === "Current path" ? { scope: "path", node_id: root.id } : { scope: "all" },
      ])
    },
  )

  it("retries failed clipboard writes without creating another share grant", async () => {
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    let creates = 0
    vi.stubGlobal(
      "fetch",
      vi.fn((input: string | URL | Request) => {
        if (String(input).endsWith("/share")) {
          creates++
          return json({ share_token: "retained-share" })
        }
        if (String(input).endsWith("/shares")) return json([])
        return json(
          exploration([
            {
              ...root,
              turns: [
                {
                  id: "t1",
                  node_id: root.id,
                  prompt: "Question",
                  response: "Answer",
                  status: "completed",
                  error: null,
                  created_at: root.created_at,
                  completed_at: root.created_at,
                },
              ],
            },
          ]),
        )
      }),
    )
    const user = userEvent.setup()
    const write = vi
      .spyOn(navigator.clipboard, "writeText")
      .mockRejectedValueOnce(new Error("Permission denied"))
      .mockResolvedValue(undefined)
    render(<App />)
    await screen.findByRole("heading", { name: root.title })
    await user.click(screen.getByLabelText("Share read-only"))
    await user.click(screen.getByRole("button", { name: "Current path" }))
    await screen.findByRole("alert")
    await user.click(screen.getByRole("button", { name: "Retry" }))
    await screen.findByText("Read-only link copied to clipboard.")
    expect(creates).toBe(1)
    expect(write).toHaveBeenCalledTimes(2)
    expect(write.mock.calls[0][0]).toBe(write.mock.calls[1][0])
    expect(screen.queryByRole("alert")).not.toBeInTheDocument()
  })

  it("opens a saved sharing path without generating or creating another link", async () => {
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    const child = { ...root, id: "saved-child", parent_id: root.id, title: "Saved topic", depth: 1 }
    const fetchMock = vi.fn((input: string | URL | Request, _init?: RequestInit) => {
      if (String(input).endsWith("/shares"))
        return json([
          { id: "saved-grant", node_id: child.id, title: child.title, created_at: root.created_at },
          { id: "all-grant", node_id: null, title: null, created_at: root.created_at },
        ])
      return json(
        exploration([
          {
            ...root,
            turns: [
              {
                id: "saved-turn",
                node_id: root.id,
                prompt: "Original",
                response: "Saved answer",
                status: "completed",
                error: null,
                created_at: root.created_at,
                completed_at: root.created_at,
              },
            ],
          },
          child,
        ]),
      )
    })
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)
    await screen.findByRole("heading", { name: root.title })
    await user.click(screen.getByLabelText("Share read-only"))
    const link = await screen.findByRole("link", { name: 'Path: "Saved topic"' })
    expect(link).toHaveAttribute("href", "/e/exp-1/saved-child")
    expect(screen.getByRole("link", { name: "All paths" })).toHaveAttribute(
      "href",
      "/e/exp-1/root-node",
    )
    await user.click(link)
    expect(window.location.pathname).toBe("/e/exp-1/saved-child")
    expect(screen.getByLabelText("Share read-only").closest("details")).not.toHaveAttribute("open")
    await screen.findByRole("heading", { name: child.title })
    expect(fetchMock.mock.calls.every(([, init]) => !init?.method || init.method === "GET")).toBe(
      true,
    )
  })

  it("lists and revokes a read-only link", async () => {
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    vi.stubGlobal(
      "confirm",
      vi.fn(() => true),
    )
    let revoked = false
    const fetchMock = vi.fn((input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost").pathname
      if (url.endsWith("/shares"))
        return json(
          revoked
            ? []
            : [{ id: "a".repeat(64), node_id: null, title: null, created_at: root.created_at }],
        )
      if (url.endsWith(`/shares/${"a".repeat(64)}`) && init?.method === "DELETE") {
        revoked = true
        return Promise.resolve(new Response(null, { status: 204 }))
      }
      return json(
        exploration([
          {
            ...root,
            turns: [
              {
                id: "t1",
                node_id: root.id,
                prompt: "Original",
                response: "Answer",
                status: "completed",
                error: null,
                created_at: root.created_at,
                completed_at: root.created_at,
              },
            ],
          },
        ]),
      )
    })
    vi.stubGlobal("fetch", fetchMock)
    const user = userEvent.setup()
    render(<App />)
    await screen.findByRole("heading", { name: root.title })
    await user.click(screen.getByLabelText("Share read-only"))
    const revoke = await screen.findByRole("button", { name: "Revoke" })
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] })
    await act(async () => {
      fireEvent.click(revoke)
    })
    expect(screen.getByText("Read-only link revoked.")).toHaveAttribute("role", "status")
    expect(screen.getByLabelText("Share read-only")).not.toHaveTextContent("revoked")
    await act(async () => {
      vi.advanceTimersByTime(2500)
    })
    expect(screen.queryByText("Read-only link revoked.")).not.toBeInTheDocument()
    expect(fetchMock).toHaveBeenCalledWith(
      expect.stringContaining(`/shares/${"a".repeat(64)}`),
      expect.objectContaining({ method: "DELETE" }),
    )
  })

  it("stops a live turn and offers an explicit retry", async () => {
    startAt("/e/exp-1/root-node")
    window.localStorage.setItem("tumble:write:exp-1", "write-secret")
    let calls = 0
    vi.stubGlobal(
      "fetch",
      vi.fn((input: string | URL | Request, init?: RequestInit) => {
        const url = new URL(String(input), "http://localhost").pathname
        if (url.endsWith("/api/explorations/exp-1"))
          return json(
            exploration([
              {
                ...root,
                turns: [
                  {
                    id: "old",
                    node_id: root.id,
                    prompt: "Initial",
                    response: "Initial.",
                    status: "completed",
                    error: null,
                    created_at: root.created_at,
                    completed_at: root.created_at,
                  },
                ],
              },
            ]),
          )
        if (url.endsWith("/root-node/turns") || url.endsWith("/turns/retry/revise")) {
          calls += 1
          if (calls > 1)
            return sse(
              'event: start\ndata: {"turn_id":"retry"}\n\nevent: text\ndata: {"text":"Recovered."}\n\nevent: done\ndata: {"turn_id":"retry"}\n\n',
            )
          return new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () =>
              reject(new DOMException("Aborted", "AbortError")),
            )
          })
        }
        return json({ message: "Missing" }, 404)
      }),
    )
    const user = userEvent.setup()
    render(<App />)

    await screen.findByRole("heading", { name: "How do transformers learn?" })
    await user.type(screen.getByLabelText(/Ask a follow-up/), "Explain positional encoding.")
    await user.click(screen.getByRole("button", { name: "Send follow-up" }))
    await user.click(await screen.findByRole("button", { name: /Stop/i }))
    expect(await screen.findByText("Stopped by you.")).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: /Retry/i }))
    expect(await screen.findByText("Recovered.")).toBeInTheDocument()
    expect(screen.getAllByText("Explain positional encoding.")).toHaveLength(1)
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: /Stop/i })).not.toBeInTheDocument(),
    )
  })
})

describe("Hacker News knowledge base", () => {
  const source = {
    number: 1,
    hn_id: 42,
    title: "Practical UI design",
    article_url: "https://example.com/ui",
    discussion_url: "https://news.ycombinator.com/item?id=42",
    excerpt: "Use spacing and typography to establish hierarchy.",
    score: 0.8,
  }

  it("saves the selected knowledge base and displays streamed sources", async () => {
    startAt()
    const data = exploration()
    data.exploration.knowledge_base = "hacker_news"
    const fetch = vi.fn((url: string, init?: RequestInit) => {
      if (url === "/api/knowledge-bases")
        return json([
          {
            id: "hacker_news",
            name: "Hacker News articles",
            description: "Articles shared on Hacker News.",
            available: true,
          },
        ])
      if (url === "/api/explorations" && init?.method === "POST")
        return json({ exploration_id: "exp-1", root_node_id: "root-node", write_token: "owner" })
      if (url.endsWith("/turns"))
        return sse(
          `event: start\ndata: ${JSON.stringify({ turn_id: "hn-turn", sources: [{ ...source, provider: "hacker_news", metadata: { hn_id: source.hn_id, discussion_url: source.discussion_url } }], retrieval_status: "matched" })}\n\nevent: text\ndata: {"text":"Use visual hierarchy."}\n\nevent: done\ndata: {"turn_id":"hn-turn"}\n\n`,
        )
      return json(data)
    })
    vi.stubGlobal("fetch", fetch)
    render(<App />)
    const user = userEvent.setup()
    expect(
      screen.queryByRole("button", { name: "Remove General knowledge" }),
    ).not.toBeInTheDocument()
    await user.click(screen.getByLabelText("Knowledge base"))
    await user.click(await screen.findByRole("button", { name: /^Hacker News articles/ }))
    await user.click(screen.getByRole("button", { name: "About knowledge bases" }))
    expect(screen.getByRole("tooltip")).toHaveTextContent(
      "The model always uses its general knowledge",
    )
    await user.type(screen.getByLabelText("What do you want to understand?"), "Improve my UI")
    await user.click(screen.getByRole("button", { name: /Start learning/ }))
    await screen.findByText("Sources (1)")
    expect(
      JSON.parse(
        String(
          fetch.mock.calls.find(
            ([url, init]) => url === "/api/explorations" && init?.method === "POST",
          )?.[1]?.body,
        ),
      ),
    ).toEqual({ topic: "Improve my UI", knowledge_base: "hacker_news" })
    expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
      "title",
      "Knowledge base: Hacker News articles",
    )
    expect(screen.queryByText("Hacker News KB")).not.toBeInTheDocument()
    await user.click(screen.getByText("Sources (1)"))
    expect(screen.getByRole("link", { name: "[1] Practical UI design" })).toHaveAttribute(
      "href",
      source.article_url,
    )
    expect(screen.getByRole("link", { name: "HN discussion" })).toHaveAttribute("rel", "noreferrer")
    expect(screen.getByText(source.excerpt)).toBeVisible()
  })

  it("renders provider-neutral evidence without an HN discussion link", async () => {
    startAt("/e/exp-1/root-node#share=reader")
    const study = {
      number: 1,
      provider: "pubmed",
      metadata: { pmid: "123" },
      title: "Research study",
      article_url: "https://pubmed.ncbi.nlm.nih.gov/123/",
      excerpt: "Saved abstract evidence.",
      score: 0.8,
    }
    const data = exploration(
      [
        {
          ...root,
          turns: [
            {
              id: "study-turn",
              node_id: root.id,
              prompt: "Research",
              response: "Study findings.",
              status: "completed",
              error: null,
              created_at: root.created_at,
              completed_at: root.created_at,
              sources: [study],
              retrieval_status: "matched",
            },
          ],
        },
      ],
      false,
    )
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(data)),
    )
    render(<App />)
    await userEvent.setup().click(await screen.findByText("Sources (1)"))
    expect(screen.getByRole("link", { name: "[1] Research study" })).toHaveAttribute(
      "href",
      study.article_url,
    )
    expect(screen.getByText(study.excerpt)).toBeVisible()
    expect(screen.queryByRole("link", { name: "HN discussion" })).not.toBeInTheDocument()
    expect(screen.queryByRole("link", { name: "Discussion" })).not.toBeInTheDocument()
  })

  it("hydrates source snapshots for shared conversations", async () => {
    startAt("/e/exp-1/root-node#share=reader")
    const data = exploration(
      [
        {
          ...root,
          turns: [
            {
              id: "hn-turn",
              node_id: root.id,
              prompt: "UI",
              response: "Use hierarchy.",
              status: "completed",
              error: null,
              created_at: root.created_at,
              completed_at: root.created_at,
              sources: [source],
              retrieval_status: "matched",
            },
          ],
        },
      ],
      false,
    )
    data.exploration.knowledge_base = "hacker_news"
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(data)),
    )
    render(<App />)
    await screen.findByText("Sources (1)")
    expect(screen.queryByText("Hacker News KB")).not.toBeInTheDocument()
    expect(screen.queryByLabelText("Change knowledge base")).not.toBeInTheDocument()
    expect(screen.queryByRole("button", { name: /Regenerate/ })).not.toBeInTheDocument()
  })

  it("opens exact saved evidence from citations and flags mismatched references", async () => {
    startAt("/e/exp-1/root-node#share=reader")
    const data = exploration(
      [
        {
          ...root,
          turns: [
            {
              id: "inspect-turn",
              node_id: root.id,
              prompt: "UI",
              response:
                "Use spacing [1](https://example.com/ui). Wrong reference [2](https://example.com/other).",
              status: "completed",
              error: null,
              created_at: root.created_at,
              completed_at: root.created_at,
              sources: [source],
              retrieval_status: "matched",
            },
          ],
        },
      ],
      false,
    )
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(data)),
    )
    render(<App />)
    const citation = await screen.findByRole("button", { name: "View excerpt for citation 1" })
    await userEvent.setup().click(citation)
    const passage = screen.getByRole("blockquote", { name: "Saved passage for citation 1" })
    expect(passage).toHaveFocus()
    expect(passage).toHaveTextContent(source.excerpt)
    expect(passage.closest("details")).toHaveAttribute("open")
    const unmatchedLink = screen.getByRole("link", { name: "[2]" })
    expect(unmatchedLink).toHaveClass("citation-unmatched")
    expect(unmatchedLink).toHaveAttribute("href", "https://example.com/other")
    expect(screen.queryByText(/Uncited text is model background/)).not.toBeInTheDocument()
  })

  it("shows the persisted no-match state without implying cited evidence", async () => {
    startAt("/e/exp-1/root-node")
    const data = exploration(
      [
        {
          ...root,
          turns: [
            {
              id: "empty",
              node_id: root.id,
              prompt: "Unsupported",
              response: "I could not find evidence.",
              status: "completed",
              error: null,
              created_at: root.created_at,
              completed_at: root.created_at,
              retrieval_status: "no_matches",
              sources: [],
            },
          ],
        },
      ],
      false,
    )
    data.exploration.knowledge_base = "hacker_news"
    vi.stubGlobal(
      "fetch",
      vi.fn(() => json(data)),
    )
    render(<App />)
    const general = await screen.findByRole("button", { name: "General knowledge" })
    await userEvent.setup().click(general)
    expect(screen.getByRole("tooltip")).toHaveTextContent(
      "No relevant knowledge-base sources were found for this answer.",
    )
    expect(
      screen.queryByText(
        "No useful Hacker News evidence was found. This answer uses general knowledge, not verified recent reporting.",
      ),
    ).not.toBeInTheDocument()
    expect(screen.queryByText(/Sources \(/)).not.toBeInTheDocument()
  })
})

it("loads only visible panel histories from metadata and retains quoted follow-up labels", async () => {
  const nodes = [
    root,
    { ...root, id: "child", parent_id: root.id, title: "Attention", depth: 1 },
    { ...root, id: "other", parent_id: root.id, title: "Unrelated", depth: 1 },
  ]
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/child")
  const fetch = vi.fn((input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith("?metadata=true"))
      return json(
        exploration(
          nodes.map((node) => ({ ...node, turns: [], turn_count: 1, turns_loaded: false })),
        ),
      )
    if (url.endsWith("/turns"))
      return json([
        {
          id: url.includes("/child/") ? "child-turn" : "root-turn",
          node_id: url.includes("/child/") ? "child" : root.id,
          prompt: "Question",
          response: "Saved answer",
          status: "completed",
          error: null,
          created_at: root.created_at,
          completed_at: root.created_at,
        },
      ])
    return json({ error: "Unexpected request" }, 404)
  })
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  await waitFor(() => expect(screen.getAllByText("Saved answer")).toHaveLength(2))
  expect(screen.getByLabelText('Ask a follow-up about "Attention"')).toBeEnabled()
  expect(fetch.mock.calls.some(([url]) => String(url).includes("/other/"))).toBe(false)
  expect(fetch.mock.calls.some(([url]) => String(url).endsWith("/api/explorations/exp-1"))).toBe(
    false,
  )
})

it("warns when a saved answer depends on replaced context", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/root-node")
  vi.stubGlobal(
    "fetch",
    vi.fn(() =>
      json(
        exploration([
          {
            ...root,
            turns: [
              {
                id: "stale",
                node_id: root.id,
                prompt: "Follow up",
                response: "Previous context answer",
                status: "completed",
                error: null,
                created_at: root.created_at,
                completed_at: root.created_at,
                context_stale: true,
              },
            ],
          },
        ]),
      ),
    ),
  )
  render(<App />)
  expect(await screen.findByRole("note")).toHaveTextContent("An earlier answer changed.")
  expect(screen.getByRole("button", { name: /Regenerate answer/ })).toBeEnabled()
})

it("polls only the saved attempt after replaying a detached running action", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/root-node")
  const saved = {
    id: "first",
    node_id: root.id,
    prompt: "Initial",
    response: "Initial answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const detached = {
    ...saved,
    id: "detached",
    prompt: "Follow up",
    response: "Saved partial",
    status: "running",
    completed_at: null,
  }
  const fetch = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    if (url.endsWith("?metadata=true")) return json(exploration([{ ...root, turns: [saved] }]))
    if (init?.method === "POST")
      return sse(
        `event: start\ndata: {"turn_id":"detached"}\n\nevent: snapshot\ndata: ${JSON.stringify(detached)}\n\n`,
      )
    if (url.endsWith("/turns/detached"))
      return json({ ...detached, status: "completed", response: "Recovered saved answer" })
    return json({ error: "Unexpected request" }, 404)
  })
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  const user = userEvent.setup()
  await screen.findByText("Initial answer")
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
  await user.type(
    screen.getByLabelText('Ask a follow-up about "How do transformers learn?"'),
    "Follow up",
  )
  await user.click(screen.getByRole("button", { name: "Send follow-up" }))
  await act(async () => {
    vi.advanceTimersByTime(2500)
  })
  expect(screen.getByText("Recovered saved answer")).toBeVisible()
  expect(fetch.mock.calls.filter(([url]) => String(url).includes("?metadata=true"))).toHaveLength(1)
  expect(fetch.mock.calls.some(([url]) => String(url).endsWith("/turns/detached"))).toBe(true)
  expect(fetch.mock.calls.some(([url]) => String(url).endsWith("/api/explorations/exp-1"))).toBe(
    false,
  )
})

it("recovers a completed saved answer after losing the final stream event without regenerating", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/root-node")
  const saved = {
    id: "first",
    node_id: root.id,
    prompt: "Initial",
    response: "Initial answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const fetch = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    if (url.endsWith("?metadata=true")) return json(exploration([{ ...root, turns: [saved] }]))
    // The server saved completion, but the connection only delivered this partial.
    if (init?.method === "POST")
      return sse(
        'event: start\ndata: {"turn_id":"lost-done"}\n\nevent: text\ndata: {"text":"Partial"}\n\n',
      )
    if (url.endsWith("/turns/lost-done"))
      return json({
        ...saved,
        id: "lost-done",
        prompt: "Follow up",
        response: "Authoritative completed answer",
      })
    return json({ error: "Unexpected request" }, 404)
  })
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  const user = userEvent.setup()
  await screen.findByText("Initial answer")
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
  await user.type(
    screen.getByLabelText('Ask a follow-up about "How do transformers learn?"'),
    "Follow up",
  )
  await user.click(screen.getByRole("button", { name: "Send follow-up" }))
  await act(async () => {
    vi.advanceTimersByTime(2500)
  })
  expect(screen.getByText("Authoritative completed answer")).toBeVisible()
  expect(fetch.mock.calls.filter(([, init]) => init?.method === "POST")).toHaveLength(1)
  expect(fetch.mock.calls.filter(([url]) => String(url).endsWith("/turns/lost-done"))).toHaveLength(
    1,
  )
  expect(screen.getByLabelText('Ask a follow-up about "How do transformers learn?"')).toBeEnabled()
  expect(screen.queryByText("Partial")).not.toBeInTheDocument()
})

it("updates owner credentials from another tab before the next write", async () => {
  rememberToken("exp-1", "old-owner")
  startAt("/e/exp-1/root-node")
  const saved = {
    id: "first",
    node_id: root.id,
    prompt: "Initial",
    response: "Saved answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const fetch = vi.fn((_input, init?: RequestInit) =>
    init?.method === "POST"
      ? sse('event: start\ndata: {"turn_id":"next"}\n\nevent: done\ndata: {"turn_id":"next"}\n\n')
      : json(exploration([{ ...root, turns: [saved] }])),
  )
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  await screen.findByText("Saved answer")
  act(() => {
    window.localStorage.setItem("tumble:write:exp-1", "new-owner")
    window.dispatchEvent(
      new StorageEvent("storage", { key: "tumble:write:exp-1", newValue: "new-owner" }),
    )
  })
  await screen.findByText("Saved answer")
  await userEvent.setup().click(screen.getByRole("button", { name: /Regenerate answer/ }))
  await waitFor(() =>
    expect(
      fetch.mock.calls.some(
        ([, init]) =>
          init?.method === "POST" &&
          (init.headers as Record<string, string>)?.Authorization === "Bearer new-owner",
      ),
    ).toBe(true),
  )
})

it.each([true, false])(
  "pages answer revisions in place with matching citations/copy (owner=%s)",
  async (canWrite) => {
    startAt(canWrite ? "/e/exp-1/root-node" : "/e/exp-1/root-node#share=example")
    if (canWrite) rememberToken("exp-1", "write-secret")
    const source = (title: string) => [
      {
        number: 1,
        hn_id: 42,
        title,
        article_url: "https://example.org/article",
        discussion_url: "https://news.ycombinator.com/item?id=42",
        excerpt: title,
        score: 0.8,
      },
    ]
    const base = {
      node_id: root.id,
      status: "completed" as const,
      error: null,
      created_at: root.created_at,
      completed_at: root.created_at,
    }
    const first = {
      ...base,
      id: "version-1",
      prompt: "Original question",
      response: "Original version text",
      sources: source("Original source"),
    }
    const second = {
      ...base,
      id: "version-2",
      revises_turn_id: first.id,
      prompt: "Edited question",
      response: "Second version text",
    }
    const latest = {
      ...base,
      id: "version-3",
      revises_turn_id: second.id,
      prompt: "Edited question",
      response: "Latest version text",
      sources: source("Latest source"),
    }
    const fetch = vi.fn((input: string | URL | Request) =>
      String(input).endsWith("/history")
        ? json([second, { ...first, id: "unrelated", response: "Unrelated answer" }, first])
        : json(exploration([{ ...root, turns: [latest] }], canWrite)),
    )
    vi.stubGlobal("fetch", fetch)
    const user = userEvent.setup()
    const copy = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue(undefined)
    render(<App />)
    await screen.findByText("Latest version text")
    await screen.findByText("3 / 3")
    expect(screen.queryByText("Owner access", { selector: "summary" })).not.toBeInTheDocument()
    expect(screen.queryByText("Previous answer versions")).not.toBeInTheDocument()
    expect(screen.queryByText("Click marked concepts to travel deeper")).not.toBeInTheDocument()
    expect(screen.queryByText(/\/ 20 depth/)).not.toBeInTheDocument()
    expect(document.querySelector(".workspace-footer")).not.toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: "Previous answer version" }))
    await screen.findByText("Second version text")
    await user.click(screen.getByRole("button", { name: "Previous answer version" }))
    await screen.findByText("Original version text")
    expect(screen.getByText("Original question")).toBeInTheDocument()
    expect(screen.getByText("1 / 3")).toBeInTheDocument()
    expect(screen.queryByText("Unrelated answer")).not.toBeInTheDocument()
    expect(screen.queryByRole("button", { name: /Regenerate answer/ })).not.toBeInTheDocument()
    await user.click(screen.getByText("Sources (1)"))
    expect(screen.getByRole("link", { name: "[1] Original source" })).toBeInTheDocument()
    expect(screen.queryByRole("link", { name: "[1] Latest source" })).not.toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: "Copy answer" }))
    expect(copy).toHaveBeenCalledWith("Original version text")
    await user.click(screen.getByRole("button", { name: "Next answer version" }))
    await user.click(screen.getByRole("button", { name: "Next answer version" }))
    await screen.findByText("Latest version text")
    expect(screen.getByRole("button", { name: "Copy answer" })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: "Copied" })).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Next answer version" })).toBeDisabled()
    expect(fetch.mock.calls.filter(([input]) => String(input).endsWith("/history"))).toHaveLength(1)
  },
)

it("polls visible completed annotations and renders exact phrases as branch buttons", async () => {
  const response = "Cilium uses eBPF for packet processing and identity-based policy for workloads."
  const pending = {
    id: "annotated",
    node_id: root.id,
    prompt: "Compare AKS networking",
    response,
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
    concept_annotations: [] as string[],
    concept_annotation_status: "pending" as const,
  }
  const fetch = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
    if (String(input).endsWith("/turns/annotated")) {
      expect((init?.headers as Record<string, string>).Authorization).toBe("Bearer write-secret")
      return json({
        ...pending,
        concept_annotations: ["eBPF", "identity-based policy"],
        concept_annotation_status: "ready",
      })
    }
    return json(
      exploration([
        { ...root, turns: [pending] },
        {
          ...root,
          id: "hidden",
          parent_id: root.id,
          title: "Hidden",
          turns: [{ ...pending, node_id: "hidden", id: "hidden-answer" }],
        },
      ]),
    )
  })
  vi.stubGlobal("fetch", fetch)
  window.localStorage.setItem("tumble:write:exp-1", "write-secret")
  startAt("/e/exp-1/root-node")
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] })
  await act(async () => {
    render(<App />)
  })
  await screen.findByText(response)
  expect(screen.queryByRole("button", { name: "eBPF" })).not.toBeInTheDocument()
  await act(async () => {
    vi.advanceTimersByTime(2500)
  })
  expect(screen.getByRole("button", { name: "eBPF" })).toBeEnabled()
  expect(screen.getByRole("button", { name: "identity-based policy" })).toBeEnabled()
  expect(screen.getByTitle('Open "eBPF"')).toBeInTheDocument()
  expect(fetch.mock.calls.some(([url]) => String(url).includes("hidden-answer"))).toBe(false)
  expect(fetch.mock.calls.filter(([url]) => String(url).endsWith("/turns/annotated"))).toHaveLength(
    1,
  )
})

it("hydrates saved concept annotations on a read-only answer without changing its text", async () => {
  const response = "Cilium uses [[eBPF]] and identity-based policy."
  vi.stubGlobal(
    "fetch",
    vi.fn(() =>
      json(
        exploration(
          [
            {
              ...root,
              turns: [
                {
                  id: "annotated",
                  node_id: root.id,
                  prompt: "Compare networking",
                  response,
                  status: "completed",
                  error: null,
                  created_at: root.created_at,
                  completed_at: root.created_at,
                  concept_annotations: ["eBPF", "identity-based policy"],
                  concept_annotation_status: "ready",
                },
              ],
            },
          ],
          false,
        ),
      ),
    ),
  )
  startAt("/e/exp-1/root-node#share=reader")
  render(<App />)
  expect(await screen.findByRole("button", { name: "eBPF" })).toBeDisabled()
  expect(screen.getByRole("button", { name: "identity-based policy" })).toBeDisabled()
  expect(screen.queryByText("[[eBPF]]")).not.toBeInTheDocument()
  expect(response).toContain("[[eBPF]]")
})

it("changes the active branch KB without replacing answers, citations or composer drafts", async () => {
  const saved = {
    id: "kb-old",
    node_id: "child",
    prompt: "Explain",
    response: "Saved response remains unchanged.",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const parent = {
    ...root,
    turns: [
      {
        ...saved,
        id: "parent-answer",
        node_id: root.id,
        response: "Parent answer remains unchanged.",
      },
    ],
  }
  const child = {
    ...root,
    id: "child",
    parent_id: root.id,
    title: "Attention",
    depth: 1,
    turns: [saved],
  }
  const catalog = [
    {
      id: "general",
      name: "General knowledge",
      description: "General model knowledge",
      available: true,
    },
    {
      id: "hacker_news",
      name: "Hacker News articles",
      description: "Supplement with articles",
      available: true,
    },
  ]
  const save = deferred<Response>()
  const fetch = vi.fn((url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/knowledge-bases")) return json(catalog)
    if (init?.method === "PATCH") return save.promise
    return json(exploration([parent, child]))
  })
  vi.stubGlobal("fetch", fetch)
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/child")
  render(<App />)
  const user = userEvent.setup()
  const draft = await screen.findByLabelText('Ask a follow-up about "Attention"')
  await user.type(draft, "Keep this draft")
  const kb = screen.getByLabelText("Change knowledge base")
  const share = screen.getByLabelText("Share read-only")
  expect(kb.compareDocumentPosition(share) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  await user.click(kb)
  await user.click(await screen.findByRole("button", { name: "Knowledge base" }))
  await user.click(await screen.findByRole("button", { name: /^Hacker News articles/ }))
  expect(fetch.mock.calls.some(([, init]) => init?.method === "PATCH")).toBe(false)
  await user.click(screen.getByRole("button", { name: /^Apply to this branch/ }))
  expect(draft).toBeEnabled()
  expect(draft).toHaveValue("Keep this draft")
  expect(
    screen
      .getAllByRole("button", { name: "Send follow-up" })
      .every((button) => button.hasAttribute("disabled")),
  ).toBe(true)
  await act(async () =>
    save.resolve(
      new Response(
        JSON.stringify({
          exploration_id: "exp-1",
          knowledge_base: "general",
          nodes: [
            { id: root.id, knowledge_base: null },
            { id: "child", knowledge_base: "hacker_news" },
          ],
        }),
      ),
    ),
  )
  expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: Hacker News articles",
  )
  expect(screen.queryByText("Hacker News KB")).not.toBeInTheDocument()
  const confirmation = screen.getByText(
    'Hacker News articles will be used for future answers in "Attention". Saved answers are unchanged.',
  )
  expect(confirmation).toBeVisible()
  expect(confirmation).toHaveClass("workspace-toast")
  expect(confirmation).toHaveAttribute("role", "status")
  expect(screen.queryByLabelText("Dismiss knowledge base notice")).not.toBeInTheDocument()
  expect(draft).toHaveValue("Keep this draft")
  expect(screen.getByText(saved.response)).toBeVisible()
  expect(screen.getByText("Parent answer remains unchanged.")).toBeVisible()
  expect(fetch.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false)
  await user.click(screen.getByRole("button", { name: 'Root: "How do transformers learn?"' }))
  expect(screen.getByLabelText("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: No additional sources",
  )
  expect(screen.queryByText("Hacker News KB")).not.toBeInTheDocument()
})

it("clears regeneration immediately before server admission and restores the saved answer on network failure", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/root-node")
  const saved = {
    id: "first",
    node_id: root.id,
    prompt: "Initial",
    response: "Original recoverable answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const revision = deferred<Response>()
  vi.stubGlobal(
    "fetch",
    vi.fn((_url, init?: RequestInit) =>
      init?.method === "POST" ? revision.promise : json(exploration([{ ...root, turns: [saved] }])),
    ),
  )
  render(<App />)
  await screen.findByText(saved.response)
  await userEvent.setup().click(screen.getByRole("button", { name: "Regenerate answer" }))
  expect(screen.queryByText(saved.response)).not.toBeInTheDocument()
  expect(screen.getByRole("status", { name: "Preparing replacement answer" })).toHaveTextContent(
    "Preparing new answer",
  )
  expect(screen.queryByRole("button", { name: "Copy answer" })).not.toBeInTheDocument()
  await act(async () => revision.reject(new TypeError("Response lost")))
  expect(await screen.findByText(saved.response)).toBeInTheDocument()
  expect(screen.getByRole("note")).toHaveTextContent("The replacement has not been confirmed yet.")
})

it("dismisses knowledge-base confirmation toasts automatically after five seconds", async () => {
  vi.useFakeTimers()
  try {
    rememberToken("exp-1", "owner")
    startAt("/e/exp-1/root-node")
    const saved = {
      id: "toast-turn",
      node_id: root.id,
      prompt: "Question",
      response: "Saved answer",
      status: "completed" as const,
      error: null,
      created_at: root.created_at,
      completed_at: root.created_at,
    }
    const catalog = [
      {
        id: "general",
        name: "General knowledge",
        description: "General model knowledge",
        available: true,
      },
      {
        id: "hacker_news",
        name: "Hacker News articles",
        description: "Supplement answers with articles",
        available: true,
      },
    ]
    vi.stubGlobal(
      "fetch",
      vi.fn((url: RequestInfo | URL, init?: RequestInit) => {
        if (String(url).endsWith("/knowledge-bases")) return json(catalog)
        if (init?.method === "PATCH")
          return json({
            exploration_id: "exp-1",
            knowledge_base: "hacker_news",
            nodes: [{ id: root.id, knowledge_base: null }],
          })
        return json(exploration([{ ...root, turns: [saved] }]))
      }),
    )
    await act(async () => {
      render(<App />)
    })
    const trigger = screen.getByLabelText("Change knowledge base")
    await act(async () => {
      const details = trigger.closest("details")!
      details.open = true
      fireEvent(details, new Event("toggle"))
    })
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Knowledge base" }))
    })
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /^Hacker News articles/ }))
    })
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /^Apply to entire conversation/ }))
    })
    const message =
      "Hacker News articles will be used for future answers throughout this conversation. Saved answers are unchanged."
    expect(screen.getByText(message)).toHaveClass("workspace-toast")
    act(() => {
      vi.advanceTimersByTime(4999)
    })
    expect(screen.getByText(message)).toBeInTheDocument()
    act(() => {
      vi.advanceTimersByTime(1)
    })
    expect(screen.queryByText(message)).not.toBeInTheDocument()
    expect(screen.getByText("Saved answer")).toBeInTheDocument()
  } finally {
    vi.useRealTimers()
  }
})

it("opens all saved branches from metadata and navigates lazily without generating another answer", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/first-branch")
  const saved = {
    id: "root-answer",
    node_id: root.id,
    prompt: "Question",
    response: "Saved answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const first = {
    ...root,
    id: "first-branch",
    parent_id: root.id,
    title: "Attention",
    depth: 1,
    turns: [{ ...saved, id: "first-answer", node_id: "first-branch" }],
  }
  const second = {
    ...root,
    id: "second-branch",
    parent_id: root.id,
    title: "Tokenization",
    depth: 1,
    turns: [],
    turns_loaded: false,
    turn_count: 1,
  }
  const fetch = vi.fn((url: RequestInfo | URL) =>
    String(url).endsWith("/second-branch/turns")
      ? json([
          {
            ...saved,
            id: "second-answer",
            node_id: "second-branch",
            response: "Saved tokenization answer",
          },
        ])
      : json(exploration([{ ...root, turns: [saved] }, first, second])),
  )
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  const user = userEvent.setup()
  const trigger = await screen.findByRole("button", { name: "Open conversation map" })
  const book = screen.getByLabelText("Change knowledge base")
  expect(book.compareDocumentPosition(trigger) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  const reads = fetch.mock.calls.length
  await user.click(trigger)
  const map = screen.getByRole("dialog", { name: "Conversation map" })
  expect(within(map).getByRole("link", { name: 'Open "Attention", current topic' })).toHaveFocus()
  expect(
    within(map).getByRole("link", { name: 'Open "How do transformers learn?"' }),
  ).toBeInTheDocument()
  expect(fetch).toHaveBeenCalledTimes(reads)
  await user.click(within(map).getByRole("button", { name: "Close conversation map" }))
  await waitFor(() => expect(trigger).toHaveFocus())
  await user.click(trigger)
  await user.click(screen.getByRole("link", { name: 'Open "Tokenization"' }))
  expect(screen.queryByRole("dialog", { name: "Conversation map" })).not.toBeInTheDocument()
  expect(await screen.findByText("Saved tokenization answer")).toBeVisible()
  expect(window.location.pathname).toBe("/e/exp-1/second-branch")
  await waitFor(() => expect(screen.getByRole("heading", { name: "Tokenization" })).toHaveFocus())
  expect(
    fetch.mock.calls.filter(([url]) => String(url).endsWith("/second-branch/turns")),
  ).toHaveLength(1)
  expect(fetch.mock.calls.some(([url]) => String(url).includes("/first-branch/turns"))).toBe(false)
})

it("allows a scoped shared conversation map without exposing hidden branches or mutation controls", async () => {
  startAt("/e/exp-1/shared-branch#share=reader")
  const saved = {
    id: "root-answer",
    node_id: root.id,
    prompt: "Question",
    response: "Saved shared answer",
    status: "completed" as const,
    error: null,
    created_at: root.created_at,
    completed_at: root.created_at,
  }
  const branch = {
    ...root,
    id: "shared-branch",
    parent_id: root.id,
    title: "Shared topic",
    depth: 1,
    turns: [{ ...saved, id: "branch-answer", node_id: "shared-branch" }],
  }
  const fetch = vi.fn(() => json(exploration([{ ...root, turns: [saved] }, branch], false)))
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  const user = userEvent.setup()
  await user.click(await screen.findByRole("button", { name: "Open conversation map" }))
  const map = screen.getByRole("dialog", { name: "Conversation map" })
  expect(within(map).getAllByRole("link")).toHaveLength(2)
  expect(within(map).getByText("2 topics in this share")).toBeVisible()
  expect(screen.queryByLabelText("Change knowledge base")).not.toBeInTheDocument()
  expect(screen.queryByLabelText("Share read-only")).not.toBeInTheDocument()
  const rootLink = within(map).getByRole("link", { name: 'Open "How do transformers learn?"' })
  expect(rootLink).toHaveAttribute("href", "/e/exp-1/root-node#share=reader")
  await user.click(rootLink)
  expect(window.location.pathname).toBe("/e/exp-1/root-node")
  expect(window.location.hash).toBe("#share=reader")
  expect(fetch).toHaveBeenCalledTimes(1)
})

it("renders a fast saved panel without waiting for or restarting the slow sibling request", async () => {
  rememberToken("exp-1", "owner")
  startAt("/e/exp-1/child")
  const child = { ...root, id: "child", parent_id: root.id, title: "Attention", depth: 1 }
  const saved = (id: string, response: string) => [
    {
      id: `${id}-turn`,
      node_id: id,
      prompt: "Question",
      response,
      status: "completed",
      error: null,
      created_at: root.created_at,
      completed_at: root.created_at,
    },
  ]
  const rootHistory = deferred<Response>()
  const fetch = vi.fn((input: RequestInfo | URL) => {
    const url = String(input)
    if (url.endsWith("?metadata=true"))
      return json(
        exploration([root, child].map((node) => ({ ...node, turns_loaded: false, turn_count: 1 }))),
      )
    if (url.includes("/root-node/turns")) return rootHistory.promise
    if (url.includes("/child/turns")) return json(saved("child", "Fast child explanation"))
    return json({ error: "Unexpected request" }, 404)
  })
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  await screen.findByText("Fast child explanation")
  expect(screen.getByText("Loading answers…")).toBeVisible()
  expect(fetch.mock.calls.filter(([url]) => String(url).includes("/root-node/turns"))).toHaveLength(
    1,
  )
  await act(async () => rootHistory.resolve(await json(saved(root.id, "Slower root explanation"))))
  await screen.findByText("Slower root explanation")
  expect(screen.getByText("Fast child explanation")).toBeVisible()
})

it("pauses detached-attempt polling in a hidden tab and resumes without overlapping requests", async () => {
  vi.useFakeTimers()
  try {
    rememberToken("exp-1", "owner")
    startAt("/e/exp-1/root-node")
    const saved = {
      id: "detached-hidden",
      node_id: root.id,
      prompt: "Question",
      response: "Saved partial",
      status: "running" as const,
      error: null,
      created_at: root.created_at,
      completed_at: null,
    }
    let finish!: (response: Response) => void
    const fetch = vi.fn((input: RequestInfo | URL) =>
      String(input).endsWith("/turns/detached-hidden")
        ? new Promise<Response>((resolve) => {
            finish = resolve
          })
        : json(exploration([{ ...root, turns: [saved] }])),
    )
    vi.stubGlobal("fetch", fetch)
    vi.spyOn(document, "hidden", "get").mockReturnValue(true)
    await act(async () => {
      render(<App />)
    })
    await act(async () => {
      vi.advanceTimersByTime(7500)
    })
    expect(
      fetch.mock.calls.filter(([url]) => String(url).endsWith("/turns/detached-hidden")),
    ).toHaveLength(0)
    vi.spyOn(document, "hidden", "get").mockReturnValue(false)
    await act(async () => {
      vi.advanceTimersByTime(2500)
    })
    await act(async () => {
      vi.advanceTimersByTime(7500)
    })
    expect(
      fetch.mock.calls.filter(([url]) => String(url).endsWith("/turns/detached-hidden")),
    ).toHaveLength(1)
    await act(async () =>
      finish(await json({ ...saved, status: "completed", response: "Recovered output" })),
    )
    expect(screen.getByText("Recovered output")).toBeVisible()
  } finally {
    vi.useRealTimers()
  }
})

it("keeps exploration summaries hidden and makes no summary requests", async () => {
  startAt("/e/exp-1/root-node")
  rememberToken("exp-1", "owner")
  const data = exploration([
    {
      ...root,
      turns: [
        {
          id: "saved-turn",
          node_id: root.id,
          prompt: "Explain",
          response: "Saved answer.",
          status: "completed",
          error: null,
          created_at: root.created_at,
          completed_at: root.created_at,
        },
      ],
    },
  ])
  const fetch = vi.fn((_url: string) => json(data))
  vi.stubGlobal("fetch", fetch)
  render(<App />)
  await screen.findByText("Saved answer.")
  expect(screen.queryByRole("button", { name: "Summarize exploration" })).not.toBeInTheDocument()
  expect(screen.queryByLabelText("More conversation options")).not.toBeInTheDocument()
  expect(fetch.mock.calls.some((args) => String(args[0]).includes("/summary"))).toBe(false)
})

it.each([false, true])(
  "hides sketchboard from the MVP workspace (mobile=%s) without fetching it",
  async (mobile) => {
    vi.stubGlobal(
      "matchMedia",
      vi.fn((query: string) => ({
        matches: mobile && query === "(max-width: 900px)",
        media: query,
        onchange: null,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        addListener: vi.fn(),
        removeListener: vi.fn(),
        dispatchEvent: vi.fn(),
      })),
    )
    const fetchMock = vi.fn((_input: string | URL | Request) => json(exploration()))
    vi.stubGlobal("fetch", fetchMock)
    rememberToken("exp-1", "owner")
    startAt("/e/exp-1/root-node")
    render(<App />)
    await screen.findByRole("button", { name: "Open conversation map" })
    if (mobile) {
      const more = screen.getByLabelText("More conversation options")
      await userEvent.setup().click(more)
    }
    expect(
      screen.queryByRole("button", { name: "Sketchboard", hidden: true }),
    ).not.toBeInTheDocument()
    expect(document.querySelector(".sketchboard-button")).toBeNull()
    expect(fetchMock.mock.calls.every((call) => !String(call[0]).includes("sketch"))).toBe(true)
  },
)
