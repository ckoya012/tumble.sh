import { useDismissal } from "../../shared/lib/use-dismissal"
import { useId, useLayoutEffect, useRef, useState } from "react"
import { createPortal } from "react-dom"

type Props = {
  title: string
  completed: boolean
  linked: boolean
  disabled: boolean
  onToggleComplete: () => void
  onReset: () => void
}

export function RoadmapTopicActions(props: Props) {
  return <TopicActions key={`${props.linked}:${props.disabled}`} {...props} />
}

function TopicActions({ title, completed, linked, disabled, onToggleComplete, onReset }: Props) {
  const [open, setOpen] = useState(false)
  const [position, setPosition] = useState({ left: 8, top: 8 })
  const completion = useRef<HTMLButtonElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)
  const id = useId()
  const visible = open && linked && !disabled
  const completeLabel = `${completed ? "Mark incomplete" : "Mark completed"}: "${title}"`

  function close(restoreFocus: boolean) {
    setOpen(false)
    if (restoreFocus) trigger.current?.focus({ preventScroll: true })
  }
  useLayoutEffect(() => {
    if (!visible || !trigger.current || !menu.current) return
    const anchor = trigger.current.getBoundingClientRect()
    const bounds = menu.current.getBoundingClientRect()
    setPosition({
      left: Math.max(
        8,
        Math.min(anchor.right - bounds.width, window.innerWidth - bounds.width - 8),
      ),
      top: Math.max(
        8,
        anchor.bottom + bounds.height + 6 <= window.innerHeight - 8
          ? anchor.bottom + 6
          : anchor.top - bounds.height - 6,
      ),
    })
    menu.current.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll: true })
  }, [visible])
  useDismissal({
    open: visible,
    boundaries: [menu, trigger],
    onClose: () => close(false),
    resize: true,
    scroll: true,
    onEscape: (event) => {
      event.preventDefault()
      event.stopPropagation()
      close(true)
    },
  })

  return (
    <div className="roadmap-topic-actions" role="group" aria-label={`Actions for "${title}"`}>
      <button
        ref={completion}
        type="button"
        className="roadmap-complete roadmap-icon-button"
        disabled={disabled}
        aria-pressed={completed}
        aria-label={completeLabel}
        title={completeLabel}
        onClick={onToggleComplete}
      >
        <svg
          width="21"
          height="21"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="9" fill={completed ? "currentColor" : "none"} />
          <path d="m8 12 3 3 5-6" stroke={completed ? "var(--paper-light)" : "currentColor"} />
        </svg>
      </button>
      {linked && (
        <button
          ref={trigger}
          type="button"
          className="roadmap-more roadmap-icon-button"
          disabled={disabled}
          aria-label={`More actions for "${title}"`}
          title={`More actions for "${title}"`}
          aria-haspopup="menu"
          aria-expanded={visible}
          aria-controls={visible ? id : undefined}
          onClick={() => setOpen((value) => !value)}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault()
              setOpen(true)
            }
          }}
        >
          <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <circle cx="5" cy="12" r="1.7" />
            <circle cx="12" cy="12" r="1.7" />
            <circle cx="19" cy="12" r="1.7" />
          </svg>
        </button>
      )}
      {visible &&
        createPortal(
          <div
            ref={menu}
            id={id}
            className="roadmap-topic-menu"
            role="menu"
            aria-label={`More actions for "${title}"`}
            style={position}
            onKeyDown={(event) => {
              if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
                event.preventDefault()
                menu.current?.querySelector<HTMLButtonElement>("button")?.focus()
              }
              if (event.key === "Tab") {
                // The portal is at the end of body, so continue from the trigger's document position.
                event.preventDefault()
                const controls = [
                  ...document.querySelectorAll<HTMLElement>(
                    'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), summary, [tabindex="0"]',
                  ),
                ].filter(
                  (element) =>
                    element.tabIndex >= 0 &&
                    !menu.current?.contains(element) &&
                    !element.closest("[hidden], [inert]") &&
                    element.getClientRects().length > 0 &&
                    getComputedStyle(element).visibility !== "hidden",
                )
                const index = controls.indexOf(trigger.current!)
                const next = index >= 0 ? controls[index + (event.shiftKey ? -1 : 1)] : undefined
                close(false)
                ;(next ?? trigger.current)?.focus()
              }
            }}
          >
            <button
              type="button"
              role="menuitem"
              tabIndex={-1}
              aria-label={`Reset conversation link for "${title}"`}
              aria-describedby={`${id}-help`}
              onClick={() => {
                close(false)
                onReset()
                completion.current?.focus({ preventScroll: true })
              }}
            >
              Reset conversation
            </button>
            <p id={`${id}-help`}>
              Keeps the saved chat. Your next visit starts a new conversation.
            </p>
          </div>,
          document.body,
        )}
    </div>
  )
}
