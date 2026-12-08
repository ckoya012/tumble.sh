import { afterEach, expect, it, vi } from "vitest"
import {
  QuizTiming,
  parseQuizServerTiming,
} from "../../../../../apps/web/src/features/learning/quiz/quiz-latency"
import { createQuiz } from "../../../../../apps/web/src/shared/lib/api"

afterEach(() => {
  delete window.__tumbleQuizLatency
  sessionStorage.clear()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

it("records bounded content-free browser stages correlated with safe server headers", () => {
  let now = 0
  vi.spyOn(performance, "now").mockImplementation(() => now)
  const timing = new QuizTiming()
  now = 2
  timing.mark("request_start")
  now = 102
  timing.headers(
    new Headers({
      "server-timing": "quiz_total;dur=90, quiz_provider_headers;dur=80",
      "x-quiz-trace": "12345678-1234-4123-8123-123456789abc",
      "x-quiz-cache": "miss",
    }),
  )
  now = 103
  timing.mark("body_read_start")
  now = 104
  timing.mark("body_received")
  now = 105
  timing.mark("json_decoded")
  timing.mark("api_ready")
  now = 107
  timing.mark("react_commit")
  now = 110
  timing.mark("render_opportunity")
  timing.finish("success")
  timing.finish("cancelled")
  const reports = window.__tumbleQuizLatency!
  expect(reports).toHaveLength(1)
  expect(reports[0]).toMatchObject({
    outcome: "success",
    trace: "12345678-1234-4123-8123-123456789abc",
    cache: "miss",
    durations_ms: {
      click_to_request: 2,
      request_to_headers: 100,
      body_read: 1,
      json_parse: 1,
      api_to_react_commit: 2,
      commit_to_render_opportunity: 3,
      unaccounted_to_headers: 10,
    },
  })
})

it("ignores unknown server timing fields, untrusted trace IDs and missing render observations", () => {
  const secret = "private-capability"
  const timing = new QuizTiming()
  timing.headers(
    new Headers({
      "server-timing": `quiz_total;dur=12, ${secret};dur=999, quiz_provider_body;dur=NaN, quiz_source;dur=-1`,
      "x-quiz-trace": secret,
      "x-quiz-cache": secret,
    }),
  )
  timing.finish("failed")
  const report = window.__tumbleQuizLatency![0]
  expect(report.server_ms).toEqual({ quiz_total: 12 })
  expect(report.trace).toBeUndefined()
  expect(report.cache).toBe("unknown")
  expect(report.durations_ms.commit_to_render_opportunity).toBeUndefined()
  expect(JSON.stringify(report)).not.toContain(secret)
  expect(parseQuizServerTiming(null)).toEqual({})
})

it("retains at most twenty local reports and emits no diagnostics network calls", () => {
  const fetch = vi.fn()
  vi.stubGlobal("fetch", fetch)
  for (let i = 0; i < 25; i++) new QuizTiming().finish("cancelled")
  expect(window.__tumbleQuizLatency).toHaveLength(20)
  expect(fetch).not.toHaveBeenCalled()
})

it("times normal quiz response reads and parsing without extra requests", async () => {
  const payload = { id: "saved", turn_id: "private-turn", questions: [] }
  const fetch = vi.fn(
    async () =>
      new Response(JSON.stringify(payload), {
        headers: { "server-timing": "quiz_total;dur=8", "x-quiz-cache": "hit" },
      }),
  )
  vi.stubGlobal("fetch", fetch)
  const timing = new QuizTiming()
  expect(
    await createQuiz("private-exploration", "private-turn", "private-owner", undefined, timing),
  ).toEqual(payload)
  timing.finish("success")
  const report = window.__tumbleQuizLatency![0]
  expect(report.stages.map((stage) => stage.stage)).toEqual([
    "clicked",
    "request_start",
    "response_headers",
    "body_read_start",
    "body_received",
    "json_decoded",
    "api_ready",
  ])
  expect(report.cache).toBe("hit")
  expect(JSON.stringify(report)).not.toContain("private-")
  expect(fetch).toHaveBeenCalledTimes(1)
})

it("delivers fragmented question events before the final persisted quiz with one request", async () => {
  const preview = {
    id: "provisional",
    turn_id: "turn",
    questions: [{ question: "Why?", choices: ["A", "B", "C", "D"] }],
  }
  let stream!: ReadableStreamDefaultController<Uint8Array>
  const encoder = new TextEncoder()
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(
          new ReadableStream<Uint8Array>({
            start(controller) {
              stream = controller
            },
          }),
          { headers: { "content-type": "application/x-ndjson" } },
        ),
    ),
  )
  let shown!: () => void
  const visible = new Promise<void>((resolve) => {
    shown = resolve
  })
  const onQuestions = vi.fn(() => shown())
  const pending = createQuiz("exp", "turn", "owner", undefined, undefined, onQuestions)
  await Promise.resolve()
  await Promise.resolve()
  const line = JSON.stringify({ type: "questions", quiz: preview }) + "\n"
  stream.enqueue(encoder.encode(line.slice(0, 7)))
  stream.enqueue(encoder.encode(line.slice(7)))
  await visible
  expect(onQuestions).toHaveBeenCalledWith(preview)
  stream.enqueue(
    encoder.encode(JSON.stringify({ type: "ready", quiz: { ...preview, id: "saved" } }) + "\n"),
  )
  stream.close()
  expect(await pending).toEqual({ ...preview, id: "saved" })
  expect(fetch).toHaveBeenCalledTimes(1)
})

it("rejects streams that end without a ready event", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(
      async () =>
        new Response(
          '{"type":"questions","quiz":{"id":"pending","turn_id":"turn","questions":[]}}\n',
          { headers: { "content-type": "application/x-ndjson" } },
        ),
    ),
  )
  await expect(createQuiz("exp", "turn", "owner", undefined, undefined, vi.fn())).rejects.toThrow(
    "interrupted",
  )
})
