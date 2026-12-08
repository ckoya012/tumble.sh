import { requestErrorMessage } from "../../shared/lib/request-error-message"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { RoadmapTopicActions } from "./RoadmapTopicActions"
import { RoadmapEntry } from "./RoadmapEntry"
import { RoadmapDiagram } from "./RoadmapDiagram"
import { useRoadmapView } from "./roadmap-view"
import { useRef, useState } from "react"
import { createExploration } from "../../shared/lib/api"
import { preloadAnswerRenderer } from "../answers/answer-renderer"
import { rememberFreshExploration } from "../workspace/fresh-exploration"
import { explorationPath, pendingStarts } from "../../app/navigation"
import { readWriteToken, rememberExploration, rememberToken } from "../../shared/lib/storage"
import { navigate } from "../../app/use-location"
import { roadmapTopics, roadmapPrompt } from "./definitions/catalog"
import type { Roadmap, RoadmapTopic } from "./definitions/schema"
import {
  hasVolatileRoadmapProgress,
  readTopicProgress,
  roadmapChangedEvent,
  saveTopicProgress,
} from "./roadmap-storage"

function useRoadmapRefresh() {
  const [, refresh] = useState(0)
  useMountEffect(() => {
    const update = () => refresh((value) => value + 1)
    window.addEventListener(roadmapChangedEvent, update)
    window.addEventListener("storage", update)
    return () => {
      window.removeEventListener(roadmapChangedEvent, update)
      window.removeEventListener("storage", update)
    }
  })
}

