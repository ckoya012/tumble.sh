import { useRef, useState } from "react"
import { createSummary, fetchSummary, type LearningSummary } from "../../../shared/lib/api"
import { useMountEffect } from "../../../shared/lib/use-mount-effect"

type SummaryState = {
  phase: "loading" | "ready" | "generating"
  summary: LearningSummary | null
  error: string | null
}

/** Owns one keyed summary session; failed updates retain the saved summary. */
export function useSummary(
  explorationId: string,
  token: string,
  onGenerated: () => void,
): {
  summary: LearningSummary | null
  loading: boolean
  busy: boolean
  error: string | null
  generate: () => Promise<void>
} {
  const [state, setState] = useState<SummaryState>({ phase: "loading", summary: null, error: null })
  const request = useRef<AbortController | null>(null)

  useMountEffect(() => {
    void perform("loading")
    return () => {
      request.current?.abort()
      request.current = null
    }
  })

  async function perform(phase: "loading" | "generating") {
    if (request.current) return
    const controller = new AbortController()
    request.current = controller
    setState((current) => ({ ...current, phase, error: null }))
    try {
      const summary = await (phase === "loading" ? fetchSummary : createSummary)(
        explorationId,
        token,
        controller.signal,
      )
      if (controller.signal.aborted) return
      setState({ phase: "ready", summary, error: null })
      if (phase === "generating") onGenerated()
    } catch (cause) {
      if (!controller.signal.aborted)
        setState((current) => ({
          ...current,
          phase: "ready",
          error:
            cause instanceof Error
              ? cause.message
              : phase === "loading"
                ? "Couldn't load the saved summary."
                : "Couldn't create a summary. Try again.",
        }))
    } finally {
      if (request.current === controller) request.current = null
    }
  }

  return {
    summary: state.summary,
    loading: state.phase === "loading",
    busy: state.phase === "generating",
    error: state.error,
    generate: () => perform("generating"),
  }
}
