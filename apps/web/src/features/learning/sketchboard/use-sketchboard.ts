import { useRef, useState } from "react"
import { useMountEffect } from "../../../shared/lib/use-mount-effect"
import {
  ApiRequestError,
  assessSketch,
  fetchSketchboard,
  recognizeSketch,
  saveSketchboard,
  type SketchBoard,
  type SketchDocument,
  type SketchStroke,
} from "../../../shared/lib/api"
import { redoSketch, sketchPng, undoSketch } from "./sketch-drawing"

const blank: SketchDocument = { strokes: [], focus: "", interpretation: "" }
type SketchOperation = "load" | "save" | "recognize" | "assess"

/** Owns a keyed sketchboard session; loading and mutations never overlap. */
export function useSketchboard(
  explorationId: string,
  token: string,
  onDirtyChange: ((value: boolean) => void) | undefined,
  onRecognized: () => void,
  onAssessed: () => void,
) {
  const [board, setBoard] = useState<SketchBoard | null>(null)
  const [document, setDocument] = useState<SketchDocument>(blank)
  const [redo, setRedo] = useState<SketchStroke[]>([])
  const [dirty, updateDirty] = useState(false)
  const [warnBeforeUnload] = useState(() => (event: BeforeUnloadEvent) => {
    event.preventDefault()
    event.returnValue = ""
  })
  function setDirty(value: boolean) {
    updateDirty(value)
    onDirtyChange?.(value)
    if (value) window.addEventListener("beforeunload", warnBeforeUnload)
    else window.removeEventListener("beforeunload", warnBeforeUnload)
  }
  const [drawing, setDrawing] = useState(false)
  const [consent, setConsent] = useState(false)
  const [operation, setOperation] = useState<SketchOperation | null>("load")
  const loading = operation === "load"
  const busy = operation === "load" ? null : operation
  const [error, setError] = useState<string | null>(null)
  const [conflict, setConflict] = useState(false)
  const request = useRef<AbortController | null>(null)
  function receive(saved: SketchBoard) {
    setBoard(saved)
    setDocument(saved.document)
    setDirty(false)
    setConflict(false)
  }
  useMountEffect(() => {
    void reload()
    return () => {
      onDirtyChange?.(false)
      window.removeEventListener("beforeunload", warnBeforeUnload)
      request.current?.abort()
      request.current = null
    }
  })
  function change(next: SketchDocument) {
    setDocument(next)
    setDirty(true)
  }
  function addStroke(stroke: SketchStroke) {
    change({ ...document, strokes: [...document.strokes, stroke] })
    setRedo([])
  }
  function undo() {
    if (!document.strokes.length || busy || drawing) return
    const next = undoSketch(document.strokes, redo)
    change({ ...document, strokes: next.strokes })
    setRedo(next.redo)
  }
  function redoStroke() {
    if (!redo.length || busy || drawing) return
    const next = redoSketch(document.strokes, redo)
    change({ ...document, strokes: next.strokes })
    setRedo(next.redo)
  }
  async function reload() {
    if (
      request.current ||
      (dirty &&
        !window.confirm(
          "Replace your unsaved drawing and interpretation with the saved sketchboard?",
        ))
    )
      return
    const controller = new AbortController()
    request.current = controller
    setOperation("load")
    setError(null)
    try {
      const saved = await fetchSketchboard(explorationId, token, controller.signal)
      if (!controller.signal.aborted) {
        receive(saved)
        setRedo([])
      }
    } catch (cause) {
      if (!controller.signal.aborted)
        setError(cause instanceof Error ? cause.message : "Couldn't load the sketchboard.")
    } finally {
      if (!controller.signal.aborted) {
        setOperation(null)
        request.current = null
      }
    }
  }
  async function perform(action: "save" | "recognize" | "assess") {
    if (
      !board ||
      request.current ||
      drawing ||
      (action === "recognize" && !consent) ||
      (action === "assess" && (!document.interpretation.trim() || !board.assessment_available))
    )
      return
    if (
      action === "recognize" &&
      document.interpretation.trim() &&
      !window.confirm("Recognition will replace the current interpretation. Continue?")
    )
      return
    const controller = new AbortController()
    request.current = controller
    setOperation(action)
    setError(null)
    try {
      let saved = board
      if (dirty || !saved.revision) {
        saved = await saveSketchboard(
          explorationId,
          saved.revision,
          document,
          token,
          controller.signal,
        )
        if (controller.signal.aborted) return
        receive(saved)
      }
      if (action === "recognize") {
        saved = await recognizeSketch(
          explorationId,
          saved.revision,
          sketchPng(saved.document.strokes),
          token,
          controller.signal,
        )
        if (controller.signal.aborted) return
        receive(saved)
        onRecognized()
      } else if (action === "assess") {
        saved = await assessSketch(explorationId, saved.revision, true, token, controller.signal)
        if (controller.signal.aborted) return
        receive(saved)
        onAssessed()
      }
    } catch (cause) {
      if (!controller.signal.aborted) {
        setError(
          cause instanceof Error
            ? cause.message
            : "Couldn't save this sketchboard. Your local work is still here.",
        )
        if (cause instanceof ApiRequestError && cause.status === 409) setConflict(true)
      }
    } finally {
      if (!controller.signal.aborted) {
        setOperation(null)
        request.current = null
      }
    }
  }
  return {
    board,
    document,
    redo,
    dirty,
    drawing,
    setDrawing,
    setDirty,
    consent,
    setConsent,
    loading,
    busy,
    error,
    setError,
    conflict,
    change,
    addStroke,
    undo,
    redoStroke,
    reload,
    perform,
  }
}
