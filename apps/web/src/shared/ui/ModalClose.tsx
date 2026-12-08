import type { ComponentProps } from "react"

type Props = Omit<ComponentProps<"button">, "children" | "aria-label" | "title"> & { label: string }
export function ModalClose({ label, className, ...props }: Props) {
  return (
    <button
      {...props}
      type="button"
      className={`modal-close${className ? ` ${className}` : ""}`}
      aria-label={label}
      title={label}
    >
      <svg
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="m6 6 12 12M6 18 18 6" />
      </svg>
    </button>
  )
}
