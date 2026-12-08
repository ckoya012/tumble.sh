import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { Button } from "@ui-sdk/react/button"
import { useRef, useState } from "react"
import { AnswerActionIcon } from "./AnswerActionIcon"

export function CopyAnswer({
  response,
  kind = "answer",
}: {
  response: string
  kind?: "answer" | "prompt"
}) {
  const [copied, setCopied] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const pending = useRef(false)
  const mounted = useRef(true)
  useMountEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
      if (timer.current) clearTimeout(timer.current)
    }
  })
  async function copy() {
    if (pending.current) return
    pending.current = true
    try {
      if (!navigator.clipboard?.writeText)
        throw new Error(`Clipboard unavailable. Select the ${kind} to copy it manually.`)
      await navigator.clipboard.writeText(response)
      if (!mounted.current) return
      setError(null)
      setCopied(true)
      if (timer.current) clearTimeout(timer.current)
      timer.current = setTimeout(() => setCopied(false), 2000)
    } catch {
      if (mounted.current) {
        setCopied(false)
        setError(`Couldn't copy. Try again or select the ${kind} to copy manually.`)
      }
    } finally {
      pending.current = false
    }
  }
  const label = copied ? "Copied" : error ? `Retry copying ${kind}` : `Copy ${kind}`
  return (
    <div className="copy-action">
      <Button
        type="button"
        className="turn-action copy-answer"
        onClick={() => void copy()}
        aria-label={label}
        title={label}
        data-copied={copied || undefined}
      >
        <AnswerActionIcon name={copied ? "check" : "copy"} />
      </Button>
      <span className="sr-only" role="status">
        {copied ? `${kind === "prompt" ? "Prompt" : "Answer"} copied to clipboard.` : ""}
      </span>
      {error && (
        <p className="copy-error" role="alert">
          {error}
        </p>
      )}
    </div>
  )
}
