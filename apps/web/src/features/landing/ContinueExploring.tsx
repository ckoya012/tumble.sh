import { explorationPath } from "../../app/navigation"
import { navigate } from "../../app/use-location"
import { useRecentExplorations } from "../../shared/lib/use-storage-state"

/** Resume up to three explorations from the same browser history used by navigation. */
export function ContinueExploring() {
  const recent = useRecentExplorations().slice(0, 3)
  if (!recent.length) return null

  return (
    <section className="continue-exploring" aria-labelledby="continue-exploring-title">
      <h2 id="continue-exploring-title">Continue exploring</h2>
      <ul className="exploration-cards">
        {recent.map((item) => (
          <li key={item.explorationId}>
            <a
              href={explorationPath(item.explorationId, item.nodeId)}
              onClick={(event) => {
                if (
                  event.button !== 0 ||
                  event.metaKey ||
                  event.ctrlKey ||
                  event.shiftKey ||
                  event.altKey
                )
                  return
                event.preventDefault()
                navigate(explorationPath(item.explorationId, item.nodeId))
              }}
            >
              {item.title}
            </a>
          </li>
        ))}
      </ul>
    </section>
  )
}
