import { useId, useRef, useState } from "react"
import { type KnowledgeBase, type KnowledgeBaseOption } from "../../shared/lib/api"
import { useDismissal } from "../../shared/lib/use-dismissal"
import { sourceName, selectedKnowledgeBases, knowledgeBasePolicy } from "./knowledge-base-options"
import { useKnowledgeBaseCatalog } from "./use-knowledge-base-catalog"

export function KnowledgeBaseSelect({
  id,
  value,
  onChange,
  options,
  disabled = false,
  describedBy,
  autoFocus = false,
}: {
  id: string
  value: KnowledgeBase | null
  onChange: (value: KnowledgeBase) => void
  options?: KnowledgeBaseOption[]
  disabled?: boolean
  describedBy?: string
  autoFocus?: boolean
}) {
  const panelId = useId()
  const summaryId = useId()
  const root = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const [open, setOpen] = useState(false)
  const selected = selectedKnowledgeBases(value)
  const catalog = useKnowledgeBaseCatalog(open, options).filter((option) => option.id !== "general")
  const nameFor = (id: string) => catalog.find((option) => option.id === id)?.name ?? sourceName(id)
  const shown = open && !disabled

  function close() {
    setOpen(false)
    trigger.current?.focus()
  }
  // Safari does not focus clicked checkboxes, so Escape can arrive from outside the list.
  useDismissal({
    open: shown,
    boundaries: [root],
    onClose: () => setOpen(false),
    onEscape: (event) => {
      event.preventDefault()
      close()
    },
  })

  // Only sources not yet chosen are offered; a choice becomes a chip in the field.
  const remaining = catalog.filter((option) => !selected.includes(option.id))
  function select(option: KnowledgeBaseOption) {
    const next = [...selected, option.id]
    onChange(knowledgeBasePolicy(next))
    if (!catalog.some((candidate) => candidate.available && !next.includes(candidate.id))) close()
  }

  return (
    <div
      className="kb-select"
      ref={root}
      onKeyDown={(event) => {
        // Escape closes only this list, not a surrounding menu such as the chat's KB picker.
        if (event.key === "Escape" && shown) {
          event.preventDefault()
          event.stopPropagation()
          close()
        }
      }}
    >
      <div className="kb-select-control">
        {selected.map((id) => (
          <span className="kb-select-chip" key={id}>
            {nameFor(id)}
            <button
              type="button"
              disabled={disabled}
              aria-label={`Remove ${nameFor(id)}`}
              onClick={() => {
                onChange(knowledgeBasePolicy(selected.filter((item) => item !== id)))
                trigger.current?.focus()
                setOpen(true)
              }}
            >
              <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
                <path
                  d="m4 4 8 8m0-8-8 8"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                />
              </svg>
            </button>
          </span>
        ))}
        <button
          ref={trigger}
          id={id}
          type="button"
          className="kb-select-trigger"
          autoFocus={autoFocus}
          disabled={disabled}
          aria-expanded={shown}
          aria-controls={panelId}
          aria-describedby={[summaryId, describedBy].filter(Boolean).join(" ")}
          onClick={() => {
            // A label click or Safari tap does not focus the button; Escape returns here.
            trigger.current?.focus()
            setOpen(!open)
          }}
        >
          <span
            id={summaryId}
            className={selected.length ? "sr-only" : undefined}
            data-placeholder={selected.length === 0 || undefined}
          >
            {selected.length ? selected.map(nameFor).join(", ") : "None selected"}
          </span>
          <svg className="kb-select-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="m4 6 4 4 4-4" />
          </svg>
        </button>
      </div>
      {shown && (
        <fieldset className="kb-select-options" id={panelId}>
          <legend className="sr-only">Available knowledge bases</legend>
          {remaining.map((option) => (
            <button
              type="button"
              className="kb-select-option"
              key={option.id}
              disabled={!option.available}
              onClick={() => select(option)}
            >
              <span>
                {option.name}
                <small>
                  {option.available
                    ? option.description
                    : option.unavailable_reason || "Not enabled on this server."}
                </small>
              </span>
            </button>
          ))}
          {!remaining.length && (
            <p role="status">
              {catalog.length
                ? "All knowledge bases are selected."
                : "No additional knowledge bases are available."}
            </p>
          )}
          <button className="kb-select-done" type="button" onClick={close}>
            Done selecting
          </button>
        </fieldset>
      )}
    </div>
  )
}
