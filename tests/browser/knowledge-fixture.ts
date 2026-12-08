import { expect, type Page } from "@playwright/test"
import { spawn } from "node:child_process"
import { once } from "node:events"
import { resolve } from "node:path"

/** Presentation-only cases can select HN without changing the disabled test API. */
export async function availableHackerNews(page: Page) {
  await page.route("**/api/knowledge-bases", (route) =>
    route.fulfill({
      json: [
        {
          id: "hacker_news",
          name: "Hacker News articles",
          description: "Local test articles.",
          available: true,
        },
      ],
    }),
  )
}

/** Configured source with a missing local snapshot: persistence works, retrieval fails before paid work. */
export async function configuredKnowledgeApi(page: Page) {
  const database = process.env.DATABASE_URL
  if (!database || process.env.E2E_DATABASE_CONFIRMED !== "1") {
    throw new Error("Knowledge fixture requires a confirmed disposable PostgreSQL database")
  }
  const config = resolve("tests/browser/fixtures/knowledge-platform.json")
  const api = spawn("target/debug/tumble-api", [], {
    stdio: "ignore",
    env: {
      ...process.env,
      API_ADDR: "127.0.0.1:3102",
      STATIC_DIR: "apps/web/dist",
      DATABASE_URL: database,
      OPENROUTER_API_KEY: "local-e2e-only",
      OPENROUTER_BASE_URL: "http://127.0.0.1:3103",
      OPENROUTER_MODEL: "test",
      // Question embeddings need an OpenAI key to configure the source. The missing local
      // index fails the search first, so this placeholder is never sent.
      OPENAI_API_KEY: "local-e2e-only",
      KB_CONFIG_PATH: config,
      KB_SEARCH_BACKEND: "local_snapshot",
      LOCAL_KB_DATABASE_URL: database,
      RETENTION_DAYS: "0",
      SHUTDOWN_TIMEOUT_SECONDS: "1",
      // All fixture API processes share the disposable database's admission counters.
      MAX_CREATIONS_PER_MINUTE: "100",
      MAX_GLOBAL_CREATIONS_PER_MINUTE: "100",
    },
  })
  const stop = async () => {
    if (api.exitCode === null && api.signalCode === null) {
      const exited = once(api, "exit")
      api.kill("SIGTERM")
      await exited
    }
  }
  try {
    await expect
      .poll(async () => {
        try {
          return (await fetch("http://127.0.0.1:3102/api/ready")).status
        } catch {
          return 0
        }
      })
      .toBe(200)
    await page.route("**/api/**", (route) =>
      route.continue({
        url: route.request().url().replace("127.0.0.1:3101", "127.0.0.1:3102"),
      }),
    )
    return stop
  } catch (error) {
    await stop()
    throw error
  }
}
