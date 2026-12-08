import { useId, useRef, useState } from "react"
import { useSketchboard } from "./use-sketchboard"
import { SketchboardInfo } from "./SketchboardInfo"
import { SketchCanvas } from "./SketchCanvas"
import { MAX_POINTS, MAX_STROKES, SKETCH_COLORS } from "./sketch-drawing"
import { explorationPath } from "../../../app/navigation"

export function SketchboardActivity(props: {
  explorationId: string
  token: string
  onDirtyChange?: (value: boolean) => void
}) {
  return (
    <SketchboardActivitySession
      key={JSON.stringify([props.explorationId, props.token])}
      {...props}
    />
  )
}

function SketchboardActivitySession({
  explorationId,
  token,
  onDirtyChange,
}: {
  explorationId: string
  token: string
  onDirtyChange?: (value: boolean) => void
}) {
  const [color, setColor] = useState<string>(SKETCH_COLORS[0].value)
  const [tool, setTool] = useState<"pen" | "eraser">("pen")
  const interpretation = useRef<HTMLTextAreaElement>(null)
  const feedback = useRef<HTMLDivElement>(null)
  const id = useId()
  const {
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
  } = useSketchboard(
    explorationId,
    token,
    onDirtyChange,
    () => requestAnimationFrame(() => interpretation.current?.focus()),
    () => requestAnimationFrame(() => feedback.current?.focus()),
  )
  const blocked = loading || !!busy || !board
  const drawingChanged = !!board && document.strokes !== board.document.strokes
  return (
    <>
      <div className="sketch-lead">
        <p className="learning-note">
          Draw concepts and connections, review what was recognized, then check your understanding.
        </p>
        <SketchboardInfo />
      </div>
      {loading && <p role="status">Loading sketchboard…</p>}
      {error && (
        <div className="sketch-error" role="alert">
          <p>{error}</p>
          {(conflict || !board) && (
            <button type="button" disabled={loading || !!busy} onClick={() => void reload()}>
              Reload saved board
            </button>
          )}
        </div>
      )}
      <div className="sketch-workspace">
        <section className="sketch-drawing" aria-label="Draw concepts">
          <div className="sketch-toolbar" role="group" aria-label="Drawing tools">
            <button
              type="button"
              aria-pressed={tool === "pen"}
              disabled={blocked || drawing}
              onClick={() => setTool("pen")}
            >
              Pen
            </button>
            <div className="sketch-colors" role="group" aria-label="Pen colors">
              {SKETCH_COLORS.map((item) => (
                <button
                  key={item.value}
                  type="button"
                  aria-label={`${item.name} pen`}
                  aria-pressed={tool === "pen" && color === item.value}
                  disabled={blocked || drawing}
                  onClick={() => {
                    setColor(item.value)
                    setTool("pen")
                  }}
                >
                  <span style={{ backgroundColor: item.value }} aria-hidden="true" />
                  {tool === "pen" && color === item.value && (
                    <span className="sketch-color-check" aria-hidden="true">
                      ✓
                    </span>
                  )}
                </button>
              ))}
            </div>
            <button
              type="button"
              aria-pressed={tool === "eraser"}
              disabled={blocked || drawing}
              onClick={() => setTool("eraser")}
            >
              Eraser
            </button>
            <button
              type="button"
              disabled={blocked || drawing || !document.strokes.length}
              onClick={undo}
              title="Undo stroke (Ctrl/⌘ Z in drawing area)"
            >
              Undo
            </button>
            <button
              type="button"
              disabled={blocked || drawing || !redo.length}
              onClick={redoStroke}
              title="Redo stroke (Ctrl/⌘ Shift Z in drawing area)"
            >
              Redo
            </button>
          </div>
          <SketchCanvas
            strokes={document.strokes}
            color={color}
            tool={tool}
            disabled={blocked}
            onStroke={addStroke}
            onUndo={undo}
            onRedo={redoStroke}
            onDrawingChange={(value) => {
              setDrawing(value)
              if (value) {
                setDirty(true)
              }
            }}
            onLimit={() =>
              setError(
                `Drawing limit reached. Lift your pen to start a new stroke (up to 2,000 points), or undo a stroke if the board has reached ${MAX_STROKES} strokes or ${MAX_POINTS.toLocaleString()} points.`,
              )
            }
          />
        </section>
        <div className="sketch-save-row">
          <button
            type="button"
            disabled={blocked || drawing || !dirty}
            onClick={() => void perform("save")}
          >
            {busy === "save" ? "Saving…" : "Save sketchboard"}
          </button>
          {busy !== "assess" && (
            <span role="status">
              {busy
                ? busy === "recognize"
                  ? "Recognizing drawing…"
                  : "Saving…"
                : dirty
                  ? "Unsaved changes"
                  : board?.revision
                    ? "Saved"
                    : "Not saved yet"}
            </span>
          )}
        </div>
        <section className="sketch-review" aria-labelledby={`${id}-review`}>
          <h3 id={`${id}-review`}>Review the interpretation</h3>
          <label htmlFor={`${id}-focus`}>
            What are you explaining? <span className="learning-note">(optional)</span>
          </label>
          <input
            id={`${id}-focus`}
            maxLength={300}
            value={document.focus}
            disabled={blocked || drawing}
            placeholder="For example, how electrons move between carriers"
            onChange={(event) => change({ ...document, focus: event.target.value })}
          />
          {board?.vision_available && (
            <>
              <p className="learning-note">
                Recognition sends this drawing to{" "}
                {board?.vision_provider ?? "the configured vision provider"}. Its privacy policy and
                limits apply. No image is sent while drawing.
              </p>
              <label className="sketch-checkbox">
                <input
                  type="checkbox"
                  checked={consent}
                  disabled={blocked || drawing}
                  onChange={(event) => setConsent(event.target.checked)}
                />
                <span>Allow sending this drawing for recognition</span>
              </label>
              <button
                type="button"
                disabled={
                  blocked ||
                  drawing ||
                  !consent ||
                  !document.strokes.some((stroke) => stroke.tool === "pen")
                }
                onClick={() => void perform("recognize")}
              >
                {busy === "recognize" ? "Recognizing…" : "Recognize drawing"}
              </button>
            </>
          )}
          {board?.recognition && (
            <div className="sketch-uncertainties">
              {(drawingChanged || board.recognition_stale) && (
                <p role="status">This interpretation was recognized from an earlier drawing.</p>
              )}
              {!!board.recognition.uncertainties.length && (
                <>
                  <h4>Recognition uncertainties</h4>
                  <ul>
                    {board.recognition.uncertainties.map((item, index) => (
                      <li key={index}>{item}</li>
                    ))}
                  </ul>
                </>
              )}
            </div>
          )}
          <label htmlFor={`${id}-interpretation`}>Interpretation</label>
          <textarea
            ref={interpretation}
            id={`${id}-interpretation`}
            rows={7}
            maxLength={6000}
            value={document.interpretation}
            disabled={blocked || drawing}
            placeholder="Describe the concepts, labels, arrow directions and relationships in your sketch."
            onChange={(event) => change({ ...document, interpretation: event.target.value })}
          />
        </section>
        <div className="sketch-check-row">
          <button
            type="button"
            className="learning-primary sketch-check-action"
            aria-busy={busy === "assess"}
            disabled={
              blocked || drawing || !document.interpretation.trim() || !board?.assessment_available
            }
            onClick={() => void perform("assess")}
          >
            {busy === "assess" && (
              <svg
                className="learning-search-spinner sketch-check-spinner"
                width="18"
                height="18"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.7"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <circle cx="12" cy="12" r="9" opacity=".2" />
                <path d="M12 3a9 9 0 0 1 9 9" />
              </svg>
            )}
            {busy === "assess" ? "Checking…" : "Check understanding"}
          </button>
          {board && !board.assessment_available && (
            <p className="learning-note">Understanding checks are unavailable.</p>
          )}
        </div>
      </div>
      {board?.assessment && (
        <div
          className="sketch-feedback"
          ref={feedback}
          tabIndex={-1}
          aria-label="Sketch understanding feedback"
        >
          <h3>Feedback</h3>
          {(dirty || board.assessment_stale) && (
            <p className="source-empty" role="status">
              This feedback describes an earlier sketch, interpretation or answer snapshot.
            </p>
          )}
          {(
            [
              ["correct", "Correct relationships"],
              ["improvements", "Improvements"],
            ] as const
          )
            .filter(([key]) => board.assessment?.[key]?.length)
            .map(([key, title]) => (
              <section key={key} className="summary-section">
                <h4>{title}</h4>
                <ul>
                  {board.assessment![key].map((item, index) => (
                    <li key={index}>
                      {item.text}{" "}
                      <span className="summary-references">
                        {item.sources.map((number) => (
                          <a
                            key={number}
                            href={`#sketch-source-${id}-${number}`}
                            aria-label={`Sketch feedback source ${number}`}
                            onClick={(event) => {
                              event.preventDefault()
                              const source = window.document.getElementById(
                                `sketch-source-${id}-${number}`,
                              )
                              const details = source?.closest("details")
                              if (details) details.open = true
                              source?.focus({ preventScroll: true })
                              source?.scrollIntoView?.({ block: "nearest", behavior: "instant" })
                            }}
                          >
                            [{number}]
                          </a>
                        ))}
                      </span>
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          <details className="summary-sources">
            <summary>Saved answer versions ({board.assessment_sources.length})</summary>
            <p className="learning-note">
              Based on {board.assessment_sources.length} of {board.assessment_total_answers}{" "}
              eligible saved answers.
              {board.assessment_shortened && " Some source text was omitted or shortened."}
            </p>
            <ol>
              {board.assessment_sources.map((source, index) => (
                <li id={`sketch-source-${id}-${index + 1}`} key={source.turn_id} tabIndex={-1}>
                  <a href={explorationPath(explorationId, source.node_id, null, source.turn_id)}>
                    {source.title}
                  </a>
                  <p>{source.question}</p>
                  <small>Answer version: {source.turn_id}</small>
                </li>
              ))}
            </ol>
          </details>
        </div>
      )}
    </>
  )
}
