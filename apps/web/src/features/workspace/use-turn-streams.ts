import { requestErrorMessage } from "../../shared/lib/request-error-message"
import { beginTurnTiming, rekeyTurnTiming, turnTiming } from "../../shared/lib/latency"
import { preloadAnswerRenderer } from "../answers/answer-renderer"
import { useRef, useState, type Dispatch, type SetStateAction } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import {
  ApiRequestError,
  streamTurn,
  type Turn,
  type ConversationNode,
  type ExplorationData,
  type StreamEvent,
} from "../../shared/lib/api"
let temporaryTurn = 0
function patchTurn(
  data: ExplorationData,
  nodeId: string,
  turnId: string,
  update: (turn: Turn) => Turn,
): ExplorationData {
  return {
    ...data,
    nodes: data.nodes.map((node) =>
      node.id === nodeId
        ? { ...node, turns: node.turns.map((turn) => (turn.id === turnId ? update(turn) : turn)) }
        : node,
    ),
  }
}

export function useTurnStreams(
  explorationId: string,
  token: string | null,
  setData: Dispatch<SetStateAction<ExplorationData>>,
  onError: (message: string) => void,
) {
  const controllers = useRef(new Map<string, AbortController>())
  const [announcement, setAnnouncement] = useState("")
  const mounts = useRef(0)
  useMountEffect(() => {
    const mount = ++mounts.current
    const owned = controllers.current
    // Defer so a StrictMode replay (cleanup then setup) keeps the streams it owns.
    return () => {
      queueMicrotask(() => {
        if (mounts.current === mount) {
          for (const controller of owned.values()) controller.abort()
          owned.clear()
        }
      })
    }
  })
  function startTurn(node: ConversationNode, prompt: string, reviseId?: string) {
    if (!token || controllers.current.has(node.id)) return
    preloadAnswerRenderer()
    const controller = new AbortController()
    const previous = node.turns.find((turn) => turn.id === reviseId)
    const retryPending = reviseId?.startsWith("pending-")
    const remoteRevision = retryPending ? (previous?.revises_turn_id ?? undefined) : reviseId
    let turnId = retryPending ? reviseId! : `pending-${++temporaryTurn}`
    const requestKey =
      retryPending && previous?.request_key ? previous.request_key : crypto.randomUUID()
    const turn: Turn = {
      request_key: requestKey,
      revises_turn_id: remoteRevision,
      id: turnId,
      node_id: node.id,
      prompt,
      response: "",
      status: "running",
      generation_phase: "preparing",
      error: null,
      created_at: previous?.created_at ?? new Date().toISOString(),
      completed_at: null,
      optimistic_previous: previous?.optimistic_previous ?? (remoteRevision ? previous : undefined),
    }
    beginTurnTiming(turnId, !!remoteRevision)
    controllers.current.set(node.id, controller)
    setData((current) => ({
      ...current,
      nodes: current.nodes.map((candidate) =>
        candidate.id === node.id
          ? {
              ...candidate,
              turns: reviseId
                ? candidate.turns.map((previous) => (previous.id === reviseId ? turn : previous))
                : [...candidate.turns, turn],
            }
          : candidate,
      ),
    }))

    let savedTerminal = false
    const applyEvent = (event: StreamEvent) => {
      const currentId = turnId
      if (event.type === "snapshot") {
        savedTerminal = event.turn.status !== "running"
        rekeyTurnTiming(turnId, event.turn.id)
        turnId = event.turn.id
        setData((current) => patchTurn(current, node.id, currentId, () => event.turn))
        return
      }
      if (event.type === "start") {
        if (remoteRevision && previous)
          setData((current) => ({
            ...current,
            nodes: current.nodes.map((candidate) =>
              candidate.id === node.id
                ? {
                    ...candidate,
                    turns: candidate.turns.map((turn) =>
                      turn.created_at > previous.created_at
                        ? { ...turn, context_stale: true }
                        : turn,
                    ),
                  }
                : candidate,
            ),
          }))
        setAnnouncement(`Generating a response in "${node.title}".`)
        rekeyTurnTiming(turnId, event.turn_id)
        turnId = event.turn_id
        turnTiming(turnId, "sse_start")
        setData((current) =>
          patchTurn(current, node.id, currentId, (currentTurn) => ({
            ...currentTurn,
            id: event.turn_id,
            generation_phase: "generating",
            knowledge_base: event.knowledge_base,
            optimistic_previous: undefined,
            sources: event.sources ?? [],
            retrieval_status: event.retrieval_status ?? "not_requested",
          })),
        )
      } else if (event.type === "text" || event.type === "concept") {
        if (event.text) turnTiming(turnId, "first_content")
        const addition = event.type === "concept" ? `[[${event.text}]]` : event.text
        setData((current) =>
          patchTurn(current, node.id, currentId, (currentTurn) => ({
            ...currentTurn,
            response: currentTurn.response + addition,
          })),
        )
      } else if (event.type === "done") {
        turnTiming(turnId, "done")
        savedTerminal = true
        setAnnouncement(`Response complete in "${node.title}".`)
        setData((current) =>
          patchTurn(current, node.id, currentId, (currentTurn) => ({
            ...currentTurn,
            status: "completed",
            concept_annotations: event.concept_annotations,
            concept_annotation_status: event.concept_annotation_status,
            completed_at: new Date().toISOString(),
          })),
        )
      } else {
        turnTiming(turnId, "failed")
        savedTerminal = true
        setAnnouncement(`Generation stopped in "${node.title}".`)
        setData((current) =>
          patchTurn(current, node.id, currentId, (currentTurn) => ({
            ...currentTurn,
            status: "failed",
            error: event.message,
          })),
        )
      }
    }

    let pendingText = ""
    let frame: number | null = null
    function flushText() {
      if (!pendingText) return
      const text = pendingText
      pendingText = ""
      applyEvent({ type: "text", text })
    }
    function handle(event: StreamEvent) {
      if ((event.type === "text" || event.type === "concept") && event.text)
        turnTiming(turnId, "first_content")
      if (event.type === "text") {
        pendingText += event.text
        frame ??= window.requestAnimationFrame(() => {
          frame = null
          flushText()
        })
        return
      }
      flushText()
      applyEvent(event)
    }

    void streamTurn(
      explorationId,
      node.id,
      prompt,
      token,
      handle,
      controller.signal,
      remoteRevision,
      requestKey,
    )
      .catch((error: unknown) => {
        if (
          remoteRevision &&
          turnId.startsWith("pending-") &&
          previous &&
          error instanceof ApiRequestError &&
          error.status < 500
        ) {
          setData((current) =>
            patchTurn(current, node.id, turnId, () => previous.optimistic_previous ?? previous),
          )
          onError(error instanceof Error ? error.message : "Could not regenerate this answer.")
          return
        }
        const stopped = error instanceof DOMException && error.name === "AbortError"
        turnTiming(turnId, stopped ? "cancelled" : "failed")
        // A lost transport (including Stop) is not an authoritative saved status.
        // Flush before relinquishing ownership so polling cannot append old queued text
        // to a newer saved snapshot. Known attempts remain eligible for detached polling.
        flushText()
        if (savedTerminal) return
        if (!turnId.startsWith("pending-")) {
          setAnnouncement(`Checking the saved response in "${node.title}".`)
          return
        }
        setAnnouncement(
          `${stopped ? "Generation stopped" : "Generation failed"} in "${node.title}".`,
        )
        setData((current) =>
          patchTurn(current, node.id, turnId, (currentTurn) =>
            currentTurn.status === "running"
              ? {
                  ...currentTurn,
                  status: "failed",
                  error: stopped ? "Stopped by you." : requestErrorMessage(error),
                }
              : currentTurn,
          ),
        )
      })
      .finally(() => {
        if (frame !== null) window.cancelAnimationFrame(frame)
        flushText()
        controllers.current.delete(node.id)
        // A replayed running snapshot no longer owns a stream: trigger per-attempt polling.
        setData((current) => ({ ...current }))
      })
  }

  return { startTurn, controllers, announcement }
}
