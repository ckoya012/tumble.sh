import { expect, it, vi } from "vitest"
import type { SketchStroke } from "../../../../../apps/web/src/shared/lib/api"
import {
  paintSketch,
  paintStroke,
  redoSketch,
  sketchPoint,
  undoSketch,
} from "../../../../../apps/web/src/features/learning/sketchboard/sketch-drawing"
const pen: SketchStroke = {
  tool: "pen",
  color: "#202722",
  points: [
    [0.1, 0.2],
    [0.3, 0.4],
  ],
}
const eraser: SketchStroke = { ...pen, tool: "eraser" }
it("normalizes, clamps and rounds pointer coordinates independently of screen size", () => {
  expect(sketchPoint(200, 150, { left: 100, top: 100, width: 200, height: 100 })).toEqual([
    0.5, 0.5,
  ])
  expect(sketchPoint(-10, 500, { left: 0, top: 0, width: 200, height: 100 })).toEqual([0, 1])
})
it("undoes erasing as a stroke and resets redo when a new stroke is appended", () => {
  const undone = undoSketch([pen, eraser], [])
  expect(undone.strokes).toEqual([pen])
  expect(undone.redo).toEqual([eraser])
  expect(redoSketch(undone.strokes, undone.redo)).toEqual({ strokes: [pen, eraser], redo: [] })
  expect(undoSketch([], [])).toEqual({ strokes: [], redo: [] })
})
it("uses transparent compositing for erasure, not a white pen", () => {
  const operations: string[] = []
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    stroke: vi.fn(),
    clearRect: vi.fn(),
    set globalCompositeOperation(value: string) {
      operations.push(value)
    },
  } as unknown as CanvasRenderingContext2D
  paintSketch(ctx, [pen, eraser])
  expect(operations).toEqual(["source-over", "destination-out"])
  expect(ctx.clearRect).toHaveBeenCalledWith(0, 0, 1000, 700)
  expect(ctx.lineTo).toHaveBeenCalledWith(300, 280)
})
it("renders a single pen tap as a visible dot", () => {
  const ctx = {
    save: vi.fn(),
    restore: vi.fn(),
    beginPath: vi.fn(),
    arc: vi.fn(),
    fill: vi.fn(),
    lineWidth: 0,
  } as unknown as CanvasRenderingContext2D
  paintStroke(ctx, { ...pen, points: [[0.5, 0.5]] })
  expect(ctx.arc).toHaveBeenCalledWith(500, 350, 1.5, 0, Math.PI * 2)
  expect(ctx.fill).toHaveBeenCalledOnce()
})
