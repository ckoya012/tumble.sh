import type { SketchStroke } from "../../../shared/lib/api"

export const SKETCH_COLORS = [
  { name: "Ink", value: "#202722" },
  { name: "Forest", value: "#276344" },
  { name: "Blue", value: "#315da8" },
  { name: "Red", value: "#a34141" },
  { name: "Purple", value: "#82549b" },
] as const
export const SKETCH_WIDTH = 1000
export const SKETCH_HEIGHT = 700
export const MAX_STROKES = 300
export const MAX_POINTS = 30000
export const MAX_STROKE_POINTS = 2000
export function sketchPoint(
  x: number,
  y: number,
  rect: Pick<DOMRect, "left" | "top" | "width" | "height">,
): [number, number] {
  const clamp = (n: number) => Math.round(Math.max(0, Math.min(1, n)) * 10000) / 10000
  return [
    clamp((x - rect.left) / Math.max(1, rect.width)),
    clamp((y - rect.top) / Math.max(1, rect.height)),
  ]
}
export function paintStroke(ctx: CanvasRenderingContext2D, stroke: SketchStroke) {
  if (!stroke.points.length) return
  ctx.save()
  ctx.globalCompositeOperation = stroke.tool === "eraser" ? "destination-out" : "source-over"
  ctx.strokeStyle = stroke.color
  ctx.fillStyle = stroke.color
  ctx.lineWidth = stroke.tool === "eraser" ? 24 : 3
  ctx.lineCap = "round"
  ctx.lineJoin = "round"
  const [firstX, firstY] = stroke.points[0]
  if (stroke.points.length === 1) {
    ctx.beginPath()
    ctx.arc(firstX * SKETCH_WIDTH, firstY * SKETCH_HEIGHT, ctx.lineWidth / 2, 0, Math.PI * 2)
    ctx.fill()
  } else {
    ctx.beginPath()
    ctx.moveTo(firstX * SKETCH_WIDTH, firstY * SKETCH_HEIGHT)
    for (const [x, y] of stroke.points.slice(1)) ctx.lineTo(x * SKETCH_WIDTH, y * SKETCH_HEIGHT)
    ctx.stroke()
  }
  ctx.restore()
}
export function paintSketch(ctx: CanvasRenderingContext2D, strokes: SketchStroke[]) {
  ctx.clearRect(0, 0, SKETCH_WIDTH, SKETCH_HEIGHT)
  for (const stroke of strokes) paintStroke(ctx, stroke)
}
export function sketchPng(strokes: SketchStroke[]): string {
  const canvas = document.createElement("canvas")
  canvas.width = SKETCH_WIDTH
  canvas.height = SKETCH_HEIGHT
  const ctx = canvas.getContext("2d")
  if (!ctx)
    throw new Error(
      "Drawing export is not supported by this browser. Describe your sketch manually instead.",
    )
  paintSketch(ctx, strokes)
  // Erasers operate on transparency; flatten only after all strokes are rendered.
  ctx.globalCompositeOperation = "destination-over"
  ctx.fillStyle = "#ffffff"
  ctx.fillRect(0, 0, SKETCH_WIDTH, SKETCH_HEIGHT)
  const png = canvas.toDataURL("image/png")
  if (!png.startsWith("data:image/png;base64,") || png.length > 1100022)
    throw new Error(
      "This drawing is too large to recognize. Undo some strokes or describe it manually.",
    )
  return png
}
export function undoSketch(strokes: SketchStroke[], redo: SketchStroke[]) {
  return strokes.length
    ? { strokes: strokes.slice(0, -1), redo: [...redo, strokes[strokes.length - 1]] }
    : { strokes, redo }
}
export function redoSketch(strokes: SketchStroke[], redo: SketchStroke[]) {
  return redo.length
    ? { strokes: [...strokes, redo[redo.length - 1]], redo: redo.slice(0, -1) }
    : { strokes, redo }
}
