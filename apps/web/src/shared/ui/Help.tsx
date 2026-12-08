import { useMountEffect } from "../lib/use-mount-effect"
import { ModalClose } from "./ModalClose"
import { createPortal } from "react-dom"
import { useId, useRef, useState } from "react"

export function Help({ showLabel = false }: { showLabel?: boolean }) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const id = useId()
  function close() {
    setOpen(false)
    const disclosure = trigger.current?.closest<HTMLDetailsElement>("details")
    const target =
      disclosure && !disclosure.open
        ? disclosure.querySelector<HTMLElement>("summary")
        : trigger.current
    target?.focus({ preventScroll: true })
  }
  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="share-button help-button"
        aria-label="Help"
        title="Help and things to know"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={id}
        onClick={(event) => {
          event.currentTarget
            .closest("header")
            ?.querySelectorAll<HTMLDetailsElement>("details[open]")
            .forEach((details) => {
              details.open = false
            })
          setOpen(true)
        }}
      >
        <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
          <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="1.8" />
          <path
            d="M9.5 9a2.5 2.5 0 0 1 5 .3c0 1.7-2.5 1.9-2.5 3.7m0 3v.1"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
          />
        </svg>
        {showLabel && <span>Help</span>}
      </button>
      {open && createPortal(<HelpDialog id={id} onClose={close} />, document.body)}
    </>
  )
}

function HelpDialog({ id, onClose }: { id: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const closeButton = useRef<HTMLButtonElement>(null)
  useMountEffect(() => {
    const element = dialog.current!
    element.showModal()
    closeButton.current?.focus({ preventScroll: true })
    return () => {
      if (element.open) element.close()
    }
  })
  function dismiss() {
    dialog.current?.close()
    onClose()
  }
  return (
    <dialog
      ref={dialog}
      id={id}
      className="help-dialog"
      aria-labelledby={`${id}-title`}
      onCancel={(event) => {
        event.preventDefault()
        dismiss()
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) {
          const bounds = event.currentTarget.getBoundingClientRect()
          if (
            event.clientX < bounds.left ||
            event.clientX > bounds.right ||
            event.clientY < bounds.top ||
            event.clientY > bounds.bottom
          )
            dismiss()
        }
      }}
    >
      <div className="help-dialog-header">
        <h2 id={`${id}-title`}>Help & things to know</h2>
        <ModalClose ref={closeButton} onClick={dismiss} label="Close help" />
      </div>
      <div className="help-dialog-body">
        <section>
          <h3>Follow an idea</h3>
          <p>
            Ask a question, then click an underlined concept to open a connected conversation. Ask
            follow-ups in any panel, or use the conversation map to revisit saved branches.
          </p>
        </section>
        <section>
          <h3>Choose your knowledge bases</h3>
          <p>
            The model always uses its general knowledge. Knowledge bases add supporting sources;
            they do not switch the model’s knowledge off. Leave the selection empty to use the model
            alone.
          </p>
          <p>
            Add or remove source chips to choose optional knowledge bases. In an exploration, the
            book button lets you apply changes to this branch or the entire conversation. Changes
            affect future answers and regenerations, not saved answers.
          </p>
        </section>
        <section>
          <h3>Recent articles</h3>
          <p>
            Recent Articles reflects material saved from available knowledge bases, not a complete
            live feed. Coverage and popularity depend on the source. Publication, sharing and
            collection dates are labeled separately.
          </p>
        </section>
        <section>
          <h3>Read sources critically</h3>
          <p>
            Numbered article citations open the saved excerpt. Hover over a dotted citation link to
            see when an excerpt wasn't matched. Uncited text may come from the model’s background
            knowledge. A citation is not a fact-check: whether a passage actually supports a claim
            is not independently verified.
          </p>
          <p>
            Knowledge bases vary in scope, freshness and reliability. Source links and matching
            passages do not guarantee that an answer is correct. Verify important claims with the
            original sources; the model may use general knowledge when no relevant supporting
            material is found.
          </p>
        </section>
        <section>
          <h3>Saved explorations & sharing</h3>
          <p>
            Keep this browser’s owner access to continue editing saved explorations. A read-only
            share link lets anyone with that link view its selected path or conversation; it does
            not grant editing access.
          </p>
          <p>
            Regenerating preserves older answer versions. Existing branches keep the parent
            explanation they were created from.
          </p>
        </section>
      </div>
    </dialog>
  )
}
