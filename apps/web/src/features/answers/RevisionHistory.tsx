import { useState, type ReactNode } from "react"
import { type Turn } from "../../shared/lib/api"

export function answerVersions(turn: Turn, history: Turn[]): Turn[] {
  const byId = new Map(
    history.filter((past) => past.node_id === turn.node_id).map((past) => [past.id, past]),
  )
  const versions = [turn]
  const seen = new Set([turn.id])
  let previous = turn.revises_turn_id
  while (previous && !seen.has(previous)) {
    const past = byId.get(previous)
    if (!past) break
    versions.unshift(past)
    seen.add(previous)
    previous = past.revises_turn_id
  }
  return versions
}

export function AnswerVersions({
  turn,
  history,
  loading,
  error,
  onRetry,
  children,
}: {
  turn: Turn
  history: Turn[]
  loading: boolean
  error: boolean
  onRetry: () => void
  children: (answer: Turn, historical: boolean, pager: ReactNode) => ReactNode
}) {
  const [selected, setSelected] = useState<string | null>(null)
  const versions = answerVersions(turn, history)
  const selectedIndex = versions.findIndex((version) => version.id === selected)
  const index = turn.status === "running" || selectedIndex < 0 ? versions.length - 1 : selectedIndex
  const historical = index < versions.length - 1
  const answer = historical
    ? versions[index]
    : turn.status === "running"
      ? turn
      : (turn.optimistic_previous ?? turn)
  const revised = Boolean(turn.revises_turn_id)
  const pager = (
    <>
      {versions.length > 1 && (
        <div className="answer-version-pager" role="group" aria-label="Answer versions">
          <button
            type="button"
            aria-label="Previous answer version"
            title="Previous answer version"
            disabled={index === 0 || turn.status === "running" || loading}
            onClick={() => setSelected(versions[index - 1].id)}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="m14 6-6 6 6 6" />
            </svg>
          </button>
          <span
            aria-live="polite"
            aria-atomic="true"
            title={`Answer version ${index + 1} of ${versions.length} available`}
          >
            <span aria-hidden="true">
              {index + 1} / {versions.length}
            </span>
            <span className="sr-only">
              Answer version {index + 1} of {versions.length}
            </span>
          </span>
          <button
            type="button"
            aria-label="Next answer version"
            title="Next answer version"
            disabled={index === versions.length - 1 || turn.status === "running" || loading}
            onClick={() => setSelected(versions[index + 1].id)}
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="m10 6 6 6-6 6" />
            </svg>
          </button>
        </div>
      )}
      {revised && loading && (
        <span className="answer-version-note" role="status">
          Loading answer versions…
        </span>
      )}
      {revised && error && (
        <span className="answer-version-note" role="status">
          Versions unavailable.{" "}
          <button type="button" onClick={onRetry}>
            Retry
          </button>
        </span>
      )}
      {historical && (
        <p className="answer-version-note">Earlier version. Follow-ups use the latest answer.</p>
      )}
    </>
  )
  return children(answer, historical, pager)
}
