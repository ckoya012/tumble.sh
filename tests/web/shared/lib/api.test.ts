import { afterEach, describe, expect, it, vi } from "vitest"
import { streamTurn, type StreamEvent } from "../../../../apps/web/src/shared/lib/api"

afterEach(() => vi.unstubAllGlobals())

describe("turn streaming", () => {
  it("decodes typed SSE events split across network chunks", async () => {
    const encoder = new TextEncoder()
    const chunks = [
      'event: start\r\ndata: {"turn_id":"t1"}\r\n\r',
      '\nevent: text\ndata: {"text":"hello "}\n\nevent: con',
      'cept\ndata: {"text":"attention"}\n\nevent: done\ndata: {"turn_id":"t1"}\n\n',
    ]
    vi.stubGlobal(
      "fetch",
      vi.fn(() =>
        Promise.resolve(
          new Response(
            new ReadableStream({
              start(controller) {
                for (const chunk of chunks) controller.enqueue(encoder.encode(chunk))
                controller.close()
              },
            }),
          ),
        ),
      ),
    )
    const events: StreamEvent[] = []

    await streamTurn("e1", "n1", "prompt", "secret", (event) => events.push(event))

    expect(events).toEqual([
      { type: "start", turn_id: "t1" },
      { type: "text", text: "hello " },
      { type: "concept", text: "attention" },
      { type: "done", turn_id: "t1" },
    ])
  })
})

it("decodes source snapshots from SSE start events", async () => {
  const sources = [
    {
      number: 1,
      hn_id: 42,
      title: "UI",
      article_url: "https://example.org",
      discussion_url: "https://news.ycombinator.com/item?id=42",
      excerpt: "Source text",
      score: 0.8,
    },
  ]
  vi.stubGlobal(
    "fetch",
    vi.fn(() =>
      Promise.resolve(
        new Response(
          `event: start\ndata: ${JSON.stringify({ turn_id: "t1", retrieval_status: "matched", sources })}\n\nevent: done\ndata: {"turn_id":"t1"}\n\n`,
          { headers: { "Content-Type": "text/event-stream" } },
        ),
      ),
    ),
  )
  const events: StreamEvent[] = []
  await streamTurn("e1", "n1", "prompt", "secret", (event) => events.push(event))
  expect(events[0]).toEqual({ type: "start", turn_id: "t1", retrieval_status: "matched", sources })
})

it("replays a saved running snapshot as a terminal attachment without false completion", async () => {
  const turn = {
    id: "saved",
    node_id: "node",
    prompt: "Question",
    response: "Partial",
    status: "running",
    error: null,
    created_at: "now",
    completed_at: null,
  }
  const fetch = vi.fn(() =>
    Promise.resolve(
      new Response(
        `event: start\ndata: {"turn_id":"saved"}\n\nevent: snapshot\ndata: ${JSON.stringify(turn)}\n\n`,
      ),
    ),
  )
  vi.stubGlobal("fetch", fetch)
  const events: StreamEvent[] = []
  await streamTurn(
    "exp",
    "node",
    "Question",
    "owner",
    (event) => events.push(event),
    undefined,
    undefined,
    "action-key",
  )
  expect(events.at(-1)).toEqual({ type: "snapshot", turn })
  expect(fetch).toHaveBeenCalledWith(
    expect.any(String),
    expect.objectContaining({
      headers: expect.objectContaining({ "Idempotency-Key": "action-key" }),
    }),
  )
})

describe("provider-neutral citation links", () => {
  it("handles legacy HN, generic sources and unsafe optional links", async () => {
    const { sourceDiscussion } = await import("../../../../apps/web/src/shared/lib/api")
    const common = {
      number: 1,
      title: "Study",
      article_url: "https://example.org",
      excerpt: "Evidence",
      score: 0.8,
    }
    expect(
      sourceDiscussion({
        ...common,
        hn_id: 42,
        discussion_url: "https://news.ycombinator.com/item?id=42",
      }),
    ).toContain("item?id=42")
    expect(
      sourceDiscussion({ ...common, provider: "pubmed", metadata: { pmid: "123" } }),
    ).toBeUndefined()
    // A source of HN comments already links to its thread; it gets no second, identical link.
    const thread = "https://news.ycombinator.com/item?id=42"
    expect(
      sourceDiscussion({
        ...common,
        article_url: thread,
        provider: "hacker_news",
        metadata: { hn_id: 42, discussion_url: thread },
      }),
    ).toBeUndefined()
    for (const discussion_url of [
      "javascript:alert(1)",
      "https://user:password@example.org/discuss",
      "//example.org/discuss",
      "/discuss",
      "not a URL",
      null,
    ]) {
      expect(
        sourceDiscussion({ ...common, provider: "other", metadata: { discussion_url } }),
      ).toBeUndefined()
    }
    expect(
      sourceDiscussion({
        ...common,
        provider: "other",
        metadata: { discussion_url: "https://example.org/discuss" },
      }),
    ).toBe("https://example.org/discuss")
  })
})

it("sends only roadmap identity rather than client-authored system instructions", async () => {
  const fetch = vi.fn(
    async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(
        JSON.stringify({ exploration_id: "e", root_node_id: "n", write_token: "owner" }),
        { headers: { "Content-Type": "application/json" } },
      ),
  )
  vi.stubGlobal("fetch", fetch)
  const { createExploration } = await import("../../../../apps/web/src/shared/lib/api")
  await createExploration("DevOps: DNS", undefined, "general", {
    roadmap_id: "devops",
    version: 1,
    topic_id: "networking/dns",
  })
  expect(JSON.parse(fetch.mock.calls[0][1]!.body as string)).toEqual({
    topic: "DevOps: DNS",
    roadmap: { roadmap_id: "devops", version: 1, topic_id: "networking/dns" },
  })
  await createExploration("An ordinary question")
  expect(JSON.parse(fetch.mock.calls[1][1]!.body as string)).toEqual({
    topic: "An ordinary question",
  })
})

it("decodes multi-source selections and Archive articles evidence from SSE", async () => {
  const sources = [
    {
      number: 1,
      provider: "archive",
      metadata: { categories: ["World"], published_at: "2026-11-14T10:00:00Z" },
      title: "World",
      article_url: "https://example.org/archive/story",
      excerpt: "Saved passage",
      score: 0.8,
    },
  ]
  const payload = {
    turn_id: "multi",
    knowledge_base: ["archive", "hacker_news"],
    retrieval_status: "matched",
    sources,
  }
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(
          `event: start\ndata: ${JSON.stringify(payload)}\n\nevent: done\ndata: {"turn_id":"multi"}\n\n`,
        ),
    ),
  )
  const events: StreamEvent[] = []
  await streamTurn("e", "n", "Question", "owner", (event) => events.push(event))
  expect(events[0]).toEqual({ type: "start", ...payload })
})
