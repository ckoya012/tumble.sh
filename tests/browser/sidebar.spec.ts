import { test, expect } from "@playwright/test"

test("saved-chat sidebar: responsive drawer, filtering, focus and private-history isolation", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem(
      "tumble:recent",
      JSON.stringify([
        {
          explorationId: "gpu",
          nodeId: "saved-branch",
          title: "NVIDIA GPU architecture",
          updatedAt: new Date().toISOString(),
        },
        {
          explorationId: "models",
          nodeId: "root",
          title: "Language models",
          updatedAt: new Date().toISOString(),
        },
      ]),
    )
  })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto("/")
  await page.getByRole("button", { name: "Expand sidebar" }).click()
  const navigation = page.getByRole("navigation", { name: "Saved explorations" })
  await expect(
    navigation.getByRole("link", { name: 'Open "NVIDIA GPU architecture"' }),
  ).toHaveAttribute("href", "/e/gpu/saved-branch")
  await page.getByRole("button", { name: "Collapse sidebar" }).click()
  await expect(page.getByRole("button", { name: "Expand sidebar" })).toBeFocused()
  await page.reload()
  await expect(page.getByRole("button", { name: "Expand sidebar" })).toBeVisible()
  for (const width of [768, 390]) {
    await page.setViewportSize({ width, height: 900 })
    const trigger = page.getByRole("button", { name: "Open saved explorations" })
    await trigger.click()
    const drawer = page.getByRole("dialog", { name: "Saved explorations" })
    await expect(drawer).toBeVisible()
    await drawer.getByRole("button", { name: "Search explorations" }).click()
    const fullSearch = page.getByRole("dialog", { name: "Search explorations" })
    await expect(fullSearch).toBeVisible()
    await expect(fullSearch.getByPlaceholder("Search explorations")).toBeFocused()
    await page.keyboard.press("Escape")
    await expect(drawer).not.toBeVisible()
    await expect(trigger).toBeFocused()
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1),
    ).toBeTruthy()
  }
  // No real capability or provider calls are needed to test shared-route isolation.
  await page.route("**/api/explorations/shared**", (route) =>
    route.fulfill({ status: 404, json: { error: "Not found" } }),
  )
  await page.goto("/e/shared/root#share=fixture-read-only")
  await page.getByRole("button", { name: "Open saved explorations" }).click()
  const drawer = page.getByRole("dialog", { name: "Saved explorations" })
  await expect(drawer.getByRole("link")).toHaveCount(0)
  await expect(drawer).toContainText(
    "Shared conversation. Return home to access your saved explorations.",
  )
})

test("drawer motion preserves native close semantics and respects reduced motion", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 900 })
  await page.goto("/")
  const trigger = page.getByRole("button", { name: "Open saved explorations" })
  const drawer = page.locator(".learning-drawer")
  await trigger.click()
  await expect(drawer).toHaveAttribute("open", "")
  await expect(drawer).toHaveCSS("transition-duration", "0.24s, 0.2s, 0.24s, 0.24s")
  await page.getByRole("button", { name: "Close saved explorations" }).click()
  await expect(drawer).not.toHaveAttribute("open")
  await expect(trigger).toBeFocused()
  await expect(drawer).not.toBeVisible()
  // Reopen after exit and dismiss by keyboard: native focus recovery stays immediate.
  await trigger.click()
  await page.keyboard.press("Escape")
  await expect(drawer).not.toHaveAttribute("open")
  await expect(drawer).toHaveCSS("transition-duration", "0s")
  await page.emulateMedia({ reducedMotion: "reduce" })
  await trigger.click()
  // The shared reduced-motion reset uses an effectively instant 0.01ms duration.
  await expect(drawer).toHaveCSS("transition-duration", "1e-05s")
  await expect(drawer).toHaveCSS("transform", "none")
  await page.getByRole("button", { name: "Close saved explorations" }).click()
  await expect(drawer).not.toBeVisible()
})
