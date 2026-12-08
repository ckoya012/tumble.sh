import { useRef } from "react"
import { useSummary } from "./use-summary"
import { LearningDialog } from "../../../shared/ui/LearningDialog"
import { summaryItemText } from "./summary-text"
import { explorationPath } from "../../../app/navigation"

function SummarySpinner() {
  return (
    <svg
      className="learning-search-spinner summary-loading-spinner"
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
  )
}

export function ExplorationSummary({
  explorationId,
  token,
  showLabel = false,
}: {
  explorationId: string
  token: string
  showLabel?: boolean
}) {
  return (
    <LearningDialog
      label="Summarize exploration"
      title="Exploration summary"
      className="share-button summary-button"
      showLabel={showLabel}
      icon={
        <svg
          width="20"
          height="20"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <rect x="5" y="3" width="14" height="18" rx="2" />
          <path d="M9 8h6M9 12h6M9 16h3" />
        </svg>
      }
    >
      <SummaryActivity explorationId={explorationId} token={token} />
    </LearningDialog>
  )
}
export function SummaryActivity(props: { explorationId: string; token: string }) {
  return (
    <SummaryActivitySession key={JSON.stringify([props.explorationId, props.token])} {...props} />
  )
}

function SummaryActivitySession({
  explorationId,
  token,
}: {
  explorationId: string
  token: string
}) {
  const result = useRef<HTMLDivElement>(null)
  const { summary, loading, busy, error, generate } = useSummary(explorationId, token, () =>
    requestAnimationFrame(() => result.current?.focus()),
  )
  return (
    <>
      <div className="summary-instructions">
        <p className="learning-note">
          A recap of your ideas and suggested next steps, based on up to 30 recent answers. Older,
          replaced, running and context-stale answers are excluded.
        </p>
        {summary && (
          <p className="learning-note">
            Based on {summary.sources.length} of {summary.total_answers} eligible saved answers.
            Saved{" "}
            <time dateTime={summary.created_at}>
              {new Date(summary.created_at).toLocaleString().replace(/\.$/, "")}
            </time>
            .
          </p>
        )}
      </div>
      {loading && (
        <p className="summary-loading-action" role="status">
          <SummarySpinner />
          Loading summary…
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      {!loading && (
        <button
          type="button"
          className="learning-primary summary-loading-action"
          disabled={busy}
          aria-busy={busy}
          onClick={() => void generate()}
        >
          {busy && <SummarySpinner />}
          {busy ? "Preparing summary…" : summary ? "Update summary" : "Create summary"}
        </button>
      )}
      {summary && (
        <div
          ref={result}
          tabIndex={-1}
          aria-label="Saved exploration summary"
          className="summary-result"
        >
          {(
            [
              ["concepts", "Concepts explored"],
              ["connections", "How they connect"],
              ["next_steps", "Suggested next steps"],
            ] as const
          ).map(([key, title]) => (
            <section key={key} className="summary-section">
              <h3>{title}</h3>
              {summary.content[key].length ? (
                <ul>
                  {summary.content[key].map((item, index) => (
                    <li key={index}>
                      {summaryItemText(item.text, item.sources)}{" "}
                      <span className="summary-references">
                        {item.sources.map((number) => (
                          <a
                            key={number}
                            href={`#summary-${summary.id}-source-${number}`}
                            aria-label={`Summary source ${number}`}
                            onClick={(event) => {
                              event.preventDefault()
                              const source = document.getElementById(
                                `summary-${summary.id}-source-${number}`,
                              )
                              const disclosure = source?.closest("details")
                              if (disclosure) disclosure.open = true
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
              ) : (
                <p className="learning-note">None identified in the included answers.</p>
              )}
            </section>
          ))}
          <details className="summary-sources">
            <summary>Saved answer versions ({summary.sources.length})</summary>
            <ol>
              {summary.sources.map((source, index) => (
                <li
                  id={`summary-${summary.id}-source-${index + 1}`}
                  key={source.turn_id}
                  tabIndex={-1}
                >
                  <a href={explorationPath(explorationId, source.node_id, null, source.turn_id)}>
                    {source.title}
                  </a>
                  <p>
                    {source.question}
                    {source.shortened && " (source text shortened)"}
                  </p>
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
