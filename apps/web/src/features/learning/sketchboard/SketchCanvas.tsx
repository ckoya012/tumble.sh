import { useCallback, useRef, type PointerEvent as ReactPointerEvent } from "react"
import type { SketchStroke } from "../../../shared/lib/api"
import {
  MAX_POINTS,
  MAX_STROKES,
  MAX_STROKE_POINTS,
  SKETCH_HEIGHT,
  SKETCH_WIDTH,
  paintSketch,
  paintStroke,
  sketchPoint,
} from "./sketch-drawing"

type ActiveStroke = {
  stroke: SketchStroke
  pointer: number
  bounds: DOMRect
  painted: number
  limit: number
  limitReported?: boolean
}
export function SketchCanvas({
  strokes,
  color,
  tool,
  disabled,
  onStroke,
  onLimit,
  onDrawingChange,
  onUndo,
  onRedo,
}: {
  strokes: SketchStroke[]
  color: string
  tool: "pen" | "eraser"
  disabled: boolean
  onStroke: (stroke: SketchStroke) => void
  onLimit: () => void
  onDrawingChange: (drawing: boolean) => void
  onUndo: () => void
  onRedo: () => void
}) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const active = useRef<ActiveStroke | null>(null)
  const frame = useRef<number | null>(null)
  const unsupported = useRef(false)
  const syncCanvas = useCallback(
    (element: HTMLCanvasElement | null) => {
      canvas.current = element
      if (!element) return
      const dpr = Math.min(window.devicePixelRatio || 1, 2)
      if (element.width !== SKETCH_WIDTH * dpr) element.width = SKETCH_WIDTH * dpr
      if (element.height !== SKETCH_HEIGHT * dpr) element.height = SKETCH_HEIGHT * dpr
      const ctx = element.getContext("2d")
      unsupported.current = !ctx
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
        paintSketch(ctx, strokes)
      }
      return () => {
        canvas.current = null
        if (frame.current !== null) {
          cancelAnimationFrame(frame.current)
          frame.current = null
        }
      }
    },
    [strokes],
  )
  function flush() {
    frame.current = null
    const current = active.current
    const ctx = canvas.current?.getContext("2d")
    if (!current || !ctx) return
    paintStroke(ctx, {
      ...current.stroke,
      points: current.stroke.points.slice(Math.max(0, current.painted - 1)),
    })
    current.painted = current.stroke.points.length
  }
  function finish(event: ReactPointerEvent<HTMLCanvasElement>) {
    const current = active.current
    if (!current || current.pointer !== event.pointerId) return
    if (event.type === "pointerup" && current.stroke.points.length < current.limit) {
      const point = sketchPoint(event.clientX, event.clientY, current.bounds)
      const last = current.stroke.points[current.stroke.points.length - 1]
      if (
        Math.hypot((point[0] - last[0]) * SKETCH_WIDTH, (point[1] - last[1]) * SKETCH_HEIGHT) >= 0.8
      )
        current.stroke.points.push(point)
    }
    if (frame.current !== null) {
      cancelAnimationFrame(frame.current)
      frame.current = null
    }
    active.current = null
    if (event.currentTarget.hasPointerCapture?.(event.pointerId))
      event.currentTarget.releasePointerCapture(event.pointerId)
    onStroke(current.stroke)
    onDrawingChange(false)
  }
  return (
    <canvas
      ref={syncCanvas}
      className="sketch-canvas"
      width={SKETCH_WIDTH}
      height={SKETCH_HEIGHT}
      tabIndex={0}
      aria-disabled={disabled}
      aria-label="Sketch drawing area. Draw with a mouse, finger or pen. You can also describe your sketch in the interpretation field."
      onKeyDown={(event) => {
        if (disabled || active.current || !(event.ctrlKey || event.metaKey)) return
        if (event.key.toLowerCase() === "z") {
          event.preventDefault()
          if (event.shiftKey) onRedo()
          else onUndo()
        }
        if (event.key.toLowerCase() === "y") {
          event.preventDefault()
          onRedo()
        }
      }}
      onPointerDown={(event) => {
        if (
          disabled ||
          active.current ||
          unsupported.current ||
          (event.pointerType === "mouse" && event.button !== 0)
        )
          return
        const remaining =
          MAX_POINTS - strokes.reduce((sum, stroke) => sum + stroke.points.length, 0)
        if (strokes.length >= MAX_STROKES || remaining <= 0) {
          onLimit()
          return
        }
        const bounds = event.currentTarget.getBoundingClientRect()
        active.current = {
          pointer: event.pointerId,
          bounds,
          painted: 0,
          limit: Math.min(MAX_STROKE_POINTS, remaining),
          stroke: { tool, color, points: [sketchPoint(event.clientX, event.clientY, bounds)] },
        }
        event.currentTarget.focus({ preventScroll: true })
        event.currentTarget.setPointerCapture?.(event.pointerId)
        onDrawingChange(true)
        frame.current = requestAnimationFrame(flush)
      }}
      onPointerMove={(event) => {
        const current = active.current
        if (!current || current.pointer !== event.pointerId) return
        const samples = event.nativeEvent.getCoalescedEvents?.() ?? [event.nativeEvent]
        for (const sample of samples.length ? samples : [event.nativeEvent]) {
          if (current.stroke.points.length >= current.limit) {
            if (!current.limitReported) {
              current.limitReported = true
              onLimit()
            }
            break
          }
          const point = sketchPoint(sample.clientX, sample.clientY, current.bounds)
          const last = current.stroke.points[current.stroke.points.length - 1]
          if (
            Math.hypot((point[0] - last[0]) * SKETCH_WIDTH, (point[1] - last[1]) * SKETCH_HEIGHT) >=
            0.8
          )
            current.stroke.points.push(point)
        }
        if (frame.current === null) frame.current = requestAnimationFrame(flush)
      }}
      onPointerUp={finish}
      onPointerCancel={finish}
      onLostPointerCapture={finish}
    >
      Drawing requires canvas support and a pointer. Use the interpretation field to describe
      concepts and relationships instead.
    </canvas>
  )
}
