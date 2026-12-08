import { sectionBranchPaths, topicBranchSlot } from "./roadmap-diagram-layout"
import { useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react"
import type { Roadmap, RoadmapSection, RoadmapTopic } from "./definitions/schema"
import { readTopicProgress } from "./roadmap-storage"

interface Drawing {
  width: number
  height: number
  paths: string[]
}
const canvasWidth = 1000
export function clampDiagramZoom(value: number) {
  return Math.min(150, Math.max(50, Math.round(value)))
}
export function fitDiagramWidth(available: number) {
  return clampDiagramZoom(((available - 24) / canvasWidth) * 100)
}

/** Decorative edges follow actual HTML bounds, including wrapped labels and recovery messages. */
function useDiagramDrawing(
  canvas: React.RefObject<HTMLDivElement | null>,
  layoutKey: string,
  zoom: number,
) {
  const [drawing, setDrawing] = useState<Drawing>({ width: canvasWidth, height: 1, paths: [] })
  const signature = useRef("")
  useLayoutEffect(() => {
    const element = canvas.current
    if (!element) return
    function measure() {
      if (!element) return
      const bounds = element.getBoundingClientRect()
      const scale = bounds.width / element.offsetWidth || 1
      const rect = (node: Element) => {
        const box = node.getBoundingClientRect()
        return {
          left: (box.left - bounds.left) / scale,
          right: (box.right - bounds.left) / scale,
          top: (box.top - bounds.top) / scale,
          bottom: (box.bottom - bounds.top) / scale,
          cx: (box.left + box.width / 2 - bounds.left) / scale,
          cy: (box.top + box.height / 2 - bounds.top) / scale,
        }
      }
      const paths: string[] = []
      let previous: ReturnType<typeof rect> | null = null
      for (const section of element.querySelectorAll<HTMLElement>("[data-diagram-section]")) {
        const anchor = section.querySelector("[data-diagram-anchor]")
        if (!anchor) continue
        const source = rect(anchor)
        if (previous) paths.push(`M${previous.cx},${previous.bottom} V${source.top}`)
        previous = source
        const targets = [...section.querySelectorAll("[data-diagram-topic]")]
          .filter((topic) => !topic.closest("[hidden]"))
          .map(rect)
        paths.push(...sectionBranchPaths(source, targets))
      }
      const next = { width: element.offsetWidth, height: element.offsetHeight, paths }
      const nextSignature = JSON.stringify(next)
      if (signature.current !== nextSignature) {
        signature.current = nextSignature
        setDrawing(next)
      }
    }
    measure()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    for (const node of element.querySelectorAll("[data-diagram-anchor], [data-diagram-topic]"))
      observer.observe(node)
    return () => observer.disconnect()
  }, [canvas, layoutKey, zoom])
  return drawing
}

export function RoadmapDiagram({
  roadmap,
  sections,
  searching,
  renderTopic,
}: {
  roadmap: Roadmap
  sections: RoadmapSection[]
  searching: boolean
  renderTopic: (section: RoadmapSection, topic: RoadmapTopic) => ReactNode
}) {
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set())
  const [zoom, setZoom] = useState(100)
  const viewport = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLDivElement>(null)
  const id = useId()
  useLayoutEffect(() => {
    // Start with the complete width on desktop; retain readable zoom and native panning on phones.
    setZoom(Math.min(100, fitDiagramWidth(viewport.current?.clientWidth ?? canvasWidth)))
  }, [])
  const layoutKey = sections
    .map(
      (section) =>
        `${section.id}:${section.topics.map((topic) => topic.id).join(",")}:${!searching && collapsed.has(section.id)}`,
    )
    .join("|")
  const drawing = useDiagramDrawing(canvas, layoutKey, zoom)
  const scale = zoom / 100
  const allCollapsed = sections.every((section) => collapsed.has(section.id))
  const allExpanded = sections.every((section) => !collapsed.has(section.id))

  function changeZoom(next: number) {
    setZoom(clampDiagramZoom(next))
  }
  function fitWidth() {
    changeZoom(fitDiagramWidth(viewport.current?.clientWidth ?? canvasWidth))
    if (viewport.current) viewport.current.scrollLeft = 0
  }

  return (
    <section className="roadmap-diagram" aria-label="Roadmap diagram">
      <div className="roadmap-diagram-toolbar" role="group" aria-label="Diagram controls">
        <button
          type="button"
          disabled={searching || allExpanded}
          onClick={() => setCollapsed(new Set())}
        >
          Expand all
        </button>
        <button
          type="button"
          disabled={searching || allCollapsed}
          onClick={() => setCollapsed(new Set(sections.map((section) => section.id)))}
        >
          Collapse all
        </button>
        <div className="roadmap-diagram-zoom" role="group" aria-label="Diagram zoom">
          <button
            type="button"
            aria-label="Zoom out"
            disabled={zoom <= 50}
            onClick={() => changeZoom(zoom - 10)}
          >
            <svg
              width="18"
              height="18"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              aria-hidden="true"
            >
              <path d="M5 12h14" />
            </svg>
          </button>
          <output aria-live="polite" aria-label="Zoom level">
            {zoom}%
          </output>
          <button
            type="button"
            aria-label="Zoom in"
            disabled={zoom >= 150}
            onClick={() => changeZoom(zoom + 10)}
          >
            <svg
              width="18"
              height="18"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              aria-hidden="true"
            >
              <path d="M5 12h14M12 5v14" />
            </svg>
          </button>
          <button type="button" onClick={() => changeZoom(100)}>
            Reset zoom
          </button>
          <button type="button" onClick={fitWidth}>
            Fit width
          </button>
        </div>
      </div>
      <div
        ref={viewport}
        className="roadmap-diagram-viewport"
        tabIndex={0}
        role="region"
        aria-label={`Scrollable "${roadmap.title}" diagram`}
      >
        <div
          className="roadmap-diagram-sizer"
          style={{ width: canvasWidth * scale, height: drawing.height * scale }}
        >
          <div
            ref={canvas}
            className="roadmap-diagram-canvas"
            style={{ transform: `scale(${scale})`, "--roadmap-scale": scale } as CSSProperties}
          >
            <svg
              className="roadmap-diagram-edges"
              width={drawing.width}
              height={drawing.height}
              aria-hidden="true"
              focusable="false"
            >
              {drawing.paths.map((path, index) => (
                <path key={index} d={path} />
              ))}
            </svg>
            {sections.map((section) => {
              const hidden = !searching && collapsed.has(section.id)
              const completed = section.topics.filter(
                (topic) => readTopicProgress(roadmap, topic.id)?.status === "completed",
              ).length
              return (
                <section
                  key={section.id}
                  className="roadmap-diagram-section"
                  data-diagram-section={section.id}
                  aria-labelledby={`${id}-${section.id}-heading`}
                >
                  <div className="roadmap-diagram-section-node" data-diagram-anchor>
                    <h2 id={`${id}-${section.id}-heading`}>
                      <button
                        type="button"
                        disabled={searching}
                        aria-expanded={!hidden}
                        aria-controls={`${id}-${section.id}-topics`}
                        aria-label={`${hidden ? "Show topics in" : "Hide topics in"} "${section.title}"`}
                        aria-describedby={`${id}-${section.id}-description`}
                        onClick={() =>
                          setCollapsed((current) => {
                            const next = new Set(current)
                            if (next.has(section.id)) next.delete(section.id)
                            else next.add(section.id)
                            return next
                          })
                        }
                      >
                        <span>
                          <span>{section.title}</span>
                          <span
                            className="roadmap-section-description"
                            id={`${id}-${section.id}-description`}
                          >
                            {" "}
                            {section.objective}
                          </span>
                        </span>
                        <span className="roadmap-branch-toggle">
                          <svg
                            width="18"
                            height="18"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.7"
                            strokeLinecap="round"
                            aria-hidden="true"
                          >
                            <path d={hidden ? "M5 12h14M12 5v14" : "M5 12h14"} />
                          </svg>
                          <span>{hidden ? "Show topics" : "Hide topics"}</span>
                        </span>
                      </button>
                    </h2>
                    <p>
                      {section.topics.length} topics · {completed} completed
                    </p>
                  </div>
                  <div
                    id={`${id}-${section.id}-topics`}
                    hidden={hidden}
                    className="roadmap-diagram-branch"
                  >
                    <ul>
                      {section.topics.map((topic, index) => {
                        const slot = topicBranchSlot(index, section.topics.length)
                        return (
                          <li
                            key={topic.id}
                            data-diagram-topic={topic.id}
                            data-completed={
                              readTopicProgress(roadmap, topic.id)?.status === "completed" ||
                              undefined
                            }
                            style={{ gridColumn: slot.column, gridRow: slot.row }}
                          >
                            {renderTopic(section, topic)}
                          </li>
                        )
                      })}
                    </ul>
                  </div>
                </section>
              )
            })}
          </div>
        </div>
      </div>
    </section>
  )
}