export function Roadmaps({ roadmap }: { roadmap?: Roadmap }) {
  useRoadmapRefresh()
  const { view, selectView } = useRoadmapView()
  const [query, setQuery] = useState("")
  const [busy, setBusy] = useState<string | null>(null)
  const lock = useRef(false)
  const mounted = useRef(true)
  useMountEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  })
  const [error, setError] = useState<{ topic: string; message: string } | null>(null)
  const [volatile, setVolatile] = useState(false)
  const topics = roadmap ? roadmapTopics(roadmap) : []
  const completed = topics.filter(
    (topic) => roadmap && readTopicProgress(roadmap, topic.id)?.status === "completed",
  ).length
  const filtered = (roadmap?.sections ?? [])
    .map((section) => ({
      ...section,
      topics: section.topics.filter((topic) =>
        `${section.title} ${topic.title}`.toLowerCase().includes(query.trim().toLowerCase()),
      ),
    }))
    .filter((section) => section.topics.length)

  async function openTopic(topic: RoadmapTopic) {
    if (!roadmap || lock.current) return
    const progress = readTopicProgress(roadmap, topic.id)
    if (progress?.explorationId && progress.nodeId) {
      if (!readWriteToken(progress.explorationId)) {
        setError({
          topic: topic.id,
          message:
            "The owner access for this conversation is missing. Recover access from the homepage, or use Start a new conversation below.",
        })
        return
      }
      navigate(explorationPath(progress.explorationId, progress.nodeId))
      return
    }
    lock.current = true
    setBusy(topic.id)
    setError(null)
    try {
      preloadAnswerRenderer()
      const prompt = roadmapPrompt(roadmap, topic)
      const created = await createExploration(
        `${roadmap.title}: ${topic.title}`,
        undefined,
        "general",
        {
          roadmap_id: roadmap.id,
          version: roadmap.version,
          topic_id: topic.id,
        },
      )
      rememberToken(created.exploration_id, created.write_token)
      rememberExploration({
        explorationId: created.exploration_id,
        nodeId: created.root_node_id,
        title: `${roadmap.title}: ${topic.title}`,
      })
      if (created.roadmap_context !== true) {
        throw new Error(
          "Roadmap guidance needs the updated API. Restart the API and try again. The empty chat is kept in saved history.",
        )
      }
      const persisted = saveTopicProgress(roadmap, topic.id, {
        status: progress?.status ?? "started",
        explorationId: created.exploration_id,
        nodeId: created.root_node_id,
      })
      if (mounted.current) setVolatile(!persisted)
      // A late response may save the link, but must not hijack navigation after leaving the roadmap.
      if (!mounted.current) return
      rememberFreshExploration(created)
      pendingStarts.set(created.root_node_id, prompt)
      navigate(explorationPath(created.exploration_id, created.root_node_id))
    } catch (cause) {
      if (mounted.current) setError({ topic: topic.id, message: requestErrorMessage(cause) })
    } finally {
      lock.current = false
      if (mounted.current) setBusy(null)
    }
  }

  function renderTopic(topic: RoadmapTopic) {
    if (!roadmap) return null
    const progress = readTopicProgress(roadmap, topic.id)
    const isCompleted = progress?.status === "completed"
    return (
      <>
        <div className="roadmap-topic-row">
          <button
            type="button"
            className="roadmap-topic"
            disabled={busy !== null}
            aria-busy={busy === topic.id || undefined}
            aria-label={`${progress?.explorationId ? "Continue learning about" : "Explore"} "${topic.title}"`}
            aria-describedby={`roadmap-goal-${topic.id.replace("/", "-")}`}
            onClick={() => void openTopic(topic)}
          >
            <span>
              <span>{topic.title}</span>
              <span
                className="roadmap-topic-objective"
                id={`roadmap-goal-${topic.id.replace("/", "-")}`}
              >
                {topic.description}
              </span>
            </span>
          </button>
          <div className="roadmap-topic-footer">
            <small className="roadmap-topic-status">
              {busy === topic.id
                ? "Starting…"
                : isCompleted
                  ? "Completed"
                  : progress
                    ? "Started"
                    : "Not started"}
            </small>
            <RoadmapTopicActions
              title={topic.title}
              completed={isCompleted}
              linked={Boolean(progress?.explorationId)}
              disabled={busy !== null}
              onToggleComplete={() =>
                setVolatile(
                  !saveTopicProgress(roadmap, topic.id, {
                    ...progress,
                    status: isCompleted ? "started" : "completed",
                  }),
                )
              }
              onReset={() => {
                setVolatile(
                  !saveTopicProgress(roadmap, topic.id, { status: progress?.status ?? "started" }),
                )
                setError(null)
              }}
            />
          </div>
        </div>
        {error?.topic === topic.id && (
          <div className="roadmap-topic-error">
            <p role="alert">{error.message}</p>
            {progress?.explorationId && (
              <button
                type="button"
                onClick={() => {
                  setVolatile(!saveTopicProgress(roadmap, topic.id, { status: progress.status }))
                  setError(null)
                }}
              >
                Start a new conversation
              </button>
            )}
          </div>
        )}
      </>
    )
  }

  return (
    <main className={`roadmap-page${roadmap ? " roadmap-page-detail" : ""}`} id="main">
      {!roadmap ? (
        <>
          <h1>Roadmaps</h1>
          <p>Choose a curriculum, then explore each topic through conversation.</p>
          <RoadmapEntry heading={false} />
        </>
      ) : (
        <>
          <header className="roadmap-intro">
            <h1>{roadmap.title}</h1>
            <p>{roadmap.description}</p>
            <p className="roadmap-progress" role="status">
              {completed} of {topics.length} topics completed
            </p>
            {(volatile || hasVolatileRoadmapProgress()) && (
              <p role="alert">
                Browser storage is unavailable. Changes will only last in this tab.
              </p>
            )}
          </header>
          <div className="roadmap-controls">
            <label className="roadmap-search">
              Find a topic
              <input
                type="search"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="Search topics or sections"
              />
            </label>
            <div className="roadmap-view-switch" role="group" aria-label="Roadmap view">
              <button
                type="button"
                aria-pressed={view === "diagram"}
                onClick={() => selectView("diagram")}
              >
                Diagram
              </button>
              <button
                type="button"
                aria-pressed={view === "list"}
                onClick={() => selectView("list")}
              >
                List
              </button>
            </div>
          </div>
          {!filtered.length ? (
            <p role="status">No topics match your search. Try another term.</p>
          ) : view === "diagram" ? (
            <RoadmapDiagram
              roadmap={roadmap}
              sections={filtered}
              searching={Boolean(query.trim())}
              renderTopic={(_section, topic) => renderTopic(topic)}
            />
          ) : (
            <div className="roadmap-sections">
              {filtered.map((section) => (
                <details
                  key={`${section.id}:${Boolean(query.trim())}`}
                  open={query.trim() || section.id === roadmap.sections[0].id ? true : undefined}
                  className="roadmap-section"
                >
                  <summary>
                    <h2>
                      <span>{section.title}</span>
                      <span className="roadmap-section-description"> {section.objective}</span>
                    </h2>
                    <span>{section.topics.length} topics</span>
                  </summary>
                  <div className="roadmap-section-body">
                    <ul>
                      {section.topics.map((topic) => (
                        <li
                          key={topic.id}
                          data-completed={
                            readTopicProgress(roadmap, topic.id)?.status === "completed" ||
                            undefined
                          }
                        >
                          {renderTopic(topic)}
                        </li>
                      ))}
                    </ul>
                  </div>
                </details>
              ))}
            </div>
          )}
        </>
      )}
    </main>
  )
}
