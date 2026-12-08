import { test, expect } from "@playwright/test"

const shared = "2026-11-12T12:00:00Z"
const suggestions = [
  { hn_id: 1, title: "NVIDIA GPU architecture", published_at: "2026-11-11T12:00:00Z" },
  { hn_id: 2, title: "What ocean microbes teach us about cooperation", published_at: null },
  {
    hn_id: 3,
    title: "Building reliable databases with a simpler storage engine",
    published_at: null,
  },
].map((item) => ({
  ...item,
  question: [
    "Why does memory bandwidth matter for GPU performance?",
    "Why does cooperation evolve in living organisms?",
    "How do databases keep data consistent during a crash?",
  ][item.hn_id - 1],
  article_url: `https://example.com/articles/${item.hn_id}`,
  discussion_url: `https://news.ycombinator.com/item?id=${item.hn_id}`,
  shared_at: shared,
}))

test("homepage article discovery leaves the draft independent and requires explicit submission", async ({
  page,
}) => {
  const posts: { url: string; body: unknown }[] = []
  await page.route("**/api/article-suggestions", (route) =>
    route.fulfill({ json: { status: "ready", items: suggestions } }),
  )
  await page.route("**/api/explorations", (route) => {
    expect(route.request().method()).toBe("POST")
    posts.push({ url: route.request().url(), body: route.request().postDataJSON() })
    return route.fulfill({
      json: {
        exploration_id: "suggestion-fixture",
        root_node_id: "suggestion-root",
        write_token: "fixture-owner",
        bootstrap: {
          exploration: {
            id: "suggestion-fixture",
            title: suggestions[0].question,
            root_node_id: "suggestion-root",
            knowledge_base: "general",
            created_at: shared,
          },
          can_write: true,
          nodes: [
            {
              id: "suggestion-root",
              exploration_id: "suggestion-fixture",
              parent_id: null,
              title: suggestions[0].question,
              depth: 0,
              knowledge_base: "general",
              created_at: shared,
              turns_loaded: true,
              turns: [],
            },
          ],
        },
      },
    })
  })
  let answerAttempts = 0
  await page.route(
    "**/api/explorations/suggestion-fixture/nodes/suggestion-root/turns",
    (route) => {
      expect(route.request().method()).toBe("POST")
      answerAttempts++
      return route.fulfill({
        contentType: "text/event-stream",
        body:
          'event: start\ndata: {"turn_id":"suggestion-turn","knowledge_base":"general","sources":[],"retrieval_status":"not_requested"}\n\n' +
          'event: text\ndata: {"text":"A fixture answer, not a live provider response."}\n\n' +
          'event: done\ndata: {"turn_id":"suggestion-turn","concept_annotation_status":"not_requested"}\n\n',
      })
    },
  )
  for (const width of [1440, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 1000 })
    await page.goto("/")
    await expect(
      page.getByRole("region", { name: "Recent Articles" }).getByRole("link"),
    ).toHaveCount(3)
    await expect(
      page.getByPlaceholder("For example, how does a battery store energy?"),
    ).toBeEnabled()
    await expect(page.getByRole("heading", { name: "Questions to Try" })).toHaveCount(0)
    await expect(page.getByRole("heading", { name: "Recent questions" })).toHaveCount(0)
    const article = page.getByRole("link", {
      name: "NVIDIA GPU architecture (opens in a new tab)",
      exact: true,
    })
    await expect(article).toHaveAttribute("href", suggestions[0].article_url)
    await expect(article).toHaveAttribute("target", "_blank")
    await expect(article).toHaveCSS("text-decoration-line", "underline")
    if (width <= 768) {
      const articles = await page.getByRole("region", { name: "Recent Articles" }).boundingBox()
      const roadmaps = await page
        .getByRole("region", { name: "Explore learning roadmaps", exact: true })
        .boundingBox()
      expect(articles).not.toBeNull()
      expect(roadmaps).not.toBeNull()
      expect(roadmaps!.y).toBeGreaterThanOrEqual(articles!.y + articles!.height)
      expect(roadmaps!.x).toBeCloseTo(articles!.x, 0)
      expect(roadmaps!.width).toBeCloseTo(articles!.width, 0)
    }
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await page.screenshot({ path: `tmp/e2e/discovery-${width}.png`, fullPage: true })
    expect(posts).toHaveLength(0)
  }
  await page.getByLabel("What do you want to understand?").fill(suggestions[0].question)
  await expect(page.getByRole("button", { name: suggestions[0].question })).toHaveCount(0)
  const prompt = page.getByLabel("What do you want to understand?")
  await expect(prompt).toHaveValue(suggestions[0].question)
  await expect(prompt).toBeFocused()
  expect(posts).toHaveLength(0)
  expect(answerAttempts).toBe(0)
  await expect(page).toHaveURL(/\/$/)
  await page.getByRole("button", { name: "Start learning" }).click()
  await expect(page).toHaveURL(/\/e\/suggestion-fixture\/suggestion-root$/)
  expect(posts).toHaveLength(1)
  expect(posts[0].body).toEqual({ topic: suggestions[0].question })
  await expect(page.getByText("A fixture answer, not a live provider response.")).toBeVisible()
  expect(answerAttempts).toBe(1)
})

test("discovery failure and empty states leave the question composer usable", async ({
  page,
  request,
}) => {
  const disabled = await request.get("/api/article-suggestions")
  expect(disabled.status()).toBe(200)
  expect(await disabled.json()).toEqual({ status: "disabled", items: [] })
  expect(disabled.headers()["cache-control"]).toBe("no-store")
  for (const state of ["ready", "unavailable"]) {
    await page.route("**/api/article-suggestions", (route) =>
      route.fulfill({ json: { status: state, items: [] } }),
    )
    await page.goto("/")
    await expect(
      page.getByText(
        state === "ready" ? /No saved articles available yet/ : /Unavailable right now/,
      ),
    ).toBeVisible()
    const prompt = page.getByLabel("What do you want to understand?")
    await prompt.fill("Why do organisms cooperate?")
    await expect(page.getByRole("button", { name: "Start learning" })).toBeEnabled()
    await expect(page.getByRole("heading", { name: "Questions to Try" })).toHaveCount(0)
    await expect(
      page.getByRole("heading", { name: "Continue exploring", exact: true }),
    ).toHaveCount(0)
    await page.unroute("**/api/article-suggestions")
  }
})

test("homepage resumes real saved history below the composer and above learning paths", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem(
      "tumble:recent",
      JSON.stringify([
        {
          explorationId: "saved-session",
          nodeId: "saved-node",
          title: "Why do leaves change color?",
          updatedAt: "2026-11-12T12:00:00Z",
        },
      ]),
    ),
  )
  await page.route("**/api/article-suggestions", (route) =>
    route.fulfill({ json: { status: "ready", items: suggestions } }),
  )
  for (const width of [1440, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 1000 })
    await page.goto("/")
    const history = page.getByRole("region", { name: "Continue exploring" })
    const resume = history.getByRole("link", { name: "Why do leaves change color?", exact: true })
    await expect(resume).toHaveAttribute("href", "/e/saved-session/saved-node")
    const sections = [
      page.getByRole("button", { name: "Start learning" }),
      page.getByRole("region", { name: "Recent Articles" }),
      history,
      page.getByRole("region", { name: "Explore learning roadmaps", exact: true }),
    ]
    let bottom = 0
    for (const section of sections) {
      const bounds = await section.boundingBox()
      expect(bounds).not.toBeNull()
      expect(bounds!.y).toBeGreaterThanOrEqual(bottom)
      bottom = bounds!.y + bounds!.height
    }
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
  }
})
