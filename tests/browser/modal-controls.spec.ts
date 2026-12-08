import type { Locator, Page } from "@playwright/test"
import { test, expect } from "./learning-fixture"

async function stickyClose(dialog: Locator, label: string) {
  const close = dialog.getByRole("button", { name: label, exact: true })
  await expect(close).toBeVisible()
  await expect(close.locator("svg")).toHaveAttribute("aria-hidden", "true")
  expect(await close.textContent()).toBe("")
  const before = (await close.boundingBox())!
  expect(before.width).toBeGreaterThanOrEqual(44)
  expect(before.height).toBeGreaterThanOrEqual(44)
  await dialog.evaluate((element) => {
    element.scrollTop = element.scrollHeight
  })
  const after = (await close.boundingBox())!
  expect(Math.abs(before.y - after.y)).toBeLessThanOrEqual(1)
  expect(
    await close.evaluate((element) => {
      const box = element.getBoundingClientRect()
      return (
        document
          .elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)
          ?.closest("button") === element
      )
    }),
  ).toBe(true)
}

async function closeLongLearningDialog(page: Page, label: "Quiz" | "Sketchboard") {
  const trigger = page.getByRole("button", { name: label, exact: true })
  await trigger.click()
  const dialog = page.getByRole("dialog")
  if (label === "Quiz") {
    await expect(dialog.getByRole("button", { name: "Start quiz" })).toBeVisible()
  } else {
    await expect(dialog.getByRole("textbox", { name: "Interpretation", exact: true })).toBeEnabled()
  }
  await dialog.locator(".learning-dialog-body").evaluate((element) => {
    const filler = document.createElement("div")
    filler.style.height = "1200px"
    filler.textContent = "Long-content positioning fixture"
    element.append(filler)
  })
  await stickyClose(dialog, "Close learning activity")
  await dialog.getByRole("button", { name: "Close learning activity" }).click()
  await expect(trigger).toBeFocused()
}

// These layout checks need the wide workspace rather than its compact panel mode.
test.use({ viewport: { width: 1440, height: 900 } })

test("help keeps its icon-only close control available while scrolling on desktop and phone", async ({
  page,
}) => {
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 420 })
    await page.goto("/")
    await page.getByRole("button", { name: "Help", exact: true }).click()
    const dialog = page.getByRole("dialog", { name: "Help & things to know" })
    await stickyClose(dialog, "Close help")
    await dialog.getByRole("button", { name: "Close help" }).click()
    await expect(page.getByRole("button", { name: "Help", exact: true })).toBeFocused()
  }
})

test("quiz dialogs keep the same close control above long content", async ({
  learningPage: page,
}) => {
  await page.setViewportSize({ width: 1440, height: 500 })
  await closeLongLearningDialog(page, "Quiz")
})

test("quiz start action changes color on hover", async ({ learningPage: page }) => {
  await page.getByRole("button", { name: "Quiz", exact: true }).click()
  const dialog = page.getByRole("dialog")
  const primary = dialog.getByRole("button", { name: "Start quiz" })
  await expect(primary).toBeEnabled()
  const initial = await primary.evaluate((element) => getComputedStyle(element).backgroundColor)
  await primary.hover()
  expect(await primary.evaluate((element) => getComputedStyle(element).backgroundColor)).not.toBe(
    initial,
  )
  await expect(primary).toHaveCSS("background-color", "rgb(55, 65, 57)")
  await dialog.getByRole("button", { name: "Close learning activity" }).click()
})

// Split paused feature checks from Quiz so supported MVP coverage still runs.
test.describe.skip("Sketchboard — paused for MVP", () => {
  test("keeps the same close control above long content", async ({ learningPage: page }) => {
    await page.setViewportSize({ width: 1440, height: 500 })
    await closeLongLearningDialog(page, "Sketchboard")
  })

  test("changes enabled actions on hover but not disabled actions", async ({
    learningPage: page,
  }) => {
    await page.getByRole("button", { name: "Sketchboard", exact: true }).click()
    const dialog = page.getByRole("dialog")
    const save = dialog.getByRole("button", { name: "Save sketchboard" })
    const interpretation = dialog.getByRole("textbox", { name: "Interpretation", exact: true })
    await expect(interpretation).toBeEnabled()
    await expect(save).toBeDisabled()
    const disabled = await save.evaluate((element) => getComputedStyle(element).backgroundColor)
    await save.hover()
    expect(await save.evaluate((element) => getComputedStyle(element).backgroundColor)).toBe(
      disabled,
    )
    await interpretation.fill("A connects to B.")
    await dialog.getByRole("heading", { name: "Exploration sketchboard" }).hover()
    const secondary = await save.evaluate((element) => getComputedStyle(element).backgroundColor)
    await save.hover()
    expect(await save.evaluate((element) => getComputedStyle(element).backgroundColor)).not.toBe(
      secondary,
    )
    page.once("dialog", (confirmation) => confirmation.accept())
    await dialog.getByRole("button", { name: "Close learning activity" }).click()
  })
})
