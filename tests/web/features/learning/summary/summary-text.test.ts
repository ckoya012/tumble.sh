import { expect, it } from "vitest"
import { summaryItemText } from "../../../../../apps/web/src/features/learning/summary/summary-text"

it("removes matching trailing source annotations and preserves the explanation", () => {
  expect(summaryItemText("Explanation. [Sources 5, 6]", [5, 6])).toBe("Explanation.")
  expect(summaryItemText("Explanation.\n[Sources: 6, 5] ", [5, 6])).toBe("Explanation.")
  expect(summaryItemText("Explanation. [Source 5]", [5])).toBe("Explanation.")
})

it("preserves mismatched references, substantive brackets and non-trailing content", () => {
  for (const text of [
    "Explanation. [Sources 5, 7]",
    "[Sources 5, 6] are discussed below.",
    "The interval is [5, 6].",
    "Explanation.",
  ]) {
    expect(summaryItemText(text, [5, 6])).toBe(text)
  }
})
