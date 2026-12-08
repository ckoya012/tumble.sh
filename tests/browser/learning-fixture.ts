import { test as base, expect, type Page } from "@playwright/test"

// Exercise the real composer/API once per test. Fixture teardown runs before its
// request dependency is disposed and has Playwright's separate teardown budget.
export const test = base.extend<{ learningPage: Page }>({
  learningPage: async ({ page, request }, use) => {
    await page.goto("/")
    await page.getByLabel("What do you want to understand?").fill("Explain connected concepts")
    await page.getByRole("button", { name: "Start learning", exact: true }).click()
    await expect(
      page.getByRole("button", { name: "Regenerate answer", exact: false }),
    ).toBeVisible()
    const exploration = await page.evaluate(() => {
      const [, , id, rootNodeId] = location.pathname.split("/")
      const token = localStorage.getItem(`tumble:write:${id}`)
      if (!id || !rootNodeId || !token) throw new Error("Missing test exploration ownership")
      return { id, rootNodeId, token }
    })
    try {
      await use(page)
    } finally {
      const response = await request.delete(`/api/explorations/${exploration.id}`, {
        headers: { Authorization: `Bearer ${exploration.token}` },
      })
      expect(response.ok(), "Delete the disposable test exploration").toBe(true)
    }
  },
})

export { expect }
