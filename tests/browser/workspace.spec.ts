import { availableHackerNews, configuredKnowledgeApi } from "./knowledge-fixture"
import { test, expect, type Page } from "@playwright/test"
import { spawn } from "node:child_process"
import { connect } from "node:net"

async function owner(page: Page) {
  return page.evaluate(() => {
    const id = location.pathname.split("/")[2]
    return { id, token: localStorage.getItem(`tumble:write:${id}`)! }
  })
}
async function start(page: Page, topic = "How do transformers learn?") {
  await page.goto("/")
  await page.getByLabel("What do you want to understand?").fill(topic)
  await page.getByRole("button", { name: /Start learning/ }).click()
  await expect(page.getByRole("button", { name: "Regenerate answer", exact: false })).toBeVisible()
  return owner(page)
}

test("real API: lazy opening, branching, immutable regeneration, history and reload", async ({
  page,
  request,
}) => {
  // This case exercises the wide parent/current layout; compact layouts have their own coverage.
  await page.setViewportSize({ width: 1440, height: 900 })
  const reads: string[] = []
  const errors: string[] = []
  page.on("request", (req) => {
    if (req.method() === "GET" && req.url().includes("/api/explorations/")) reads.push(req.url())
  })
  page.on("pageerror", (error) => errors.push(error.message))
  const { id, token } = await start(page)
  const headers = { Authorization: `Bearer ${token}` }
  const initial = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const old = initial.nodes[0].turns[0]
  expect(reads.some((url) => url.endsWith("?metadata=true"))).toBe(false)
  expect(reads.some((url) => url.endsWith("/turns"))).toBe(false)
  await page.getByRole("button", { name: "Attention mechanics", exact: true }).click()
  await expect(
    page.getByRole("heading", { name: "Attention mechanics", exact: true }),
  ).toBeVisible()
  await expect(page.locator(".conversation-panel:visible")).toHaveCount(2)
  await expect(page.getByRole("button", { name: /Regenerate answer/ })).toHaveCount(2)
  await page.getByRole("button", { name: 'Root: "How do transformers learn?"' }).click()
  await page.getByRole("button", { name: /Regenerate answer/ }).click()
  await expect(page.getByRole("button", { name: /Regenerate answer/ })).toBeVisible()
  const fresh = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  expect(fresh.nodes[0].turns).toHaveLength(1)
  expect(fresh.nodes[0].turns[0].id).not.toBe(old.id)
  expect(fresh.nodes[0].turns[0].revises_turn_id).toBe(old.id)
  expect(fresh.nodes[1].origin_turn_id).toBe(old.id)
  await expect(page.getByText("2 / 2", { exact: true })).toBeVisible()
  await page.getByRole("button", { name: "Previous answer version" }).click()
  await expect(page.getByText("1 / 2", { exact: true })).toBeVisible()
  await expect(page.getByRole("button", { name: "Previous answer version" })).toBeDisabled()
  await expect(page.getByText("Earlier version. Follow-ups use the latest answer.")).toBeVisible()
  await page.getByRole("button", { name: "Next answer version" }).click()
  await expect(page.getByText("2 / 2", { exact: true })).toBeVisible()
  const history = await (
    await request.get(`/api/explorations/${id}/nodes/${initial.exploration.root_node_id}/history`, {
      headers,
    })
  ).json()
  expect(history[0].response).toBe(old.response)
  await page.reload()
  await expect(page.getByRole("button", { name: /Regenerate answer/ })).toBeVisible()
  expect(reads.some((url) => url.endsWith("?metadata=true"))).toBe(true)
  expect(reads.some((url) => url.endsWith("/turns"))).toBe(true)
  for (const width of [1440, 768, 390]) {
    await page.setViewportSize({ width, height: 900 })
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await page.screenshot({ path: `tmp/e2e/workspace-${width}.png`, fullPage: true })
  }
  expect(errors).toEqual([])
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("real API: read-only shares load lazy panels without owner authority", async ({
  page,
  browser,
  request,
}) => {
  const { id, token } = await start(page, "Shared question")
  const headers = { Authorization: `Bearer ${token}` }
  const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const grant = await (
    await request.post(`/api/explorations/${id}/share`, {
      headers,
      data: { scope: "path", node_id: data.exploration.root_node_id },
    })
  ).json()
  const viewer = await browser.newContext({ baseURL: "http://127.0.0.1:3101" })
  try {
    const shared = await viewer.newPage()
    await shared.goto(`/e/${id}/${data.exploration.root_node_id}#share=${grant.share_token}`)
    await expect(shared.getByText("READ-ONLY CONVERSATION")).toBeVisible()
    await expect(shared.getByText("A useful explanation explores", { exact: false })).toBeVisible()
    await expect(shared.getByRole("button", { name: /Regenerate answer/ })).toHaveCount(0)
    await expect(shared.getByText("Owner access", { exact: true })).toHaveCount(0)
    const denied = await request.post(`/api/explorations/${id}/owner-token`, {
      headers: { "X-Share-Token": grant.share_token },
      data: { new_token: "a".repeat(64) },
    })
    expect(denied.status()).toBe(401)
  } finally {
    await viewer.close()
  }
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("real API: server owner rotation", async ({ page, request }) => {
  const { id, token } = await start(page, "Explain owner rotation")
  await expect(page.getByText("Owner access", { exact: true })).toHaveCount(0)
  const nextToken = "b".repeat(64)
  expect(
    (
      await request.post(`/api/explorations/${id}/owner-token`, {
        headers: { Authorization: `Bearer ${token}` },
        data: { new_token: nextToken },
      })
    ).status(),
  ).toBe(204)
  expect(
    (
      await request.get(`/api/explorations/${id}?metadata=true`, {
        headers: { Authorization: `Bearer ${token}` },
      })
    ).status(),
  ).toBe(404)
  expect(
    (
      await request.get(`/api/explorations/${id}?metadata=true`, {
        headers: { Authorization: `Bearer ${nextToken}` },
      })
    ).status(),
  ).toBe(200)
  await request.delete(`/api/explorations/${id}`, {
    headers: { Authorization: `Bearer ${nextToken}` },
  })
})

test("two API processes preserve live leases and share generation capacity; retries spend once", async ({
  request,
}) => {
  const created = await (
    await request.post("/api/explorations", { data: { topic: "Concurrency" } })
  ).json()
  const { exploration_id: id, root_node_id: root, write_token: token } = created
  const headers = { Authorization: `Bearer ${token}` }
  const key = crypto.randomUUID()
  const before = await (await fetch("http://127.0.0.1:3103/stats")).json()
  const live = await fetch(`http://127.0.0.1:3101/api/explorations/${id}/nodes/${root}/turns`, {
    method: "POST",
    headers: { ...headers, "Content-Type": "application/json", "Idempotency-Key": key },
    body: JSON.stringify({ prompt: "slow generation" }),
  })
  const reader = live.body!.getReader()
  const first = new TextDecoder().decode((await reader.read()).value)
  const attempt = JSON.parse(first.split("data: ")[1].split("\n")[0]).turn_id
  const second = spawn("target/debug/tumble-api", [], {
    env: {
      ...process.env,
      API_ADDR: "127.0.0.1:3102",
      OPENROUTER_API_KEY: "local-e2e-only",
      OPENROUTER_BASE_URL: "http://127.0.0.1:3103",
      KB_CONFIG_PATH: "tests/browser/fixtures/knowledge-platform.json",
      KB_SEARCH_BACKEND: "disabled",
      RETENTION_DAYS: "0",
      MAX_CONCURRENT_GENERATIONS: "1",
    },
    stdio: "ignore",
  })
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
    const row = await (
      await request.get(`/api/explorations/${id}/nodes/${root}/turns/${attempt}`, { headers })
    ).json()
    expect(row.status).toBe("running")
    const other = await (
      await request.post("/api/explorations", { data: { topic: "Other process" } })
    ).json()
    const full = await fetch(
      `http://127.0.0.1:3102/api/explorations/${other.exploration_id}/nodes/${other.root_node_id}/turns`,
      {
        method: "POST",
        headers: {
          Authorization: `Bearer ${other.write_token}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ prompt: "New generation" }),
      },
    )
    expect(full.status).toBe(429)
    await request.delete(`/api/explorations/${other.exploration_id}`, {
      headers: { Authorization: `Bearer ${other.write_token}` },
    })
    let rest = ""
    while (true) {
      const next = await reader.read()
      if (next.done) break
      rest += new TextDecoder().decode(next.value)
    }
    expect(rest).toContain("event: done")
    const replay = await request.post(`/api/explorations/${id}/nodes/${root}/turns`, {
      headers: { ...headers, "Idempotency-Key": key },
      data: { prompt: "slow generation" },
    })
    expect(await replay.text()).toContain("event: snapshot")
    const after = await (await fetch("http://127.0.0.1:3103/stats")).json()
    expect(after.calls - before.calls).toBe(1)
  } finally {
    second.kill("SIGINT")
    await request.delete(`/api/explorations/${id}`, { headers })
  }
})

test("selecting text across a concept island reads the visible label once", async ({
  page,
  request,
}) => {
  await page.setViewportSize({ width: 1280, height: 900 })
  const { id, token } = await start(page)
  const paragraph = page
    .locator(".assistant-copy p", { hasText: "A useful explanation explores" })
    .last()
  await expect(paragraph.getByRole("button", { name: "Attention mechanics" })).toBeVisible()
  const selected = await paragraph.evaluate((element) => {
    const range = document.createRange()
    range.selectNodeContents(element)
    const selection = window.getSelection()!
    selection.removeAllRanges()
    selection.addRange(range)
    return selection.toString().replace(/\s+/g, " ").trim()
  })
  expect(selected).toBe("A useful explanation explores Attention mechanics.")
  await page.screenshot({ path: "tmp/words/default-answer.png", fullPage: true })
  await request.delete(`/api/explorations/${id}`, { headers: { Authorization: `Bearer ${token}` } })
})

test("production CSP permits code, math and Mermaid with only Wasm compilation, no external scripts or JS eval", async ({
  page,
  request,
}) => {
  const violations: string[] = []
  await page.addInitScript(() => {
    ;(window as unknown as { policyViolations: string[] }).policyViolations = []
    document.addEventListener("securitypolicyviolation", (event) => {
      ;(window as unknown as { policyViolations: string[] }).policyViolations.push(
        `${event.violatedDirective}: ${event.blockedURI}`,
      )
    })
  })
  page.on("pageerror", (error) => violations.push(error.message))
  const { id, token } = await start(page, "render math and mermaid")
  await expect(page.locator('svg[data-markdown^="math"]').first()).toBeVisible()
  await expect(page.locator('[data-markdown="mermaid"] svg').last()).toBeVisible()
  await expect(page.locator('[data-markdown="code-block"] code')).toContainText('print("hello")')
  await expect
    .poll(async () =>
      page.locator('[data-markdown="code-block"] code span[style*="color:#"]').count(),
    )
    .toBeGreaterThan(0)
  await page.screenshot({ path: "tmp/words/math-mermaid-code.png", fullPage: true })
  expect(
    await page.evaluate(
      () => (window as unknown as { policyViolations: string[] }).policyViolations,
    ),
  ).toEqual([])
  expect(violations).toEqual([])
  await request.delete(`/api/explorations/${id}`, { headers: { Authorization: `Bearer ${token}` } })
})

test("stopping a live browser stream persists interruption and releases its lease", async ({
  page,
  request,
}) => {
  await page.goto("/")
  await page.getByLabel("What do you want to understand?").fill("slow generation")
  await page.getByRole("button", { name: /Start learning/ }).click()
  await expect(page.getByRole("button", { name: /Stop generating/ })).toBeVisible()
  const { id, token } = await owner(page)
  await page.getByRole("button", { name: /Stop generating/ }).click()
  const headers = { Authorization: `Bearer ${token}` }
  await expect
    .poll(async () => {
      const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
      return data.nodes[0].turns[0]?.status
    })
    .toBe("failed")
  await expect(page.getByRole("button", { name: /Retry/, exact: false })).toBeVisible()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("two owner tabs refresh new answers and branches without a reload", async ({
  page,
  context,
  request,
}) => {
  const { id, token } = await start(page, "Cross-tab question")
  const headers = { Authorization: `Bearer ${token}` }
  const url = page.url()
  const other = await context.newPage()
  await other.goto(url)
  await expect(other.getByRole("button", { name: /Regenerate answer/ })).toBeVisible()
  await page.bringToFront()
  await page
    .getByLabel('Ask a follow-up about "Cross-tab question"')
    .fill("A second question from another tab")
  await page.getByRole("button", { name: "Send follow-up" }).click()
  await expect(page.getByRole("button", { name: /Regenerate answer/ })).toHaveCount(2)
  await other.bringToFront()
  await expect(other.getByText("A second question from another tab", { exact: true })).toBeVisible()
  await expect(other.getByRole("button", { name: /Regenerate answer/ })).toHaveCount(2)
  await page.bringToFront()
  await page.getByRole("button", { name: "Attention mechanics", exact: true }).first().click()
  await expect(
    page.getByRole("heading", { name: "Attention mechanics", exact: true }),
  ).toBeVisible()
  await other.bringToFront()
  await expect(
    other.getByRole("button", { name: "Attention mechanics", exact: true }).first(),
  ).toBeVisible()
  await other.getByRole("button", { name: "Attention mechanics", exact: true }).first().click()
  await expect(
    other.getByRole("heading", { name: "Attention mechanics", exact: true }),
  ).toBeVisible()
  await other.close()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("uncertain regeneration keeps the previous saved answer visible", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Preserve my answer")
  await page.route("**/turns/*/revise", (route) => route.abort("failed"))
  await page.getByRole("button", { name: /Regenerate answer/ }).click()
  await expect(page.getByRole("button", { name: /Retry/ })).toBeVisible()
  await expect(page.getByRole("note")).toContainText("The replacement has not been confirmed yet.")
  await expect(page.getByText("A useful explanation explores", { exact: false })).toBeVisible()
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await page.screenshot({ path: `tmp/e2e/uncertain-revision-${width}.png`, fullPage: true })
  }
  await request.delete(`/api/explorations/${id}`, { headers: { Authorization: `Bearer ${token}` } })
})

test("SIGTERM cancels generation and bounds draining even with an unfinished HTTP body", async ({
  request,
}) => {
  const api = spawn("target/debug/tumble-api", [], {
    env: {
      ...process.env,
      API_ADDR: "127.0.0.1:3102",
      OPENROUTER_API_KEY: "local-e2e-only",
      OPENROUTER_BASE_URL: "http://127.0.0.1:3103",
      KB_CONFIG_PATH: "tests/browser/fixtures/knowledge-platform.json",
      KB_SEARCH_BACKEND: "disabled",
      RETENTION_DAYS: "0",
      SHUTDOWN_TIMEOUT_SECONDS: "1",
    },
    stdio: "ignore",
  })
  let socket: ReturnType<typeof connect> | undefined
  let id: string | undefined
  let token: string | undefined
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
    const created = await (
      await request.post("/api/explorations", { data: { topic: "Shutdown test" } })
    ).json()
    id = created.exploration_id
    token = created.write_token
    const live = await fetch(
      `http://127.0.0.1:3102/api/explorations/${id}/nodes/${created.root_node_id}/turns`,
      {
        method: "POST",
        headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
        body: JSON.stringify({ prompt: "slow generation" }),
      },
    )
    const reader = live.body!.getReader()
    const start = new TextDecoder().decode((await reader.read()).value)
    const turnId = JSON.parse(start.split("data: ")[1].split("\n")[0]).turn_id
    await new Promise<void>((resolve, reject) => {
      socket = connect(3102, "127.0.0.1", () => {
        socket!.write(
          "POST /api/explorations HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{",
          () => resolve(),
        )
      })
      socket.on("error", reject)
    })
    const started = Date.now()
    api.kill("SIGTERM")
    await expect.poll(() => api.exitCode, { timeout: 4000 }).toBe(0)
    expect(Date.now() - started).toBeLessThan(4000)
    const saved = await (
      await request.get(`/api/explorations/${id}/nodes/${created.root_node_id}/turns/${turnId}`, {
        headers: { Authorization: `Bearer ${token}` },
      })
    ).json()
    expect(saved.status).toBe("failed")
    expect(saved.error).toContain("shutdown")
    await reader.cancel()
  } finally {
    socket?.destroy()
    if (api.exitCode === null) api.kill("SIGKILL")
    if (id && token)
      await request.delete(`/api/explorations/${id}`, {
        headers: { Authorization: `Bearer ${token}` },
      })
  }
})

test("real API: KB picker confirms branch/conversation scope without regenerating saved answers", async ({
  page,
  request,
  browser,
}) => {
  const { id, token } = await start(page, "Choose a knowledge base")
  const headers = { Authorization: `Bearer ${token}` }
  const before = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = before.exploration.root_node_id
  const saved = before.nodes[0].turns[0]
  const kb = page.getByLabel("Change knowledge base")
  const share = page.getByLabel("Share read-only")
  await expect(kb.locator("svg")).toBeVisible()
  await expect(kb).toHaveAttribute("title", "Knowledge base: No additional sources")
  await expect(page.getByText("Hacker News KB", { exact: true })).toHaveCount(0)
  expect((await kb.boundingBox())!.x).toBeLessThan((await share.boundingBox())!.x)
  await kb.click()
  await page.getByRole("button", { name: "Knowledge base", exact: true }).click()
  await expect(page.getByRole("button", { name: /^Hacker News articles/ })).toBeDisabled()
  await expect(page.getByRole("button", { name: "Remove General knowledge" })).toHaveCount(0)
  for (const width of [1440, 768, 390]) {
    await page.setViewportSize({ width, height: 900 })
    const popup = await page.getByRole("region", { name: "Knowledge base settings" }).boundingBox()
    expect(popup!.x).toBeGreaterThanOrEqual(0)
    expect(popup!.x + popup!.width).toBeLessThanOrEqual(width)
    await page.screenshot({ path: `tmp/kb-picker/list-${width}.png`, fullPage: true })
  }
  await page.getByRole("button", { name: "Knowledge base", exact: true }).press("Escape")
  await expect(page.getByRole("button", { name: /^Apply to this branch/ })).toBeVisible()
  await expect(
    page.getByText(
      "Future answers and regenerations only. Saved answers and citations stay unchanged.",
    ),
  ).toBeVisible()
  await page.screenshot({ path: "tmp/kb-picker/scope-390.png", fullPage: true })
  await page.getByRole("button", { name: /^Apply to this branch/ }).click()
  await expect(
    page.getByText(
      'No additional sources will be used for future answers in "Choose a knowledge base". Saved answers are unchanged.',
    ),
  ).toBeVisible()
  const branch = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  expect(branch.nodes[0].knowledge_base).toBe("general")
  expect(branch.nodes[0].turns[0]).toEqual(saved)
  await kb.click()
  await page.getByRole("button", { name: /^Apply to entire conversation/ }).click()
  const toast = page.getByText(
    "No additional sources will be used for future answers throughout this conversation. Saved answers are unchanged.",
  )
  await expect(toast).toBeVisible()
  await expect(toast).toHaveCSS("position", "fixed")
  await expect(toast).toHaveCSS("pointer-events", "none")
  const toastBounds = (await toast.boundingBox())!
  expect(Math.abs(toastBounds.x + toastBounds.width / 2 - 390 / 2)).toBeLessThanOrEqual(1)
  await expect(page.getByLabel("Dismiss knowledge base notice")).toHaveCount(0)
  await page.screenshot({ path: "tmp/kb-picker/confirmation-toast-390.png", fullPage: true })
  await expect(toast).toHaveCount(0, { timeout: 7000 })
  const global = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  expect(global.nodes[0].knowledge_base).toBeNull()
  expect(global.nodes[0].turns[0]).toEqual(saved)
  await page.reload()
  await expect(page.getByLabel("Change knowledge base")).toHaveAttribute(
    "title",
    "Knowledge base: No additional sources",
  )
  const grant = await (
    await request.post(`/api/explorations/${id}/share`, { headers, data: { scope: "all" } })
  ).json()
  const readContext = await browser.newContext()
  const reader = await readContext.newPage()
  await reader.goto(`/e/${id}/${root}#share=${grant.share_token}`)
  await expect(reader.getByText("Shared conversation", { exact: true })).toBeVisible()
  await expect(reader.getByLabel("Change knowledge base")).toHaveCount(0)
  await readContext.close()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("homepage has a full-width KB above a chat composer with a send action", async ({ page }) => {
  await availableHackerNews(page)
  await page.goto("/")
  const box = page.locator(".prompt-card")
  await expect(box.locator("button")).toHaveCount(1)
  await expect(box.locator("select")).toHaveCount(0)
  await expect(page.getByText("Private by default", { exact: true })).toHaveCount(0)
  await expect(page.getByText("Explore any idea in an answer.", { exact: true })).toHaveCount(0)
  await expect(box.locator("textarea")).toHaveCount(1)
  const kbLabel = page.locator('label[for="knowledge-base"]')
  await expect(kbLabel).toBeVisible()
  await expect(
    page.getByText("Explore using the model’s general knowledge and any attached reference.", {
      exact: true,
    }),
  ).toHaveCount(0)
  await kbLabel.click()
  await expect(page.getByRole("button", { name: "Knowledge base", exact: true })).toBeFocused()
  for (const width of [1440, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 1000 })
    const bounds = (await box.boundingBox())!
    const labelBounds = (await kbLabel.boundingBox())!
    const selectBounds = (await page.locator(".kb-select-control").boundingBox())!
    expect(labelBounds.y + labelBounds.height).toBeLessThanOrEqual(selectBounds.y)
    expect(Math.abs(labelBounds.x - selectBounds.x)).toBeLessThanOrEqual(1)
    expect(selectBounds.y + selectBounds.height).toBeLessThan(bounds.y)
    expect(Math.abs(selectBounds.width - bounds.width)).toBeLessThanOrEqual(1)
    for (const control of [page.getByRole("button", { name: "Start learning", exact: true })]) {
      const controlBounds = (await control.boundingBox())!
      expect(controlBounds.y).toBeGreaterThan(bounds.y)
      expect(controlBounds.y + controlBounds.height).toBeLessThanOrEqual(bounds.y + bounds.height)
      expect(controlBounds.height).toBeGreaterThanOrEqual(44)
    }
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await page.screenshot({ path: `tmp/landing-controls/after-${width}.png`, fullPage: true })
  }
  // Clicking the label above already opened the list.
  await expect(page.getByRole("button", { name: "Knowledge base", exact: true })).toHaveAttribute(
    "aria-expanded",
    "true",
  )
  await page.getByRole("button", { name: /^Hacker News articles/ }).click()
  await expect(page.getByRole("button", { name: "Remove General knowledge" })).toHaveCount(0)
  await expect(page.getByRole("button", { name: "Remove Hacker News articles" })).toBeVisible()
  await page.getByRole("button", { name: "Knowledge base", exact: true }).press("Escape")
  await page.getByRole("button", { name: "About knowledge bases" }).click()
  await expect(page.getByRole("tooltip")).toContainText(
    "The model always uses its general knowledge",
  )
  await page.keyboard.press("Escape")
})

test("sending a chat prompt reveals the new message without moving the page or overriding manual reading", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Follow-up scrolling")
  const headers = { Authorization: `Bearer ${token}` }
  const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = data.exploration.root_node_id
  for (let index = 0; index < 6; index++) {
    const answer = await request.post(`/api/explorations/${id}/nodes/${root}/turns`, {
      headers,
      data: { prompt: `Earlier question ${index}` },
    })
    expect(answer.status()).toBe(200)
    expect(await answer.text()).toContain("event: done")
  }
  await page.reload()
  await expect(page.locator(".turn")).toHaveCount(7)
  const list = page.locator(".turns")
  const viewport = page.locator(".panel-viewport")
  await expect
    .poll(() => list.evaluate((element) => element.scrollHeight - element.clientHeight))
    .toBeGreaterThan(500)
  await page.emulateMedia({ reducedMotion: "reduce" })
  for (const [index, width] of [1440, 390].entries()) {
    await page.setViewportSize({ width, height: 900 })
    const composer = page.getByLabel('Ask a follow-up about "Follow-up scrolling"')
    await composer.fill("slow generation")
    await list.evaluate((element) => {
      element.scrollTop = 0
    })
    const pageTop = await page.evaluate(() => scrollY)
    const panelLeft = await viewport.evaluate((element) => element.scrollLeft)
    await composer.press("Enter")
    await expect(page.locator(".turn")).toHaveCount(8 + index)
    await expect
      .poll(() =>
        list.evaluate((element) => {
          const prompt = element.querySelector(".turn:last-child .user-message")!
          const message = prompt.getBoundingClientRect()
          const bounds = element.getBoundingClientRect()
          return message.top >= bounds.top - 1 && message.bottom <= bounds.bottom + 1
        }),
      )
      .toBe(true)
    expect(await list.evaluate((element) => element.scrollTop)).toBeGreaterThan(500)
    expect(await page.evaluate(() => scrollY)).toBe(pageTop)
    expect(await viewport.evaluate((element) => element.scrollLeft)).toBe(panelLeft)
    await page.screenshot({ path: `tmp/prompt-scroll/new-message-${width}.png`, fullPage: true })
    // Move away while upstream is still preparing the answer; later text must not pull us down.
    // Reader input (here a wheel event) releases the prompt from the top of the panel.
    await list.dispatchEvent("wheel", { deltaY: -500 })
    await list.evaluate((element) => {
      element.scrollTop = 0
    })
    await expect(page.getByRole("button", { name: /Regenerate answer/ })).toHaveCount(8 + index)
    expect(await list.evaluate((element) => element.scrollTop)).toBeLessThanOrEqual(1)
  }
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("answer actions use accessible compact icons with local copy feedback", async ({
  page,
  request,
  browser,
}) => {
  const { id, token } = await start(page, "Answer action icons")
  const headers = { Authorization: `Bearer ${token}` }
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"])
  for (const width of [1440, 768, 390]) {
    await page.setViewportSize({ width, height: 900 })
    for (const [name, icon] of [
      ["Copy answer", "copy"],
      ["Regenerate answer", "regenerate"],
      ["Edit prompt", "edit"],
    ]) {
      const action = page.getByRole("button", { name, exact: true })
      await expect(action).toHaveAttribute("title", name)
      await expect(action.locator(`svg[data-icon="${icon}"]`)).toBeVisible()
      expect(await action.innerText()).toBe("")
      const bounds = (await action.boundingBox())!
      expect(bounds.width).toBeGreaterThanOrEqual(32)
      expect(bounds.height).toBeGreaterThanOrEqual(32)
    }
    await page.screenshot({ path: `tmp/answer-actions/icons-${width}.png`, fullPage: true })
  }
  await page.getByRole("button", { name: "Copy answer", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "Copied", exact: true }).locator('svg[data-icon="check"]'),
  ).toBeVisible()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain(
    "A useful explanation",
  )
  await expect(page.getByRole("button", { name: "Copy answer", exact: true })).toBeVisible()
  await page.getByRole("button", { name: "Edit prompt", exact: true }).focus()
  await page.keyboard.press("Enter")
  await expect(page.getByRole("textbox", { name: "Edit user prompt" })).toHaveValue(
    "Answer action icons",
  )
  await page.getByRole("button", { name: "Cancel", exact: true }).click()
  const owner = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const share = await (
    await request.post(`/api/explorations/${id}/share`, { headers, data: { scope: "all" } })
  ).json()
  const touch = await browser.newContext({
    viewport: { width: 390, height: 900 },
    isMobile: true,
    hasTouch: true,
  })
  const reader = await touch.newPage()
  await reader.goto(`/e/${id}/${owner.exploration.root_node_id}#share=${share.share_token}`)
  const copy = reader.getByRole("button", { name: "Copy answer", exact: true })
  await expect(copy).toBeVisible()
  const touchTarget = (await copy.boundingBox())!
  expect(touchTarget.width).toBeGreaterThanOrEqual(44)
  expect(touchTarget.height).toBeGreaterThanOrEqual(44)
  await expect(reader.getByRole("button", { name: "Regenerate answer", exact: true })).toHaveCount(
    0,
  )
  await expect(reader.getByRole("button", { name: "Edit prompt", exact: true })).toHaveCount(0)
  await touch.close()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("editing a long answer reveals its prompt and provides compact Cancel and Send controls", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "long editing answer")
  const headers = { Authorization: `Bearer ${token}` }
  const exploration = async () => (await request.get(`/api/explorations/${id}`, { headers })).json()
  // Concept annotation finishes in the background after the answer; snapshot once it settles
  // so the unchanged-after-cancel comparison below only detects edits.
  await expect
    .poll(async () => (await exploration()).nodes[0].turns[0].concept_annotation_status)
    .not.toBe("pending")
  const before = await exploration()
  const list = page.locator(".turns")
  const viewport = page.locator(".panel-viewport")
  await expect(page.getByText("Paragraph 24:", { exact: false })).toBeVisible()
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await list.evaluate((element) => {
      element.scrollTop = element.scrollHeight
    })
    const bottom = await list.evaluate((element) => element.scrollTop)
    expect(bottom).toBeGreaterThan(500)
    const pageTop = await page.evaluate(() => scrollY)
    const left = await viewport.evaluate((element) => element.scrollLeft)
    await page.getByRole("button", { name: "Edit prompt", exact: true }).click()
    const editor = page.getByRole("textbox", { name: "Edit user prompt" })
    await expect(editor).toBeFocused()
    await expect(editor).toHaveValue("long editing answer")
    expect(await list.evaluate((element) => element.scrollTop)).toBeLessThan(bottom)
    const field = (await editor.boundingBox())!
    const bounds = (await list.boundingBox())!
    expect(field.y).toBeGreaterThanOrEqual(bounds.y)
    expect(field.y + field.height).toBeLessThanOrEqual(bounds.y + bounds.height)
    expect(await page.evaluate(() => scrollY)).toBe(pageTop)
    expect(await viewport.evaluate((element) => element.scrollLeft)).toBe(left)
    await expect(page.getByRole("button", { name: "Send edited prompt" })).toHaveText("Send")
    await expect(page.getByRole("button", { name: "Save & regenerate" })).toHaveCount(0)
    await editor.fill("An unsent local edit")
    await page.screenshot({ path: `tmp/prompt-edit/editor-${width}.png`, fullPage: true })
    if (width === 1440) await page.getByRole("button", { name: "Cancel", exact: true }).click()
    else await editor.press("Escape")
    await expect(page.getByRole("textbox", { name: "Edit user prompt" })).toHaveCount(0)
    await expect(page.locator(".user-prompt")).toHaveText("long editing answer")
  }
  const afterCancel = await exploration()
  expect(afterCancel.nodes[0].turns[0]).toEqual(before.nodes[0].turns[0])
  await page.getByRole("button", { name: "Edit prompt", exact: true }).click()
  const editor = page.getByRole("textbox", { name: "Edit user prompt" })
  await editor.fill("Send this edited question")
  await editor.press("Control+Enter")
  await expect(page.locator(".user-prompt")).toHaveText("Send this edited question")
  await expect(page.getByText("A useful explanation explores", { exact: false })).toBeVisible()
  await expect(page.getByText("2 / 2", { exact: true })).toBeVisible()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("regeneration clears immediately before API admission while keeping the old answer durable", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Immediate regeneration")
  const headers = { Authorization: `Bearer ${token}` }
  const initial = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  let resume!: () => void
  const gate = new Promise<void>((resolve) => {
    resume = resolve
  })
  await page.route("**/turns/*/revise", async (route) => {
    await gate
    await route.continue()
  })
  try {
    await page.getByRole("button", { name: "Regenerate answer", exact: true }).click()
    await expect(page.getByText("A useful explanation explores", { exact: false })).toHaveCount(0)
    await expect(page.getByRole("status", { name: "Preparing replacement answer" })).toHaveText(
      "Preparing new answer…",
    )
    await expect(page.getByRole("button", { name: "Copy answer", exact: true })).toHaveCount(0)
    const pending = await (await request.get(`/api/explorations/${id}`, { headers })).json()
    expect(pending.nodes[0].turns[0]).toEqual(initial.nodes[0].turns[0])
    await page.screenshot({ path: "tmp/prompt-edit/immediate-regeneration.png", fullPage: true })
  } finally {
    resume()
  }
  await expect(page.getByText("2 / 2", { exact: true })).toBeVisible()
  await expect(page.getByRole("button", { name: "Copy answer", exact: true })).toBeVisible()
  const fresh = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  expect(fresh.nodes[0].turns[0].id).not.toBe(initial.nodes[0].turns[0].id)
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("conversation map navigates saved branches without creating nodes or generating answers", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Map navigation")
  const headers = { Authorization: `Bearer ${token}` }
  const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = data.exploration.root_node_id
  const create = async (parent: string, concept: string) => {
    const response = await request.post(`/api/explorations/${id}/nodes`, {
      headers,
      data: { parent_id: parent, concept },
    })
    expect(response.status()).toBe(200)
    return response.json()
  }
  const first = await create(root, "Attention")
  await create(root, "Tokenization")
  const grandchild = await create(first.id, "Multi-head attention")
  await page.reload()
  await expect(page.getByRole("button", { name: "Regenerate answer", exact: true })).toBeVisible()
  const mutations: string[] = []
  page.on("request", (req) => {
    if (req.method() !== "GET") mutations.push(req.url())
  })
  const trigger = page.getByRole("button", { name: "Open conversation map" })
  const book = page.getByLabel("Change knowledge base")
  const share = page.getByLabel("Share read-only")
  expect((await book.boundingBox())!.x).toBeLessThan((await trigger.boundingBox())!.x)
  expect((await trigger.boundingBox())!.x).toBeLessThan((await share.boundingBox())!.x)
  await trigger.click()
  const map = page.getByRole("dialog", { name: "Conversation map" })
  await expect(map).toBeVisible()
  await expect(map.getByRole("link")).toHaveCount(4)
  await expect(
    map.getByRole("link", { name: 'Open "Map navigation", current topic', exact: true }),
  ).toBeFocused()
  await expect(map.getByText("Root", { exact: true })).toBeVisible()
  const geometry = await map.locator("[data-map-node]").evaluateAll((cards) =>
    cards.map((card) => ({
      id: card.getAttribute("data-map-node"),
      parent: card.getAttribute("data-map-parent"),
      y: card.getBoundingClientRect().y,
    })),
  )
  for (const card of geometry.filter((card) => card.parent)) {
    expect(card.y).toBeGreaterThan(geometry.find((parent) => parent.id === card.parent)!.y)
  }
  await map.getByRole("button", { name: "Collapse all", exact: true }).click()
  await expect(map.getByRole("link")).toHaveCount(1)
  await map.getByRole("button", { name: "Expand all", exact: true }).click()
  await expect(map.getByRole("link")).toHaveCount(4)
  await map.getByRole("button", { name: "Zoom out", exact: true }).click()
  await expect(map.getByRole("button", { name: "Reset map zoom" })).toHaveText("75%")
  await map.getByRole("button", { name: "Reset map zoom" }).click()
  await page.screenshot({ path: "tmp/conversation-map/flowchart.png", fullPage: true })

  await page.keyboard.press("Shift+Tab")
  await page.keyboard.press("Shift+Tab")
  expect(await map.evaluate((element) => element.contains(document.activeElement))).toBe(true)
  await page.keyboard.press("Escape")
  await expect(map).toHaveCount(0)
  await expect(trigger).toBeFocused()
  await trigger.click()
  await page
    .getByRole("dialog", { name: "Conversation map" })
    .getByRole("link", { name: 'Open "Multi-head attention"', exact: true })
    .click()
  await expect(page).toHaveURL(new RegExp(`/e/${id}/${grandchild.id}$`))
  await expect(
    page.getByRole("heading", { name: "Multi-head attention", exact: true }),
  ).toBeFocused()
  await expect(page.getByRole("dialog", { name: "Conversation map" })).toHaveCount(0)
  expect(mutations).toEqual([])
  await trigger.click()
  await expect(
    page.getByRole("link", { name: 'Open "Multi-head attention", current topic', exact: true }),
  ).toBeFocused()
  await page
    .getByRole("link", { name: 'Open "Multi-head attention", current topic', exact: true })
    .click()
  await expect(
    page.getByRole("heading", { name: "Multi-head attention", exact: true }),
  ).toBeFocused()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("conversation map contains wide, deep and long-title trees within the modal on every viewport", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "A map of saved topics")
  const headers = { Authorization: `Bearer ${token}` }
  const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = data.exploration.root_node_id
  let parent = root
  for (let depth = 1; depth <= 50; depth++) {
    const response = await request.post(`/api/explorations/${id}/nodes`, {
      headers,
      data: {
        parent_id: parent,
        concept: `Depth ${depth}: 多頭注意機構 ${"long-topic-".repeat(8)}`,
      },
    })
    expect(response.status()).toBe(200)
    parent = (await response.json()).id
  }
  for (let branch = 0; branch < 49; branch++) {
    expect(
      (
        await request.post(`/api/explorations/${id}/nodes`, {
          headers,
          data: { parent_id: root, concept: `Saved branch ${branch}: ${"unbreakable".repeat(8)}` },
        })
      ).status(),
    ).toBe(200)
  }
  await page.reload()
  const trigger = page.getByRole("button", { name: "Open conversation map" })
  const more = page.getByLabel("More conversation options")
  for (const width of [1440, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 900 })
    const pageTop = await page.evaluate(() => scrollY)
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(
      true,
    )
    // At 900px and below the map lives in the "⋯" menu.
    if (width <= 900) await more.click()
    await trigger.click()
    const map = page.getByRole("dialog", { name: "Conversation map" })
    await expect(map.getByRole("link")).toHaveCount(100)
    await expect(map.getByText("100 topics in this conversation")).toBeVisible()
    const scroll = map.getByRole("navigation", { name: "Conversation branches" })
    const overflow = await scroll.evaluate((element) => ({
      vertical: element.scrollHeight > element.clientHeight,
      horizontal: element.scrollWidth > element.clientWidth,
    }))
    expect(overflow.vertical).toBe(true)
    expect(overflow.horizontal).toBe(true)
    const bounds = (await map.boundingBox())!
    expect(bounds.x).toBeGreaterThanOrEqual(0)
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(width)
    expect(bounds.height).toBeLessThanOrEqual(868)
    expect(await page.evaluate(() => scrollY)).toBe(pageTop)
    await page.screenshot({ path: `tmp/conversation-map/tree-${width}.png`, fullPage: true })
    await scroll.evaluate((element) => {
      element.scrollTop = element.scrollHeight
      element.scrollLeft = element.scrollWidth
    })
    await expect(map.getByRole("button", { name: "Close conversation map" })).toBeInViewport()
    await page.keyboard.press("Escape")
    await expect(width <= 900 ? more : trigger).toBeFocused()
  }
  // The KB popover must still fit after adding another adjacent header action.
  await page.setViewportSize({ width: 390, height: 900 })
  await page.getByLabel("Change knowledge base").click()
  const picker = page.getByRole("region", { name: "Knowledge base settings" })
  const pickerBounds = (await picker.boundingBox())!
  expect(pickerBounds.x).toBeGreaterThanOrEqual(0)
  expect(pickerBounds.x + pickerBounds.width).toBeLessThanOrEqual(390)
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("path-shared conversation maps expose only the authorized lineage and retain share scope on navigation", async ({
  page,
  request,
  browser,
}) => {
  const { id, token } = await start(page, "Shared map root")
  const headers = { Authorization: `Bearer ${token}` }
  const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = data.exploration.root_node_id
  const create = async (parent_id: string, concept: string) =>
    (
      await request.post(`/api/explorations/${id}/nodes`, { headers, data: { parent_id, concept } })
    ).json()
  const allowed = await create(root, "Shared branch")
  const hidden = await create(root, "Hidden sibling")
  const descendant = await create(allowed.id, "Hidden descendant")
  const grant = await (
    await request.post(`/api/explorations/${id}/share`, {
      headers,
      data: { scope: "path", node_id: allowed.id },
    })
  ).json()
  const context = await browser.newContext({
    viewport: { width: 390, height: 900 },
    isMobile: true,
    hasTouch: true,
  })
  const reader = await context.newPage()
  const reads: string[] = []
  reader.on("request", (req) => {
    if (req.url().includes("/api/")) reads.push(req.url())
  })
  await reader.goto(`/e/${id}/${allowed.id}#share=${grant.share_token}`)
  await reader.getByLabel("More conversation options").click()
  await reader.getByRole("button", { name: "Open conversation map" }).click()
  const map = reader.getByRole("dialog", { name: "Conversation map" })
  await expect(map.getByRole("link")).toHaveCount(2)
  await expect(map.getByRole("link", { name: 'Open "Hidden sibling"', exact: true })).toHaveCount(0)
  await expect(
    map.getByRole("link", { name: 'Open "Hidden descendant"', exact: true }),
  ).toHaveCount(0)
  await expect(reader.getByLabel("Change knowledge base")).toHaveCount(0)
  await expect(reader.getByLabel("Share read-only")).toHaveCount(0)
  await reader.screenshot({ path: "tmp/conversation-map/shared-390.png", fullPage: true })
  const rootLink = map.getByRole("link", { name: 'Open "Shared map root"', exact: true })
  await expect(rootLink).toHaveAttribute("href", `/e/${id}/${root}#share=${grant.share_token}`)
  await rootLink.click()
  await expect(reader.getByRole("heading", { name: "Shared map root", exact: true })).toBeFocused()
  expect(reader.url()).toContain(`#share=${grant.share_token}`)
  expect(reads.some((url) => url.includes(hidden.id) || url.includes(descendant.id))).toBe(false)
  await context.close()
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("citation inspection reveals the saved passage and flags mismatched references", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Grounding transparency")
  const headers = { Authorization: `Bearer ${token}` }
  const snapshot = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const root = snapshot.exploration.root_node_id
  const source = {
    number: 1,
    hn_id: 42,
    title: "Security fix timing",
    article_url: "https://example.org/security",
    discussion_url: "https://news.ycombinator.com/item?id=42",
    excerpt: "Ubuntu package updates are measured from public disclosure.",
    score: 0.7,
  }
  // Saved-source UI fixture only; the real API/database remain unchanged.
  await page.route(`**/api/explorations/${id}/nodes/${root}/turns`, async (route) => {
    const response = await route.fetch()
    const turns = await response.json()
    turns[0] = {
      ...turns[0],
      response:
        "Ubuntu package updates are measured from public disclosure [1](https://example.org/security). Unsupported reference [2](https://example.org/other).",
      sources: [source],
      retrieval_status: "matched",
    }
    await route.fulfill({ response, json: turns })
  })
  await page.reload()
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 900 })
    const disclosure = page.locator(".answer-sources")
    await disclosure.evaluate((element) => {
      ;(element as HTMLDetailsElement).open = false
    })
    await page.getByRole("button", { name: "View excerpt for citation 1" }).click()
    const passage = page.getByRole("blockquote", { name: "Saved passage for citation 1" })
    await expect(passage).toBeFocused()
    await expect(passage).toHaveText(source.excerpt)
    await expect(passage).toBeInViewport()
    const unmatchedLink = page.getByRole("link", { name: "[2]" })
    await expect(unmatchedLink).toHaveClass(/citation-unmatched/)
    await expect(unmatchedLink).toHaveAttribute("href", "https://example.org/other")
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(
      true,
    )
    await page.screenshot({ path: `tmp/grounding/inspection-${width}.png`, fullPage: true })
  }
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("configured knowledge bases persist selection and fail closed when the local index is missing", async ({
  page,
  request,
}) => {
  const stop = await configuredKnowledgeApi(page)
  try {
    await page.goto("/")
    const input = page.getByRole("button", { name: "Knowledge base", exact: true })
    await input.click()
    await expect(page.getByRole("button", { name: /^General knowledge/ })).toHaveCount(0)
    await page.getByRole("button", { name: /^Hacker News articles/ }).click()
    await expect(page.getByRole("group", { name: "Available knowledge bases" })).toHaveCount(0)
    await expect(input).toHaveAttribute("aria-expanded", "false")
    for (const width of [1440, 768, 390, 320]) {
      await page.setViewportSize({ width, height: 900 })
      await expect(page.getByRole("button", { name: "Remove General knowledge" })).toHaveCount(0)
      await expect(page.getByRole("button", { name: "Remove Hacker News articles" })).toBeVisible()
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
      ).toBeTruthy()
      await page.screenshot({ path: `tmp/kb-multi/selected-${width}.png`, fullPage: true })
    }
    await page.getByRole("button", { name: "Remove Hacker News articles" }).click()
    await page.getByRole("button", { name: "Done selecting" }).click()
    await page.getByLabel("What do you want to understand?").fill("Multiple knowledge sources")
    await expect(page.getByRole("button", { name: /Start learning/ })).toBeEnabled()
    await input.click()
    await page.getByRole("button", { name: /^Hacker News articles/ }).click()
    await expect(page.getByRole("group", { name: "Available knowledge bases" })).toHaveCount(0)
    await page.getByRole("button", { name: /Start learning/ }).click()
    const title = "Knowledge base: Hacker News articles"
    await expect(page.getByLabel("Change knowledge base")).toHaveAttribute("title", title)
    await expect(
      page.getByText(
        "The knowledge base search index is offline. Try again later, or remove the knowledge base from this branch.",
      ),
    ).toBeVisible()
    const { id, token } = await owner(page)
    const headers = { Authorization: `Bearer ${token}` }
    const saved = await (await request.get(`/api/explorations/${id}`, { headers })).json()
    expect(saved.exploration.knowledge_base).toBe("hacker_news")
    expect(saved.nodes.flatMap((node: { turns: unknown[] }) => node.turns)).toHaveLength(0)
    // Missing index metadata fails before embeddings; do not manufacture a successful empty answer.
    await page.reload()
    await expect(page.getByLabel("Change knowledge base")).toHaveAttribute("title", title)
    await request.delete(`/api/explorations/${id}`, { headers })
  } finally {
    await stop()
  }
})

test("KB boundary stays full-width and Help explains caveats on demand", async ({
  page,
  request,
}) => {
  await availableHackerNews(page)
  await page.goto("/")
  const input = page.getByRole("button", { name: "Knowledge base", exact: true })
  await input.click()
  for (const withBoth of [false, true]) {
    if (withBoth) {
      await page.getByRole("button", { name: /^Hacker News articles/ }).click()
      await expect(input).toHaveAttribute("aria-expanded", "false")
      await expect(page.getByRole("group", { name: "Available knowledge bases" })).toHaveCount(0)
      await page.getByRole("button", { name: "Remove Hacker News articles" }).click()
    }
    const control = page.locator(".kb-select-control")
    const dropdown = page.getByRole("group", { name: "Available knowledge bases" })
    const a = (await control.boundingBox())!
    const b = (await dropdown.boundingBox())!
    expect(Math.abs(a.x - b.x)).toBeLessThanOrEqual(1)
    expect(Math.abs(a.width - b.width)).toBeLessThanOrEqual(2)
    expect(b.y).toBeLessThanOrEqual(a.y + a.height)
    await expect(control).toHaveCSS("outline-color", "rgb(39, 99, 68)")
    await expect(input).toHaveCSS("outline-style", "none")
  }
  await page.getByRole("button", { name: "Help", exact: true }).click()
  const help = page.getByRole("dialog", { name: "Help & things to know" })
  await expect(help.getByText(/A citation is not a fact-check/)).toBeVisible()
  for (const width of [1440, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 900 })
    const bounds = (await help.boundingBox())!
    expect(bounds.x).toBeGreaterThanOrEqual(0)
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(width)
  }
  await page.keyboard.press("Escape")
  await expect(page.getByRole("button", { name: "Help", exact: true })).toBeFocused()
  const { id, token } = await start(page, "Help in the workspace")
  await page.setViewportSize({ width: 320, height: 900 })
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
  ).toBeTruthy()
  await page.getByLabel("More conversation options").click()
  await page.getByRole("button", { name: "Help", exact: true }).click()
  await expect(help).toBeVisible()
  await page.getByRole("button", { name: "Close help" }).click()
  await expect(page.getByLabel("More conversation options")).toBeFocused()
  await request.delete(`/api/explorations/${id}`, { headers: { Authorization: `Bearer ${token}` } })
})

test("latency feedback distinguishes preparation from provider waiting without blocking Stop", async ({
  page,
  request,
}) => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  await page.route("**/nodes/*/turns", async (route) => {
    if (route.request().method() === "POST") await gate
    await route.continue()
  })
  await page.goto("/")
  await page.getByLabel("What do you want to understand?").fill("slow generation")
  await page.getByRole("button", { name: "Start learning", exact: true }).click()
  await expect(page.getByRole("status").filter({ hasText: "Preparing this answer…" })).toBeVisible()
  const access = await owner(page)
  release()
  await expect(page.getByRole("status").filter({ hasText: "Generating answer…" })).toBeVisible()
  await expect(page.getByRole("button", { name: "Stop generating", exact: false })).toBeEnabled()
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(
      true,
    )
    await page.screenshot({ path: `tmp/conversation-latency/waiting-${width}.png`, fullPage: true })
  }
  await page.getByRole("button", { name: "Stop generating", exact: false }).click()
  await expect
    .poll(
      async () =>
        (
          await (
            await request.get(`/api/explorations/${access.id}`, {
              headers: { Authorization: `Bearer ${access.token}` },
            })
          ).json()
        ).nodes[0].turns[0].status,
    )
    .toBe("failed")
  await request.delete(`/api/explorations/${access.id}`, {
    headers: { Authorization: `Bearer ${access.token}` },
  })
})

test("owner usage report captures trailing provider counts without exposing a shared report", async ({
  page,
  request,
}) => {
  const { id, token } = await start(page, "Accounting fixture")
  const headers = { Authorization: `Bearer ${token}` }
  await expect
    .poll(
      async () =>
        (await (await request.get(`/api/explorations/${id}/usage`, { headers })).json()).totals
          .reported_usage_calls,
    )
    .toBe(1)
  const report = await (await request.get(`/api/explorations/${id}/usage`, { headers })).json()
  expect(report.totals.known_input_tokens).toBe(128)
  expect(report.totals.known_output_tokens).toBe(32)
  expect(report.totals.priced_calls).toBe(0)
  expect(report.costs_incomplete).toBe(true)
  const current = await (await request.get(`/api/explorations/${id}`, { headers })).json()
  const grant = await (
    await request.post(`/api/explorations/${id}/share`, { headers, data: { scope: "all" } })
  ).json()
  expect(
    (
      await request.get(`/api/explorations/${id}/usage`, {
        headers: { "X-Share-Token": grant.share_token },
      })
    ).status(),
  ).toBe(401)
  const turn = current.nodes[0].turns[0]
  const scoped = await (
    await request.get(`/api/explorations/${id}/usage?turn_id=${turn.id}`, { headers })
  ).json()
  expect(scoped.totals.calls).toBe(1)
  await request.delete(`/api/explorations/${id}`, { headers })
})

test("operator monitoring is separate from owners and shares and makes no paid-model requests", async ({
  request,
}) => {
  const before = await (await fetch("http://127.0.0.1:3103/stats")).json()
  expect((await request.get("/api/monitoring")).status()).toBe(401)
  expect(
    (await request.get("/api/monitoring", { headers: { Authorization: "Bearer owner" } })).status(),
  ).toBe(401)
  expect(
    (
      await request.get("/api/monitoring", { headers: { "X-Share-Token": "share-token" } })
    ).status(),
  ).toBe(401)
  const response = await request.get("/api/monitoring", {
    headers: { Authorization: "Bearer monitoring-fixture-not-a-production-key" },
  })
  expect([200, 503]).toContain(response.status())
  const report = await response.json()
  expect(report.dependencies.database.state).toBe("ok")
  expect(report.dependencies.answer_provider.state).toBe("ok")
  expect(report.dependencies.knowledge_search.state).toBe("disabled")
  expect(report.dependencies.knowledge_search.code).toBe("knowledge_search_unconfigured")
  expect(report.signals.per_process).toBe(true)
  expect(JSON.stringify(report)).not.toContain("monitoring-fixture-not-a-production-key")
  expect(JSON.stringify(report)).not.toContain("local-e2e-only")
  const after = await (await fetch("http://127.0.0.1:3103/stats")).json()
  expect(after.calls).toBe(before.calls)
})
