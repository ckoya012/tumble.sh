import { test, expect } from "@playwright/test"

// Retain the browser workflow without requiring a hidden MVP entry point.
test.skip(true, "Sketchboard is paused for MVP.")

test("private sketchboard draws, reverses erasure, persists and fits mobile", async ({
  page,
  request,
  browser,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto("/")
  await page.getByLabel("What do you want to understand?").fill("Explain connected concepts")
  await page.getByRole("button", { name: /Start learning/ }).click()
  await expect(page.getByRole("button", { name: /Regenerate answer/ })).toBeVisible()
  const { id, token } = await page.evaluate(() => {
    const id = location.pathname.split("/")[2]
    return { id, token: localStorage.getItem(`tumble:write:${id}`)! }
  })
  const headers = { Authorization: `Bearer ${token}` }
  try {
    await page.getByRole("button", { name: "Sketchboard", exact: true }).click()
    const dialog = page.getByRole("dialog", { name: "Exploration sketchboard" })
    const canvas = dialog.locator("canvas")
    await expect(dialog.getByRole("button", { name: "Pen", exact: true })).toBeEnabled()
    const interpretation = dialog.getByRole("textbox", { name: "Interpretation", exact: true })
    const canvasBox = (await canvas.boundingBox())!,
      interpretationBox = (await interpretation.boundingBox())!
    expect(
      Math.abs(canvasBox.y + canvasBox.height - interpretationBox.y - interpretationBox.height),
    ).toBeLessThanOrEqual(2)
    const saveBox = (await dialog.getByRole("button", { name: "Save sketchboard" }).boundingBox())!
    const checkBox = (await dialog
      .getByRole("button", { name: "Check understanding" })
      .boundingBox())!
    expect(Math.abs(saveBox.y - checkBox.y)).toBeLessThanOrEqual(2)
    await expect(
      dialog.getByRole("checkbox", { name: /I reviewed this interpretation/ }),
    ).toHaveCount(0)
    const bounds = (await canvas.boundingBox())!
    const cx = bounds.x + bounds.width / 2,
      cy = bounds.y + bounds.height / 2
    await page.mouse.move(bounds.x + bounds.width * 0.2, cy)
    await page.mouse.down()
    await page.mouse.move(bounds.x + bounds.width * 0.8, cy, { steps: 20 })
    await page.mouse.up()
    const centerAlpha = () =>
      canvas.evaluate((element) => {
        const canvas = element as HTMLCanvasElement
        return canvas
          .getContext("2d")!
          .getImageData(Math.floor(canvas.width / 2), Math.floor(canvas.height / 2), 1, 1).data[3]
      })
    await expect.poll(centerAlpha).toBeGreaterThan(0)
    await dialog.getByRole("button", { name: "Eraser", exact: true }).click()
    await page.mouse.move(cx, cy - bounds.height * 0.15)
    await page.mouse.down()
    await page.mouse.move(cx, cy + bounds.height * 0.15, { steps: 15 })
    await page.mouse.up()
    await expect.poll(centerAlpha).toBe(0)
    await dialog.getByRole("button", { name: "Undo", exact: true }).click()
    await expect.poll(centerAlpha).toBeGreaterThan(0)
    await dialog.getByRole("button", { name: "Redo", exact: true }).click()
    await expect.poll(centerAlpha).toBe(0)
    await dialog
      .getByRole("textbox", { name: "Interpretation", exact: true })
      .fill("A connects to B.")
    await dialog.getByRole("button", { name: "Save sketchboard" }).click()
    await expect(dialog.getByText("Saved", { exact: true })).toBeVisible()
    const saved = await (
      await request.get(`/api/explorations/${id}/sketchboard`, { headers })
    ).json()
    expect(saved.document.strokes).toHaveLength(2)
    expect(saved.document.strokes[1].tool).toBe("eraser")
    await dialog.getByRole("button", { name: "Close learning activity" }).click()
    await page.setViewportSize({ width: 390, height: 844 })
    await page.getByLabel("More conversation options").click()
    await page.getByRole("button", { name: "Sketchboard", exact: true }).click()
    await expect(dialog.locator("textarea")).toHaveValue("A connects to B.")
    expect(await dialog.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(
      true,
    )
    await page.screenshot({ path: "tmp/e2e/sketchboard-mobile.png", fullPage: true })
    await dialog.getByRole("button", { name: "Close learning activity" }).click()
    await expect(page.getByLabel("More conversation options")).toBeFocused()
    const data = await (await request.get(`/api/explorations/${id}`, { headers })).json()
    const grant = await (
      await request.post(`/api/explorations/${id}/share`, { headers, data: { scope: "all" } })
    ).json()
    const viewer = await browser.newContext({ baseURL: "http://127.0.0.1:3101" })
    try {
      const shared = await viewer.newPage()
      await shared.goto(`/e/${id}/${data.exploration.root_node_id}#share=${grant.share_token}`)
      await expect(shared.getByText("READ-ONLY CONVERSATION")).toBeVisible()
      await expect(shared.getByRole("button", { name: "Sketchboard", exact: true })).toHaveCount(0)
      expect(
        (
          await request.get(`/api/explorations/${id}/sketchboard`, {
            headers: { "X-Share-Token": grant.share_token },
          })
        ).status(),
      ).toBe(401)
    } finally {
      await viewer.close()
    }
  } finally {
    await request.delete(`/api/explorations/${id}`, { headers })
  }
})
