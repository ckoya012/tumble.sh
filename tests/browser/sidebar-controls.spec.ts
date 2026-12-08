import { availableHackerNews } from "./knowledge-fixture"
import { test, expect } from "@playwright/test"

test("desktop sidebar drag and keyboard resize persist, protect delete buttons and avoid duplicate branding", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.addInitScript(() => {
    localStorage.setItem(
      "tumble:recent",
      JSON.stringify(
        Array.from({ length: 60 }, (_, i) => ({
          explorationId: `saved-${i}`,
          nodeId: "root",
          title: `A long saved question ${i}: ${"learning ".repeat(10)}`,
          updatedAt: new Date().toISOString(),
        })),
      ),
    )
  })
  await page.goto("/")
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  const sidebar = page.getByRole("complementary", { name: "Learning navigation" })
  const handle = page.getByRole("separator", { name: "Resize sidebar" })
  await expect(handle).toHaveAttribute("aria-valuenow", "300")
  await expect(page.getByRole("button", { name: "Tumble home" })).toHaveCount(1)
  // Expansion clips the resize edge until its reveal animation finishes.
  await sidebar.evaluate(async (element) => {
    await Promise.all(element.getAnimations().map((animation) => animation.finished))
  })
  const bounds = (await handle.boundingBox())!
  await page.mouse.move(bounds.x + bounds.width / 2, 400)
  await page.mouse.down()
  await page.mouse.move(420, 400, { steps: 10 })
  await page.mouse.up()
  await expect(handle).toHaveAttribute("aria-valuenow", "420")
  expect((await sidebar.boundingBox())!.width).toBe(420)
  await page.reload()
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  await expect(handle).toHaveAttribute("aria-valuenow", "420")
  await handle.focus()
  await page.keyboard.press("ArrowLeft")
  await expect(handle).toHaveAttribute("aria-valuenow", "404")
  const start = (await handle.boundingBox())!
  await page.mouse.move(start.x + 4, 400)
  await page.mouse.down()
  await page.mouse.move(470, 400)
  await page.keyboard.press("Escape")
  await page.mouse.up()
  await expect(handle).toHaveAttribute("aria-valuenow", "404")
  const history = sidebar.getByRole("navigation", { name: "Saved explorations" })
  expect(
    await history.evaluate((element) => element.scrollHeight > element.clientHeight),
  ).toBeTruthy()
  const remove = history.getByRole("button", { name: /^Remove saved link:/ }).last()
  await remove.scrollIntoViewIfNeeded()
  expect(
    await remove.evaluate((element) => {
      const box = element.getBoundingClientRect()
      return (
        document
          .elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)
          ?.closest("button") === element
      )
    }),
  ).toBeTruthy()
  await remove.click()
  await expect(page.getByRole("dialog", { name: "Remove saved link?" })).toBeVisible()
  await page.getByRole("button", { name: "Cancel", exact: true }).click()
  await page.getByRole("button", { name: "Collapse sidebar" }).click()
  await expect(sidebar.getByRole("button", { name: "Tumble home" })).toBeVisible()
  const logoBounds = (await sidebar.locator(".sidebar-compact-brand").boundingBox())!
  const toggleBounds = (await page.getByRole("button", { name: "Expand sidebar" }).boundingBox())!
  expect(logoBounds.y + logoBounds.height).toBeLessThanOrEqual(toggleBounds.y)
  await expect(page.locator(".landing-header .brand")).toHaveCount(0)
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  await expect(page.locator(".landing-header .brand")).toHaveCount(0)
  await page.screenshot({ path: "tmp/e2e/sidebar-resized.png", fullPage: true })
})

test("homepage keeps compact desktop spacing with either sidebar state and keeps branding exclusively in navigation", async ({
  page,
}) => {
  // Each page load starts collapsed; exercise the expanded layout before collapsing again.
  for (const width of [1440, 1024]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto("/")
    await page.getByRole("button", { name: "Expand sidebar" }).click()
    const header = page.locator(".landing-header")
    const layout = page.locator(".landing")
    const heading = page.getByRole("heading", { name: "Follow your curiosity." })
    await expect(header).toHaveCSS("min-height", "56px")
    await expect(layout).toHaveCSS("padding-top", "24px")
    await expect(page.locator(".landing-header .brand")).toHaveCount(0)
    expect((await heading.boundingBox())!.y).toBeLessThanOrEqual(90)
    await page.getByRole("button", { name: "Collapse sidebar" }).click()
    await expect(page.locator(".landing-header .brand")).toHaveCount(0)
    await expect(header).toHaveCSS("min-height", "56px")
    await expect(layout).toHaveCSS("padding-top", "24px")
    expect((await heading.boundingBox())!.y).toBeLessThanOrEqual(90)
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
  }
  await page.setViewportSize({ width: 390, height: 900 })
  await expect(page.locator(".landing-header .brand")).toHaveCount(0)
  await expect(page.locator(".landing")).toHaveCSS("padding-top", "16px")
  await expect(page.locator(".hero")).toHaveCSS("padding-top", "0px")
  await expect(page.getByRole("button", { name: "Open saved explorations" })).toBeVisible()
})

