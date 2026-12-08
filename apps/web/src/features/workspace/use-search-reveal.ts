import { useCallback, useRef, useState } from "react"

export function useSearchReveal(
  nodeId: string,
  turnId: string | null | undefined,
  active: boolean,
  loaded: boolean,
) {
  const turnsRef = useRef<HTMLDivElement>(null)
  const key = JSON.stringify([nodeId, turnId])
  const [feedback, setFeedback] = useState<{
    key: string
    highlight: string | null
    missing: boolean
  } | null>(null)
  const bindTurns = useCallback(
    (list: HTMLDivElement | null) => {
      turnsRef.current = list
      if (!list || !turnId || !active || !loaded) return
      let timer: ReturnType<typeof setTimeout> | null = null
      function reveal() {
        if (!list) return
        const target = Array.from(list.querySelectorAll<HTMLElement>("[data-turn-id]")).find(
          (element) => element.dataset.turnId === turnId,
        )
        if (timer !== null) clearTimeout(timer)
        setFeedback({ key, highlight: target ? turnId! : null, missing: !target })
        if (!target) return
        // Only the answer list may scroll, never the document or branch viewport.
        list.scrollTop += target.getBoundingClientRect().top - list.getBoundingClientRect().top - 12
        target.focus({ preventScroll: true })
        timer = setTimeout(
          () =>
            setFeedback((current) =>
              current?.key === key ? { ...current, highlight: null } : current,
            ),
          4000,
        )
      }
      reveal()
      const repeated = (event: Event) => {
        const detail = (event as CustomEvent<{ nodeId: string; turnId: string }>).detail
        if (detail?.nodeId === nodeId && detail.turnId === turnId) reveal()
      }
      window.addEventListener("tumble:reveal-answer", repeated)
      return () => {
        window.removeEventListener("tumble:reveal-answer", repeated)
        if (timer !== null) clearTimeout(timer)
        turnsRef.current = null
      }
    },
    [nodeId, turnId, key, active, loaded],
  )
  return {
    turnsRef,
    bindTurns,
    searchHighlight:
      active && loaded && turnId && feedback?.key === key ? feedback.highlight : null,
    searchMissing: Boolean(active && loaded && turnId && feedback?.key === key && feedback.missing),
  }
}
