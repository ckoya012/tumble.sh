import { test, expect } from "@playwright/test"

test("learning search batches authorized reads and jumps to the exact saved exchange", async ({
  page,
}) => {
  const exp = "search-fixture"
  const date = new Date().toISOString()
  const turn = {
    id: "target-turn",
    node_id: "branch",
    prompt: "Why is memory bandwidth important?",
    response: "Memory bandwidth limits how quickly data reaches the GPU.",
    status: "completed",
    error: null,
    created_at: date,
    completed_at: date,
  }
  await page.addInitScript(() => {
    localStorage.setItem(
      "tumble:recent",
      JSON.stringify([
        {
          explorationId: "search-fixture",
          nodeId: "branch",
          title: "GPU learning",
          updatedAt: new Date().toISOString(),
        },
      ]),
    )
    localStorage.setItem("tumble:write:search-fixture", "fixture-owner")
  })
  const posts: string[] = []
  await page.route("**/api/explorations/search-fixture**", (route) => {
    const request = route.request(),
      path = new URL(request.url()).pathname
    if (request.method() === "POST") {
      posts.push(path)
      expect(path).toBe(`/api/explorations/${exp}/search`)
      expect(request.headers().authorization).toBe("Bearer fixture-owner")
      expect(request.postDataJSON().query).toBe("memory bandwidth")
      return route.fulfill({
        json: {
          items: [
            {
              exploration_id: exp,
              exploration_title: "GPU learning",
              node_id: "branch",
              node_title: "Memory bandwidth",
              turn_id: turn.id,
              kind: "exchange",
              excerpt: [
                { text: "Data is limited by ", matched: false },
                { text: "memory bandwidth", matched: true },
              ],
            },
          ],
          next_cursor: null,
        },
      })
    }
    return route.fulfill({
      json: path.endsWith("/turns")
        ? [turn]
        : {
            exploration: {
              id: exp,
              title: "GPU learning",
              root_node_id: "branch",
              created_at: date,
            },
            can_write: true,
            nodes: [
              {
                id: "branch",
                exploration_id: exp,
                parent_id: null,
                title: "Memory bandwidth",
                depth: 0,
                created_at: date,
                turns_loaded: false,
                turns: [],
                turn_count: 1,
              },
            ],
          },
    })
  })
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto("/")
    if (width <= 900) await page.getByRole("button", { name: "Open saved explorations" }).click()
    await page.getByRole("button", { name: "Search explorations" }).click()
    const search = page.getByRole("dialog", { name: "Search explorations" })
    await expect(search).toBeVisible()
    await search.getByRole("searchbox").fill("memory bandwidth")
    const result = search.getByRole("link", { name: /Memory bandwidth/ })
    await expect(result.locator("mark")).toHaveText("memory bandwidth")
    await expect(result).toHaveAttribute("href", `/e/${exp}/branch#turn=target-turn`)
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await result.click()
    await expect(page).toHaveURL(/#turn=target-turn$/)
    const answer = page.getByRole("region", { name: "Saved answer 1" })
    await expect(answer).toBeFocused()
    await expect(answer).toHaveAttribute("data-search-target", "true")
    expect(posts.every((path) => path.endsWith("/search"))).toBeTruthy()
  }
})
