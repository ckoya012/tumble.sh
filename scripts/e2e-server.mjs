// Run only with a disposable database. Never read .env or call a real answer provider.
import { createServer } from "node:http"
import { spawn } from "node:child_process"
import { mkdirSync, openSync } from "node:fs"
import { fileURLToPath } from "node:url"
import { resolve, dirname } from "node:path"

if (!process.env.DATABASE_URL || process.env.E2E_DATABASE_CONFIRMED !== "1") {
  throw new Error(
    "Set DATABASE_URL to a dedicated test database and E2E_DATABASE_CONFIRMED=1. Browser tests write and delete conversations.",
  )
}
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..")
let calls = 0
const provider = createServer(async (request, response) => {
  if (request.url === "/stats") {
    response.writeHead(200, { "Content-Type": "application/json" })
    response.end(JSON.stringify({ calls }))
    return
  }
  if (request.method === "GET" && request.url === "/models") {
    response.writeHead(200, { "Content-Type": "application/json" })
    response.end(JSON.stringify({ data: [{ id: "test" }] }))
    return
  }
  if (request.method !== "POST") {
    response.writeHead(404)
    response.end()
    return
  }
  let raw = ""
  for await (const chunk of request) raw += chunk
  const body = JSON.parse(raw)
  const input = body.messages[1].content
  calls++
  if (body.stream === false) {
    response.writeHead(200, { "Content-Type": "application/json" })
    response.end(
      JSON.stringify({
        model: "test",
        usage: { prompt_tokens: 12, completion_tokens: 2, total_tokens: 14 },
        choices: [{ finish_reason: "stop", message: { content: "[]" } }],
      }),
    )
    return
  }
  response.writeHead(200, { "Content-Type": "text/event-stream" })
  response.flushHeaders()
  if (input.includes("Current request: slow generation"))
    await new Promise((resolve) => setTimeout(resolve, 6000))
  const content = input.includes("Current request: long editing answer")
    ? Array.from(
        { length: 24 },
        (_, index) =>
          `Paragraph ${index + 1}: This deterministic long answer creates enough history to verify that editing reveals its prompt without moving the document or another panel.`,
      ).join("\n\n")
    : input.includes("Current request: render math and mermaid")
      ? 'Math: $x^2$.\n\n```mermaid\nflowchart LR\n A[Question] --> B[Answer]\n```\n\n```python\nprint("hello")\n```'
      : 'A useful explanation explores [[Attention mechanics]].\n\n```python\nprint("hello")\n```'
  response.write(
    `data: ${JSON.stringify({ choices: [{ delta: { content }, finish_reason: null }] })}\n\n`,
  )
  response.write(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }] })}\n\n`)
  if (body.stream_options?.include_usage) {
    // Deliberately synthetic counts, never an estimate for a real provider.
    response.write(
      `data: ${JSON.stringify({ model: "test", choices: [], usage: { prompt_tokens: 128, completion_tokens: 32, total_tokens: 160 } })}\n\n`,
    )
  }
  response.end("data: [DONE]\n\n")
})
provider.listen(3103, "127.0.0.1")
// Optional sanitized stage capture for the synthetic latency benchmark only.
let apiLog
if (process.env.LATENCY_TRACE === "1") {
  mkdirSync(resolve(root, "tmp/conversation-latency"), { recursive: true })
  apiLog = openSync(resolve(root, "tmp/conversation-latency/api-stages.log"), "w", 0o600)
}
const api = spawn(resolve(root, "target/debug/tumble-api"), [], {
  cwd: root,
  stdio: apiLog === undefined ? "inherit" : ["ignore", apiLog, apiLog],
  env: {
    ...process.env,
    ...(apiLog === undefined
      ? {}
      : { RUST_LOG: "tumble=info,tumble_api::timing=debug,tumble_retrieval=debug" }),
    API_ADDR: "127.0.0.1:3101",
    STATIC_DIR: "apps/web/dist",
    MONITORING_TOKEN: "monitoring-fixture-not-a-production-key",
    MODEL_PRICING_JSON: "[]",
    OPENROUTER_API_KEY: "local-e2e-only",
    OPENROUTER_BASE_URL: "http://127.0.0.1:3103",
    OPENROUTER_MODEL: "test",
    KB_CONFIG_PATH: resolve(root, "tests/browser/fixtures/knowledge-platform.json"),
    KB_SEARCH_BACKEND: "disabled",
    RETENTION_DAYS: "0",
    MAX_CONCURRENT_GENERATIONS: "1",
    // Stress-test deep maps without changing the application's default depth limit.
    MAX_EXPLORATION_DEPTH: "50",
    MAX_CREATIONS_PER_MINUTE: "100",
    MAX_GLOBAL_CREATIONS_PER_MINUTE: "100",
  },
})
function stop() {
  api.kill("SIGINT")
  provider.close()
}
process.on("SIGINT", stop)
process.on("SIGTERM", stop)
api.on("exit", (code) => {
  provider.close()
  process.exit(code ?? 1)
})
