import { afterEach, expect, it } from "vitest"
import {
  beginTurnTiming,
  rekeyTurnTiming,
  turnTiming,
} from "../../../../apps/web/src/shared/lib/latency"

afterEach(() => sessionStorage.clear())
it("does nothing without opt-in and emits only static stages, numeric timing and local operation metadata", () => {
  const events: unknown[] = []
  const listener = (event: Event) => events.push((event as CustomEvent).detail)
  window.addEventListener("tumble:latency", listener)
  try {
    beginTurnTiming("sensitive-id-disabled", false)
    turnTiming("sensitive-id-disabled", "done")
    expect(events).toHaveLength(0)
    sessionStorage.setItem("tumble:latency", "1")
    beginTurnTiming("sensitive-temporary-id", true)
    rekeyTurnTiming("sensitive-temporary-id", "sensitive-saved-id")
    turnTiming("sensitive-saved-id", "sse_start")
    turnTiming("sensitive-saved-id", "first_content")
    turnTiming("sensitive-saved-id", "first_content")
    turnTiming("sensitive-saved-id", "first_render_opportunity")
    turnTiming("sensitive-saved-id", "done")
    expect(events).toHaveLength(5)
    for (const detail of events)
      expect(detail).toMatchObject({
        operation: expect.any(Number),
        elapsed_ms: expect.any(Number),
        action: "revision",
        stage: expect.any(String),
      })
    expect(JSON.stringify(events)).not.toContain("sensitive")
  } finally {
    window.removeEventListener("tumble:latency", listener)
  }
})
