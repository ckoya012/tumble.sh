import { useRef, useState } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import {
  fetchKnowledgeBases,
  updateKnowledgeBase,
  type KnowledgeBase,
  type KnowledgeBaseOption,
  type KnowledgeSettings,
} from "../../shared/lib/api"
import { knowledgeBaseName } from "./knowledge-base-options"

export function useKnowledgeBaseSettings(
  explorationId: string,
  token: string,
  onApplied: (settings: KnowledgeSettings, message: string) => void,
  onBusyChange: (busy: boolean) => void,
) {
  const [options, setOptions] = useState<KnowledgeBaseOption[] | null>(null)
  const [loading, setLoading] = useState(false)
  const [catalogError, setCatalogError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const mounted = useRef(true)
  const catalogRequest = useRef<AbortController | null>(null)
  const inFlight = useRef(false)
  useMountEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
      catalogRequest.current?.abort()
      onBusyChange(false)
    }
  })

  async function load() {
    if (options || catalogRequest.current) return
    const controller = new AbortController()
    catalogRequest.current = controller
    setLoading(true)
    setCatalogError(null)
    try {
      const result = await fetchKnowledgeBases(controller.signal)
      if (mounted.current && !controller.signal.aborted) setOptions(result)
    } catch (cause) {
      if (mounted.current && !controller.signal.aborted)
        setCatalogError(cause instanceof Error ? cause.message : "Could not load knowledge bases.")
    } finally {
      if (catalogRequest.current === controller) catalogRequest.current = null
      if (mounted.current && !controller.signal.aborted) setLoading(false)
    }
  }

  async function apply(
    selected: KnowledgeBase,
    scope: "branch" | "conversation",
    nodeId: string,
    nodeTitle: string,
  ) {
    if (inFlight.current || !mounted.current) return false
    inFlight.current = true
    setSaving(true)
    onBusyChange(true)
    try {
      const settings = await updateKnowledgeBase(
        explorationId,
        token,
        selected,
        scope === "branch" ? nodeId : undefined,
      )
      if (!mounted.current) return false
      const name = knowledgeBaseName(selected)
      onApplied(
        settings,
        scope === "branch"
          ? `${name} will be used for future answers in "${nodeTitle}".`
          : `${name} will be used for future answers throughout this conversation.`,
      )
      return true
    } finally {
      inFlight.current = false
      if (mounted.current) {
        setSaving(false)
        onBusyChange(false)
      }
    }
  }
  return { options, loading, saving, catalogError, load, apply }
}
