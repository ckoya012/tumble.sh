import { test, expect, type Page } from "@playwright/test"
import { mkdir, writeFile } from "node:fs/promises"
import { performance } from "node:perf_hooks"

// Explicitly opt in. Uses the deterministic e2e provider and disposable database,
// never .env, alternative providers, or private conversations.
test("benchmark conversation lifecycle", async ({ browser, request }) => {
  test.skip(process.env.LATENCY_BENCHMARK !== "1", "Opt-in local benchmark")
  test.setTimeout(180_000)
  const samples = Number(process.env.LATENCY_SAMPLES ?? 10)
  const delay = Number(process.env.LATENCY_API_DELAY_MS ?? 40)
  if (
    !Number.isInteger(samples) ||
    samples < 2 ||
    samples > 30 ||
    !Number.isFinite(delay) ||
    delay < 0 ||
    delay > 500
  )
    throw new Error("Invalid benchmark settings")
  // The lifecycle measures parent/current panels together, so pin a genuinely wide workspace.
  const rows: {
    scenario: string
    sample: number
    first_text_ms: number
    completed_ms: number
    api_reads: number
    diagnostics: unknown[]
  }[] = []
  for (let sample = 0; sample < samples; sample++) {
    const context = await browser.newContext({
      baseURL: "http://127.0.0.1:3101",
      viewport: { width: 1440, height: 900 },
    })
    await context.addInitScript(() => {
      sessionStorage.setItem("tumble:latency", "1")
      const events: unknown[] = []
      ;(window as unknown as { __latencyEvents: unknown[] }).__latencyEvents = events
      window.addEventListener("tumble:latency", (event) =>
        events.push((event as CustomEvent).detail),
      )
    })
    const page = await context.newPage()
    let reads = 0
    page.on("request", (req) => {
      if (req.method() === "GET" && req.url().includes("/api/explorations/")) reads++
    })
    await page.route("**/api/**", async (route) => {
      await new Promise((resolve) => setTimeout(resolve, delay))
      await route.continue()
    })
    let access: { id: string; token: string } | undefined
    async function measure(
      scenario: string,
      action: () => Promise<unknown>,
      target: (page: Page) => ReturnType<Page["locator"]>,
      completed: () => Promise<unknown>,
    ) {
      const beforeReads = reads
      const started = performance.now()
      await action()
      await expect(target(page)).toContainText("A useful explanation explores")
      // Allow a browser rendering opportunity, not just a DOM mutation.
      await page.evaluate(
        () =>
          new Promise<void>((resolve) =>
            requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
          ),
      )
      const first = performance.now() - started
      await completed()
      const completed_ms = performance.now() - started
      const diagnostics = await page.evaluate(() => {
        const events = (window as unknown as { __latencyEvents: unknown[] }).__latencyEvents ?? []
        return events.splice(0)
      })
      rows.push({
        scenario,
        sample,
        first_text_ms: first,
        completed_ms,
        api_reads: reads - beforeReads,
        diagnostics,
      })
    }
    try {
      await page.goto("/")
      await page.getByLabel("What do you want to understand?").fill("Benchmark learning question")
      await measure(
        "fresh_root",
        () => page.getByRole("button", { name: "Start learning", exact: true }).click(),
        (p) => p.locator(".assistant-copy").last(),
        () =>
          expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
            1,
          ),
      )
      access = await page.evaluate(() => {
        const id = location.pathname.split("/")[2]
        return { id, token: localStorage.getItem(`tumble:write:${id}`)! }
      })
      await page.getByPlaceholder("Ask anything").fill("Explain with an example")
      await measure(
        "follow_up",
        () => page.getByRole("button", { name: "Send follow-up" }).click(),
        (p) => p.locator(".turn").nth(1).locator(".assistant-copy"),
        () =>
          expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
            2,
          ),
      )
      await measure(
        "new_branch",
        async () => {
          await page
            .getByRole("button", { name: "Attention mechanics", exact: true })
            .first()
            .click()
          await expect(
            page
              .locator(".conversation-panel[data-active]")
              .getByRole("heading", { name: "Attention mechanics", exact: true }),
          ).toBeVisible()
        },
        (p) => p.locator(".conversation-panel[data-active]").locator(".assistant-copy").last(),
        () =>
          expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
            3,
          ),
      )
      await measure(
        "regeneration",
        () =>
          page
            .locator(".conversation-panel[data-active]")
            .getByRole("button", { name: "Regenerate answer", exact: true })
            .click(),
        (p) => p.locator(".conversation-panel[data-active]").locator(".assistant-copy").last(),
        () =>
          expect(
            page
              .locator(".conversation-panel[data-active]")
              .getByRole("button", { name: "Regenerate answer", exact: true }),
          ).toHaveCount(1),
      )
      await measure(
        "reopen",
        () => page.reload(),
        (p) => p.locator(".conversation-panel[data-active]").locator(".assistant-copy").last(),
        () =>
          expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
            3,
          ),
      )
    } finally {
      if (access)
        await request.delete(`/api/explorations/${access.id}`, {
          headers: { Authorization: `Bearer ${access.token}` },
        })
      await context.close()
    }
  }
  const percentile = (xs: number[], p: number) =>
    [...xs].sort((a, b) => a - b)[Math.ceil(xs.length * p) - 1]
  const summary = [...new Set(rows.map((r) => r.scenario))].map((scenario) => {
    const group = rows.filter((r) => r.scenario === scenario)
    return {
      scenario,
      samples: group.length,
      first_text_p50_ms: percentile(
        group.map((r) => r.first_text_ms),
        0.5,
      ),
      first_text_p95_ms: percentile(
        group.map((r) => r.first_text_ms),
        0.95,
      ),
      completed_p50_ms: percentile(
        group.map((r) => r.completed_ms),
        0.5,
      ),
      api_reads: group.map((r) => r.api_reads),
    }
  })
  await mkdir("tmp/conversation-latency", { recursive: true })
  const label = process.env.LATENCY_LABEL ?? "current"
  if (!/^[a-z0-9-]+$/.test(label)) throw new Error("Invalid artifact label")
  await writeFile(
    `tmp/conversation-latency/${label}.json`,
    JSON.stringify(
      {
        fixture:
          "local deterministic provider; synthetic questions; independent fresh browser contexts",
        api_delay_ms: delay,
        summary,
        rows,
      },
      null,
      2,
    ),
  )
  console.log(JSON.stringify(summary))
})

