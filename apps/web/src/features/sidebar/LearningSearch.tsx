import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { ModalClose } from "../../shared/ui/ModalClose"
import { useRef } from "react"
import { useLearningSearch } from "./use-learning-search"
import { explorationPath } from "../../app/navigation"
import { navigate } from "../../app/use-location"

export function LearningSearch({
  initialQuery = "",
  shared,
  onClose,
}: {
  initialQuery?: string
  shared?: { explorationId: string; token: string }
  onClose: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const input = useRef<HTMLInputElement>(null)
  const { query, setQuery, normalized, snapshot, retry, loadMore, cancel } = useLearningSearch(
    initialQuery,
    shared,
  )
  useMountEffect(() => {
    const element = dialog.current
    element?.showModal()
    input.current?.focus()
    return () => element?.close()
  })

  function dismiss() {
    cancel()
    dialog.current?.close()
    onClose()
  }
  return (
    <dialog
      ref={dialog}
      className="learning-search-dialog"
      aria-label="Search explorations"
      onCancel={(event) => {
        event.preventDefault()
        dismiss()
      }}
      onKeyDownCapture={(event) => {
        if (event.key === "Escape") {
          event.preventDefault()
          event.stopPropagation()
          dismiss()
        }
      }}
      onClick={(event) => {
        if (event.target !== event.currentTarget) return
        const box = event.currentTarget.getBoundingClientRect()
        if (
          event.clientX < box.left ||
          event.clientX > box.right ||
          event.clientY < box.top ||
          event.clientY > box.bottom
        )
          dismiss()
      }}
    >
      <div className="learning-search-controls learning-search-compact-controls">
        <div className="learning-search-input-wrap">
          <input
            ref={input}
            id="learning-search-input"
            type="search"
            aria-label="Search explorations"
            maxLength={120}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search explorations"
          />
          <span
            className="learning-search-spinner-slot"
            data-visible={snapshot.loading || undefined}
            aria-hidden="true"
          >
            <svg
              className="learning-search-spinner"
              width="18"
              height="18"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
            >
              <circle cx="12" cy="12" r="9" opacity=".2" />
              <path d="M12 3a9 9 0 0 1 9 9" />
            </svg>
          </span>
        </div>
        <ModalClose onClick={dismiss} label="Close learning search" />
      </div>
      <div
        className="learning-search-results"
        aria-busy={snapshot.loading}
        hidden={Array.from(normalized).length < 2}
      >
        <p className="sr-only" role="status">
          {Array.from(normalized).length < 2
            ? ""
            : !snapshot.total
              ? "No saved explorations with access are available in this browser."
              : snapshot.loading
                ? "Searching saved learning…"
                : snapshot.items.length
                  ? `${snapshot.items.length} ${snapshot.items.length === 1 ? "result" : "results"} shown. Checked ${snapshot.checked} of ${snapshot.total} explorations.`
                  : snapshot.more
                    ? `No matches yet. Checked ${snapshot.checked} of ${snapshot.total} explorations.`
                    : snapshot.unavailable
                      ? "No matches in the explorations that could be searched."
                      : "No matches found."}
        </p>
        {snapshot.unavailable > 0 && (
          <p className="learning-search-warning">
            <button
              type="button"
              disabled={snapshot.loading}
              title="Some explorations could not be searched"
              onClick={retry}
            >
              Retry search
            </button>
          </p>
        )}
        {!snapshot.loading && !snapshot.items.length && !snapshot.more && !snapshot.unavailable && (
          <p className="learning-search-empty" aria-hidden="true">
            No matches found.
          </p>
        )}
        <ul>
          {snapshot.items.map((item) => (
            <li key={`${item.exploration_id}:${item.node_id}:${item.turn_id ?? "topic"}`}>
              <a
                href={explorationPath(item.exploration_id, item.node_id, item.share, item.turn_id)}
                onClick={(event) => {
                  if (
                    event.button !== 0 ||
                    event.metaKey ||
                    event.ctrlKey ||
                    event.shiftKey ||
                    event.altKey
                  )
                    return
                  event.preventDefault()
                  dismiss()
                  navigate(
                    explorationPath(item.exploration_id, item.node_id, item.share, item.turn_id),
                  )
                  if (item.turn_id)
                    window.dispatchEvent(
                      new CustomEvent("tumble:reveal-answer", {
                        detail: { nodeId: item.node_id, turnId: item.turn_id },
                      }),
                    )
                }}
              >
                <strong>{item.node_title}</strong>
                <span className="learning-search-context">In "{item.exploration_title}"</span>
                <span className="learning-search-excerpt">
                  {item.excerpt.map((part, index) =>
                    part.matched ? (
                      <mark key={index}>{part.text}</mark>
                    ) : (
                      <span key={index}>{part.text}</span>
                    ),
                  )}
                </span>
              </a>
            </li>
          ))}
        </ul>
        {snapshot.more && (!snapshot.loading || snapshot.items.length > 0) && (
          <button
            className="learning-search-more"
            type="button"
            disabled={snapshot.loading}
            onClick={loadMore}
          >
            {snapshot.items.length ? "Load more" : "Continue search"}
          </button>
        )}
        {snapshot.items.length >= 200 && (
          <p className="sr-only">
            Showing the first 200 results. Refine your search to narrow them down.
          </p>
        )}
      </div>
    </dialog>
  )
}
