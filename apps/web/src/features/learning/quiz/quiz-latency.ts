// Content-free, bounded memory-only quiz diagnostics. No analytics requests.
const SERVER_STAGES = new Set([
  "quiz_total",
  "quiz_auth_before",
  "quiz_source",
  "quiz_cache_lookup",
  "quiz_capacity",
  "quiz_accounting_link",
  "quiz_model_call",
  "quiz_accounting_register",
  "quiz_provider_headers",
  "quiz_provider_body",
  "quiz_provider_json",
  "quiz_validation",
  "quiz_auth_after",
  "quiz_save",
  "quiz_serialize",
  "quiz_db_pool_wait",
  "quiz_db_execute",
])
type Stage =
  | "clicked"
  | "request_start"
  | "response_headers"
  | "body_read_start"
  | "body_received"
  | "json_decoded"
  | "api_ready"
  | "state_queued"
  | "react_commit"
  | "render_opportunity"
type Outcome = "success" | "failed" | "cancelled"
interface QuizLatencyReport {
  operation: number
  outcome: Outcome
  elapsed_ms: number
  visibility: DocumentVisibilityState
  trace?: string
  cache: "hit" | "miss" | "unknown"
  stages: { stage: Stage; elapsed_ms: number }[]
  server_ms: Record<string, number>
  durations_ms: Record<string, number>
}
declare global {
  interface Window {
    __tumbleQuizLatency?: QuizLatencyReport[]
  }
}
let sequence = 0
const round = (n: number) => Math.round(n * 1000) / 1000
export function parseQuizServerTiming(header: string | null): Record<string, number> {
  const result: Record<string, number> = {}
  for (const entry of (header ?? "").slice(0, 8192).split(",")) {
    const match = entry.trim().match(/^([a-z_]+);dur=(\d+(?:\.\d+)?)$/)
    if (!match || !SERVER_STAGES.has(match[1])) continue
    const duration = Number(match[2])
    if (Number.isFinite(duration) && duration >= 0 && duration <= 1_000_000)
      result[match[1]] = duration
  }
  return result
}
export class QuizTiming {
  private readonly started = performance.now()
  private readonly operation = ++sequence
  private readonly stages = new Map<Stage, number>()
  private server: Record<string, number> = {}
  private trace?: string
  private cache: QuizLatencyReport["cache"] = "unknown"
  private finished = false
  constructor() {
    this.mark("clicked")
  }
  mark(stage: Stage) {
    if (!this.finished && !this.stages.has(stage))
      this.stages.set(stage, performance.now() - this.started)
  }
  headers(headers: Headers) {
    this.mark("response_headers")
    this.server = parseQuizServerTiming(headers.get("server-timing"))
    const trace = headers.get("x-quiz-trace")
    if (
      trace &&
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(trace)
    )
      this.trace = trace
    const cache = headers.get("x-quiz-cache")
    if (cache === "hit" || cache === "miss") this.cache = cache
  }
  finish(outcome: Outcome) {
    if (this.finished) return
    this.finished = true
    try {
      const durations: Record<string, number> = {}
      const span = (label: string, from: Stage, to: Stage) => {
        const a = this.stages.get(from),
          b = this.stages.get(to)
        if (a !== undefined && b !== undefined) durations[label] = round(b - a)
      }
      span("click_to_request", "clicked", "request_start")
      span("request_to_headers", "request_start", "response_headers")
      span("client_notification", "response_headers", "body_read_start")
      span("body_read", "body_read_start", "body_received")
      span("json_parse", "body_received", "json_decoded")
      span("api_to_react_commit", "api_ready", "react_commit")
      span("commit_to_render_opportunity", "react_commit", "render_opportunity")
      if (durations.request_to_headers !== undefined && this.server.quiz_total !== undefined)
        durations.unaccounted_to_headers = round(
          durations.request_to_headers - this.server.quiz_total,
        )
      const report: QuizLatencyReport = {
        operation: this.operation,
        outcome,
        elapsed_ms: round(performance.now() - this.started),
        visibility: document.visibilityState,
        ...(this.trace ? { trace: this.trace } : {}),
        cache: this.cache,
        stages: [...this.stages].map(([stage, elapsed]) => ({ stage, elapsed_ms: round(elapsed) })),
        server_ms: this.server,
        durations_ms: durations,
      }
      const history = Array.isArray(window.__tumbleQuizLatency) ? window.__tumbleQuizLatency : []
      window.__tumbleQuizLatency = [...history.slice(-19), report]
      window.dispatchEvent(new CustomEvent("tumble:quiz-latency", { detail: report }))
      try {
        if (sessionStorage.getItem("tumble:latency") === "1") console.debug("Quiz latency", report)
      } catch {
        /* Storage is optional. */
      }
    } catch {
      /* Diagnostics must never block quiz generation or rendering. */
    }
  }
}