test("profile long saved history while adding a follow-up", async ({ browser, request }) => {
  test.skip(process.env.LATENCY_BENCHMARK !== "1", "Opt-in local profile")
  const context = await browser.newContext({
    baseURL: "http://127.0.0.1:3101",
    viewport: { width: 1440, height: 900 },
  })
  await context.addInitScript(() => {
    const tasks: number[] = []
    ;(window as unknown as { __longTasks: number[] }).__longTasks = tasks
    new PerformanceObserver((list) =>
      tasks.push(...list.getEntries().map((e) => e.duration)),
    ).observe({ type: "longtask", buffered: true })
  })
  const page = await context.newPage()
  const created = await (
    await request.post("/api/explorations", { data: { topic: "Long history profile" } })
  ).json()
  const { exploration_id: id, root_node_id: root, write_token: token } = created
  const headers = { Authorization: `Bearer ${token}` }
  try {
    for (let i = 0; i < 12; i++) {
      const answer = await request.post(`/api/explorations/${id}/nodes/${root}/turns`, {
        headers,
        data: { prompt: "long editing answer" },
      })
      expect(await answer.text()).toContain("event: done")
    }
    await page.goto("/")
    await page.evaluate(({ id, token }) => localStorage.setItem(`tumble:write:${id}`, token), {
      id,
      token,
    })
    await page.goto(`/e/${id}/${root}`)
    await expect(page.locator(".turn")).toHaveCount(12)
    await expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
      12,
    )
    await page.getByPlaceholder("Ask anything").fill("One more example")
    const cdp = await context.newCDPSession(page)
    await cdp.send("Performance.enable")
    const before = await cdp.send("Performance.getMetrics")
    await page.evaluate(() => {
      ;(window as unknown as { __longTasks: number[] }).__longTasks.length = 0
    })
    const started = performance.now()
    await page.getByRole("button", { name: "Send follow-up" }).click()
    await expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
      13,
    )
    await page.evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    )
    const after = await cdp.send("Performance.getMetrics")
    const long_tasks_ms = await page.evaluate(
      () => (window as unknown as { __longTasks: number[] }).__longTasks,
    )
    const metric = (name: string) =>
      (after.metrics.find((m) => m.name === name)?.value ?? 0) -
      (before.metrics.find((m) => m.name === name)?.value ?? 0)
    const result = {
      fixture: "12 saved answers, 24 paragraphs each; one local-provider follow-up",
      completed_ms: performance.now() - started,
      script_ms: metric("ScriptDuration") * 1000,
      layout_ms: metric("LayoutDuration") * 1000,
      long_tasks_ms,
    }
    await mkdir("tmp/conversation-latency", { recursive: true })
    await writeFile("tmp/conversation-latency/long-history.json", JSON.stringify(result, null, 2))
    console.log(JSON.stringify(result))
  } finally {
    await request.delete(`/api/explorations/${id}`, { headers })
    await context.close()
  }
})
