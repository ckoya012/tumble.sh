import { useMountEffect } from "../lib/use-mount-effect"
import { ModalClose } from "./ModalClose"
import { useId, useRef, useState, type ReactNode } from "react"
import { createPortal } from "react-dom"

export function LearningDialog({
  label,
  title,
  children,
  className = "turn-action learning-trigger",
  icon,
  showLabel = true,
  beforeClose,
  dialogClassName,
}: {
  label: string
  title: string
  children: ReactNode
  className?: string
  icon?: ReactNode
  showLabel?: boolean
  beforeClose?: () => boolean
  dialogClassName?: string
}) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const id = useId()
  function close() {
    if (beforeClose && !beforeClose()) return
    setOpen(false)
  }
  function restoreFocus() {
    const disclosure = trigger.current?.closest<HTMLDetailsElement>("details")
    const target =
      disclosure && !disclosure.open
        ? disclosure.querySelector<HTMLElement>("summary")
        : trigger.current
    if (target?.isConnected) target.focus({ preventScroll: true })
  }
  return (
    <>
      <button
        ref={trigger}
        className={className}
        type="button"
        aria-label={label}
        title={label}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => {
          const disclosure = trigger.current?.closest<HTMLDetailsElement>("details")
          if (disclosure) disclosure.open = false
          setOpen(true)
        }}
      >
        {icon}
        {showLabel && <span>{label}</span>}
      </button>
      {open &&
        createPortal(
          <Dialog
            id={id}
            title={title}
            onClose={close}
            onAfterClose={restoreFocus}
            className={dialogClassName}
          >
            {children}
          </Dialog>,
          document.body,
        )}
    </>
  )
}
function Dialog({
  id,
  title,
  children,
  onClose,
  onAfterClose,
  className,
}: {
  id: string
  title: string
  children: ReactNode
  onClose: () => void
  onAfterClose: () => void
  className?: string
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  useMountEffect(() => {
    const element = dialog.current!
    element.showModal()
    element.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll: true })
    return () => {
      // Background controls remain inert until the native modal leaves the top layer.
      if (element.open) element.close()
      onAfterClose()
    }
  })
  return (
    <dialog
      ref={dialog}
      id={id}
      className={`learning-dialog${className ? ` ${className}` : ""}`}
      aria-labelledby={`${id}-title`}
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
    >
      <header>
        <h2 id={`${id}-title`}>{title}</h2>
        <ModalClose onClick={onClose} label="Close learning activity" />
      </header>
      <div className="learning-dialog-body">{children}</div>
    </dialog>
  )
}
