import { describe, expect, it } from "vitest"
import {
  sectionBranchPaths,
  topicBranchSlot,
  type DiagramRect,
} from "../../../../apps/web/src/features/roadmaps/roadmap-diagram-layout"

function box(left: number, top: number, width: number, height: number): DiagramRect {
  return {
    left,
    right: left + width,
    top,
    bottom: top + height,
    cx: left + width / 2,
    cy: top + height / 2,
  }
}

describe("Orderly roadmap branches", () => {
  it("keeps the center column reserved for the parent and preserves topic order", () => {
    expect(Array.from({ length: 5 }, (_, index) => topicBranchSlot(index, 5))).toEqual([
      { column: 1, row: 1 },
      { column: 1, row: 2 },
      { column: 1, row: 3 },
      { column: 3, row: 1 },
      { column: 3, row: 2 },
    ])
    expect(topicBranchSlot(0, 1)).toEqual({ column: 1, row: 1 })
  })

  it("uses one shared trunk per side and meets the inner card edges", () => {
    const source = box(350, 100, 200, 100)
    const leaves = [box(50, 0, 240, 80), box(50, 220, 240, 80), box(610, 100, 240, 100)]
    expect(sectionBranchPaths(source, leaves)).toEqual([
      "M350,150 H320",
      "M320,40 V260",
      "M320,40 H290",
      "M320,260 H290",
      "M550,150 H580",
      "M580,150 H610",
    ])
  })

  it("adapts trunks to wrapped or expanded content without entering a topic column", () => {
    const source = box(350, 140, 200, 180)
    const leaves = [box(50, 0, 240, 180), box(50, 240, 240, 240)]
    expect(sectionBranchPaths(source, leaves)).toEqual([
      "M350,230 H320",
      "M320,90 V360",
      "M320,90 H290",
      "M320,360 H290",
    ])
    expect(sectionBranchPaths(source, [])).toEqual([])
  })
})
