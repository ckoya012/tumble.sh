import { useState } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { isExternalLink } from "../../shared/lib/external-links"
import {
  fetchArticleSuggestions,
  type ArticleSuggestion,
  type ArticleSuggestions,
} from "../../shared/lib/api"

function validItem(item: ArticleSuggestion) {
  return (
    item &&
    ((typeof item.id === "string" && item.id.length > 0 && typeof item.provider === "string") ||
      (typeof item.hn_id === "number" && Number.isSafeInteger(item.hn_id) && item.hn_id > 0)) &&
    typeof item.title === "string" &&
    item.title.length > 0 &&
    isExternalLink(item.article_url) &&
    (!item.discussion_url || isExternalLink(item.discussion_url)) &&
    Number.isFinite(Date.parse(item.shared_at))
  )
}
export function useArticleSuggestions() {
  const [report, setReport] = useState<ArticleSuggestions | null>(null)
  useMountEffect(() => {
    const controller = new AbortController()
    let active = true
    const deadline = window.setTimeout(() => controller.abort(), 22000)
    void fetchArticleSuggestions(controller.signal)
      .then((value) => {
        if (active)
          setReport(
            value &&
              Array.isArray(value.items) &&
              ["ready", "disabled", "unavailable"].includes(value.status)
              ? { ...value, items: value.items.filter(validItem).slice(0, 3) }
              : { status: "unavailable", items: [] },
          )
      })
      .catch(() => {
        if (active) setReport({ status: "unavailable", items: [] })
      })
      .finally(() => window.clearTimeout(deadline))
    return () => {
      active = false
      controller.abort()
      window.clearTimeout(deadline)
    }
  })

  return report
}
