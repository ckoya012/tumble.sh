import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { ModalClose } from "../../shared/ui/ModalClose"
import { useRef } from "react"

interface Props {
  title: string
  localOnly: boolean
  pending: boolean
  error: string | null
  onCancel: () => void
  onConfirm: () => void
}

export function DeleteChatDialog({ title, localOnly, pending, error, onCancel, onConfirm }: Props) {
  const dialogRef = useRef<HTMLDialogElement>(null)
  const cancelRef = useRef<HTMLButtonElement>(null)

  useMountEffect(() => {
    const dialog = dialogRef.current!
    dialog.showModal()
    cancelRef.current?.focus()
    return () => {
      dialog.close()
    }
  })

  return (
    <dialog
      ref={dialogRef}
      className="delete-chat-dialog"
      aria-labelledby="delete-chat-title"
      aria-describedby="delete-chat-description"
      aria-busy={pending || undefined}
      onCancel={(event) => {
        event.preventDefault()
        if (!pending) onCancel()
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget && !pending) onCancel()
      }}
    >
      <header className="delete-chat-header">
        <h2 id="delete-chat-title">
          {localOnly ? "Remove saved link?" : "Delete this exploration?"}
        </h2>
        <ModalClose label="Close deletion confirmation" disabled={pending} onClick={onCancel} />
      </header>
      <div className="delete-chat-content">
        <p className="delete-chat-topic">{title}</p>
        <p id="delete-chat-description">
          {localOnly
            ? "This removes the saved link from this browser only. Without write access, the exploration itself will not be deleted."
            : "All answers, branches and shared links will be permanently deleted. This cannot be undone."}
        </p>
        {error && (
          <p className="delete-chat-error" role="alert">
            {error}
          </p>
        )}
        <div className="delete-chat-actions">
          <button
            ref={cancelRef}
            type="button"
            className="delete-chat-cancel"
            disabled={pending}
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="button"
            className="delete-chat-confirm"
            disabled={pending}
            onClick={onConfirm}
          >
            {pending ? "Deleting…" : localOnly ? "Remove link" : "Delete exploration"}
          </button>
        </div>
      </div>
    </dialog>
  )
}
