import { navigate } from "../../app/use-location"
import { roadmapCatalog, roadmapPath } from "./definitions/catalog"

/** Homepage and catalog link list; kept apart from RoadmapPages so the homepage stays light. */
export function RoadmapEntry({
  heading = true,
  title = "Roadmaps",
}: {
  heading?: boolean
  title?: string
}) {
  return (
    <section className="roadmap-entry" aria-label={title}>
      {heading && <h2>{title}</h2>}
      {heading && <p>Choose a project to follow or a subject to understand.</p>}
      {roadmapCatalog.map((roadmap) => (
        <a
          key={roadmap.id}
          href={roadmapPath(roadmap)}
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
            navigate(roadmapPath(roadmap))
          }}
        >
          <strong>{roadmap.title}</strong>
          <span>{roadmap.description}</span>
          <svg
            className="roadmap-entry-arrow"
            width="18"
            height="18"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.7"
            aria-hidden="true"
          >
            <path d="M5 12h14m-6-6 6 6-6 6" />
          </svg>
        </a>
      ))}
    </section>
  )
}
