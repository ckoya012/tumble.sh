import { test, expect } from "@playwright/test"

test("mobile chrome keeps branding, actions and branch navigation compact without losing drafts", async ({
  page,
}) => {
  const date = new Date().toISOString()
  const titles = ["GPU architecture", "Memory bandwidth", "Cache hierarchy"]
  const nodes = titles.map((title, index) => ({
    id: `node-${index}`,
    exploration_id: "mobile-fixture",
    parent_id: index ? `node-${index - 1}` : null,
    title,
    depth: index,
    created_at: date,
    turns_loaded: true,
    turns: [
      {
        id: `turn-${index}`,
        node_id: `node-${index}`,
        prompt: title,
        response: `Explanation of ${title}.`,
        status: "completed",
        error: null,
        created_at: date,
        completed_at: date,
      },
    ],
  }))
  await page.addInitScript(() =>
    localStorage.setItem("tumble:write:mobile-fixture", "fixture-owner"),
  )
  await page.route("**/api/**", (route) => {
    expect(route.request().method()).toBe("GET")
    const path = new URL(route.request().url()).pathname
    return route.fulfill({
      json:
        path.endsWith("/shares") || path.endsWith("/history")
          ? []
          : path.endsWith("/turns")
            ? nodes.find((node) => path.includes(node.id))!.turns
            : {
                exploration: {
                  id: "mobile-fixture",
                  title: titles[0],
                  root_node_id: "node-0",
                  created_at: date,
                },
                nodes,
                can_write: true,
              },
    })
  })
  for (const width of [768, 390, 320]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto("/e/mobile-fixture/node-2")
    const header = page.locator(".workspace-header")
    await expect(page.locator(".mobile-learning-brand img")).toHaveCount(0)
    await expect(page.locator(".sidebar-mobile-trigger svg")).toBeVisible()
    await expect(page.getByRole("button", { name: "Open saved explorations" })).toBeVisible()
    await expect(page.locator(".conversation-panel:visible")).toHaveCount(1)
    await expect(page.getByRole("heading", { name: "Cache hierarchy", exact: true })).toBeVisible()
    await expect(header.locator(".workspace-title")).toHaveText("Cache hierarchy")
    await expect(page.getByText("DEPTH / 02")).toBeHidden()
    await expect(header.getByRole("button", { name: "Open conversation map" })).toBeHidden()
    const previous = page.getByRole("button", { name: "Previous panel" })
    const bounds = await previous.boundingBox()
    const headerBounds = await header.boundingBox()
    expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(
      headerBounds!.y + headerBounds!.height + 1,
    )
    await expect(page.getByRole("button", { name: "Next panel" })).toHaveCount(0)
    const draft = page.getByRole("textbox", { name: 'Ask a follow-up about "Cache hierarchy"' })
    await draft.fill("Keep this question")
    const more = page.getByLabel("More conversation options")
    await more.click()
    await page.getByRole("button", { name: "Help", exact: true }).click()
    await expect(page.getByRole("dialog", { name: "Help & things to know" })).toBeVisible()
    await page.keyboard.press("Escape")
    await expect(more).toBeFocused()
    await more.click()
    await expect(page.getByRole("button", { name: "Open conversation map" })).toBeVisible()
    await expect(page.getByRole("button", { name: "Open conversation map" })).toHaveText("Map")
    await more.click()
    await expect(draft).toHaveValue("Keep this question")
    await previous.click()
    await expect(page).toHaveURL(/node-1$/)
    await expect(page.locator(".conversation-panel:visible")).toHaveCount(1)
    await page.getByRole("button", { name: "Next panel" }).click()
    await expect(page).toHaveURL(/node-2$/)
    await page.getByRole("button", { name: "Open saved explorations" }).click()
    await expect(page.getByRole("dialog", { name: "Saved explorations" })).toBeVisible()
    await page.keyboard.press("Escape")
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
    await page.screenshot({ path: `tmp/e2e/mobile-navigation-${width}.png`, fullPage: true })
  }
  await page.setViewportSize({ width: 1440, height: 900 })
  await expect(page.locator(".conversation-panel:visible")).toHaveCount(2)
  await expect(page.getByLabel("More conversation options")).toHaveCount(0)
})

test("conversation panels adapt to available desktop width without losing drafts", async ({
  page,
}) => {
  const date = "2026-01-01T00:00:00Z"
  const nodes = ["Language models", "Gradient descent"].map((title, index) => ({
    id: `width-node-${index}`,
    exploration_id: "width-fixture",
    parent_id: index ? "width-node-0" : null,
    title,
    depth: index,
    created_at: date,
    turns_loaded: true,
    turns: [
      {
        id: `width-turn-${index}`,
        node_id: `width-node-${index}`,
        prompt: title,
        response: `Explanation of ${title}.`,
        status: "completed",
        error: null,
        created_at: date,
        completed_at: date,
      },
    ],
  }))
  await page.addInitScript(() => {
    localStorage.clear()
    localStorage.setItem("tumble:write:width-fixture", "fixture-owner")
  })
  await page.route("**/api/**", (route) => {
    expect(route.request().method()).toBe("GET")
    const path = new URL(route.request().url()).pathname
    return route.fulfill({
      json:
        path.endsWith("/shares") || path.endsWith("/history")
          ? []
          : path.endsWith("/turns")
            ? nodes.find((node) => path.includes(node.id))!.turns
            : {
                exploration: {
                  id: "width-fixture",
                  title: nodes[0].title,
                  root_node_id: nodes[0].id,
                  created_at: date,
                },
                nodes,
                can_write: true,
              },
    })
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto("/e/width-fixture/width-node-1")
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  const panels = page.locator(".conversation-panel:visible")
  await expect(panels).toHaveCount(2)
  const parentDraft = page.getByRole("textbox", { name: 'Ask a follow-up about "Language models"' })
  const activeDraft = page.getByRole("textbox", {
    name: 'Ask a follow-up about "Gradient descent"',
  })
  await parentDraft.fill("Keep the parent draft")
  await activeDraft.fill("Keep the active draft")
  await page.setViewportSize({ width: 1100, height: 900 })
  await expect(panels).toHaveCount(1)
  await expect(activeDraft).toBeVisible()
  await expect(activeDraft).toHaveValue("Keep the active draft")
  await expect(parentDraft).toBeHidden()
  await page.getByRole("button", { name: "Collapse sidebar" }).click()
  await expect(panels).toHaveCount(2)
  await expect(parentDraft).toHaveValue("Keep the parent draft")
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  await expect(panels).toHaveCount(1)
  await page.getByRole("button", { name: "Previous panel" }).click()
  await expect(page).toHaveURL(/width-node-0$/)
  await page.getByRole("button", { name: "Next panel" }).click()
  await expect(page).toHaveURL(/width-node-1$/)
  await page.setViewportSize({ width: 390, height: 900 })
  await expect(panels).toHaveCount(1)
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBeTruthy()
})