test("source info works on phone and source selection closes only after the last choice", async ({
  page,
}) => {
  await availableHackerNews(page)
  await page.setViewportSize({ width: 390, height: 900 })
  await page.goto("/")
  await expect(page.locator(".landing-header .brand")).toHaveCount(0)
  await expect(page.getByRole("separator")).toHaveCount(0)
  await page.getByRole("button", { name: "About knowledge bases" }).click()
  const tooltip = page.getByRole("tooltip")
  await expect(tooltip).toContainText("The model always uses its general knowledge")
  const bounds = (await tooltip.boundingBox())!
  expect(bounds.x).toBeGreaterThanOrEqual(0)
  expect(bounds.x + bounds.width).toBeLessThanOrEqual(390)
  await page.keyboard.press("Escape")
  await expect(tooltip).not.toBeVisible()
  const input = page.getByRole("button", { name: "Knowledge base", exact: true })
  await input.click()
  await expect(page.getByRole("button", { name: /^General knowledge/ })).toHaveCount(0)
  await expect(input).toHaveAttribute("aria-expanded", "true")
  await page.getByRole("button", { name: /^Hacker News articles/ }).click()
  await expect(input).toHaveAttribute("aria-expanded", "false")
  await expect(input).toBeFocused()
  await expect(page.getByRole("group", { name: "Available knowledge bases" })).toHaveCount(0)
  await page.screenshot({ path: "tmp/e2e/kb-info-phone.png", fullPage: true })
})

test("sidebar rail offers stable home, expand, new exploration and unified search controls", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto("/")
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  const sidebar = page.getByRole("complementary", { name: "Learning navigation" })
  const brand = (await sidebar.getByRole("button", { name: "Tumble home" }).boundingBox())!
  const collapse = (await sidebar.getByRole("button", { name: "Collapse sidebar" }).boundingBox())!
  expect(
    Math.abs(brand.y + brand.height / 2 - collapse.y - collapse.height / 2),
  ).toBeLessThanOrEqual(1)
  await sidebar.getByRole("button", { name: "Collapse sidebar" }).click()
  await expect(sidebar.getByRole("button", { name: "Tumble home" })).toBeVisible()
  await expect(sidebar.getByRole("button", { name: "Expand sidebar" })).toBeVisible()
  const start = sidebar.getByRole("button", { name: "New exploration", exact: true })
  await expect(start).toHaveAttribute("title", "New exploration")
  const expandBounds = (await sidebar
    .getByRole("button", { name: "Expand sidebar" })
    .boundingBox())!
  const startBounds = (await start.boundingBox())!
  expect(startBounds.height).toBeGreaterThanOrEqual(44)
  expect(startBounds.y - expandBounds.y - expandBounds.height).toBe(10)
  await start.focus()
  await page.keyboard.press("Enter")
  await expect(page.getByLabel("What do you want to understand?")).toBeFocused()
  const search = sidebar.getByRole("button", { name: "Search explorations", exact: true })
  await expect(search).toHaveAttribute("title", "Search explorations")
  await search.click()
  await expect(page.getByRole("dialog", { name: "Search explorations" })).toBeVisible()
  await expect(page.getByPlaceholder("Search explorations")).toBeFocused()
})

test("sidebar actions share typography and spacing while the search input stays 16px", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto("/")
  const sidebar = page.getByRole("complementary", { name: "Learning navigation" })
  const start = sidebar.getByRole("button", { name: "New exploration", exact: true })
  const search = sidebar.getByRole("button", { name: "Search explorations", exact: true })
  const expected = await start.evaluate((element) => {
    const style = getComputedStyle(element)
    return {
      family: style.fontFamily,
      size: style.fontSize,
      weight: style.fontWeight,
      height: style.lineHeight,
      padding: style.padding,
      gap: style.gap,
    }
  })
  await expect(search).toHaveCSS("font-family", expected.family)
  await expect(search).toHaveCSS("font-size", expected.size)
  await expect(search).toHaveCSS("font-weight", expected.weight)
  await expect(search).toHaveCSS("line-height", expected.height)
  await expect(search).toHaveCSS("padding", expected.padding)
  await expect(search).toHaveCSS("gap", expected.gap)
  await search.click()
  const input = page.getByRole("dialog", { name: "Search explorations" }).getByRole("searchbox")
  await expect(input).toHaveCSS("font-family", expected.family)
  await expect(input).toHaveCSS("font-size", "16px")
  expect(
    await input.evaluate((element) => getComputedStyle(element, "::placeholder").fontFamily),
  ).toBe(expected.family)
})

test("saved-exploration feedback is bottom-centered on desktop and inside the phone drawer", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem(
      "tumble:recent",
      JSON.stringify([
        {
          explorationId: "local-link",
          nodeId: "root",
          title: "Saved link",
          updatedAt: new Date().toISOString(),
        },
      ]),
    ),
  )
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 900 })
    await page.goto("/")
    if (width <= 900) await page.getByRole("button", { name: "Open saved explorations" }).click()
    else await page.getByRole("button", { name: "Expand sidebar" }).click()
    await page.getByRole("button", { name: 'Remove saved link: "Saved link"' }).click()
    await page.getByRole("button", { name: "Remove link", exact: true }).click()
    const toast = page.locator(".saved-chat-toast")
    await expect(toast).toBeVisible()
    await expect(toast).toHaveCSS("position", "fixed")
    await expect(toast).toHaveCSS("pointer-events", "none")
    const box = (await toast.boundingBox())!
    expect(Math.abs(box.x + box.width / 2 - width / 2)).toBeLessThanOrEqual(1)
    expect(box.y + box.height).toBeLessThanOrEqual(900 - 24)
  }
})
