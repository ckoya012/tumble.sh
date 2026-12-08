import { useState } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { useMediaQuery } from "../../shared/lib/use-media-query"

type RoadmapView = "diagram" | "list"
export const roadmapViewKey = "tumble:roadmap:view"
export function readRoadmapView(): RoadmapView | null {
  try {
    const saved = window.localStorage.getItem(roadmapViewKey)
    return saved === "diagram" || saved === "list" ? saved : null
  } catch {
    return null
  }
}

export function useRoadmapView() {
  const compact = useMediaQuery("(max-width: 900px)")
  const [preferred, setPreferred] = useState(readRoadmapView)
  useMountEffect(() => {
    const refresh = (event: StorageEvent) => {
      if (event.key === null || event.key === roadmapViewKey) setPreferred(readRoadmapView())
    }
    window.addEventListener("storage", refresh)
    return () => window.removeEventListener("storage", refresh)
  })
  const view = preferred ?? (compact ? "list" : "diagram")
  function selectView(next: RoadmapView) {
    setPreferred(next)
    try {
      window.localStorage.setItem(roadmapViewKey, next)
    } catch {
      /* Explicit selection still works for this mounted page. */
    }
  }
  return { view, selectView }
}
