import {
  useCallback,
  useEffectEvent,
  useSyncExternalStore,
  type Dispatch,
  type SetStateAction,
} from "react"
import type { ConversationNode, ExplorationData, Turn } from "../../shared/lib/api"
import { pendingStarts } from "../../app/navigation"
import { roadmapInitialPrompt } from "../roadmaps/roadmap-storage"
import { useTurnStreams } from "./use-turn-streams"
import { usePolledTurns } from "./use-polled-turns"
import { useVisiblePanelTurns } from "./use-visible-panel-turns"

const unchanged = () => 0

export function useWorkspaceTurns(
  data: ExplorationData,
  setData: Dispatch<SetStateAction<ExplorationData>>,
  activeId: string,
  visiblePath: ConversationNode[],
  token: string | null,
  share: string | null,
  knowledgeSaving: boolean,
  onError: (message: string) => void,
) {
  const {
    startTurn: startStream,
    controllers,
    announcement,
  } = useTurnStreams(data.exploration.id, token, setData, onError)
  function startTurn(node: ConversationNode, prompt: string, reviseId?: string) {
    if (!knowledgeSaving) startStream(node, prompt, reviseId)
  }
  const panels = useVisiblePanelTurns(
    data.exploration.id,
    data.nodes,
    visiblePath.map((node) => node.id),
    token,
    share,
    setData,
  )
  const root = data.nodes.find((node) => node.id === data.exploration.root_node_id)
  // Metadata alone is not proof of an empty root; wait for saved history first.
  const rootStartable =
    !share &&
    data.can_write &&
    !!root &&
    root.turns_loaded !== false &&
    root.turns.length === 0 &&
    activeId === root.id &&
    !controllers.current.has(root.id) &&
    !knowledgeSaving &&
    !!token
  const startRoot = useEffectEvent(() => {
    // StrictMode replays the subscription; the first start already owns the root stream.
    if (!root || controllers.current.has(root.id)) return
    startStream(
      root,
      pendingStarts.get(root.id) ??
        roadmapInitialPrompt(data.exploration.id) ??
        data.exploration.title,
    )
    pendingStarts.delete(root.id)
  })
  const subscribeRootStart = useCallback(() => {
    if (rootStartable) startRoot()
    return () => {}
  }, [rootStartable])
  useSyncExternalStore(subscribeRootStart, unchanged)

  const detachedKey = JSON.stringify(
    data.nodes.flatMap((node) =>
      controllers.current.has(node.id)
        ? []
        : node.turns
            .filter((turn) => turn.status === "running")
            .map((turn) => ({ node: node.id, turn: turn.id })),
    ),
  )
  const mergeDetached = useCallback(
    (old: Turn, fresh: Turn, nodeId: string) => (controllers.current.has(nodeId) ? old : fresh),
    [controllers],
  )
  usePolledTurns(detachedKey, data.exploration.id, token, share, setData, null, mergeDetached)

  const annotationKey = JSON.stringify(
    visiblePath.flatMap((node) =>
      node.turns
        .filter(
          (turn) => turn.status === "completed" && turn.concept_annotation_status === "pending",
        )
        .map((turn) => ({ node: node.id, turn: turn.id })),
    ),
  )
  usePolledTurns(annotationKey, data.exploration.id, token, share, setData, 35000, mergeAnnotations)
  return {
    startTurn,
    controllers,
    announcement,
    panelErrors: panels.errors,
    retryPanels: panels.retry,
  }
}

function mergeAnnotations(old: Turn, fresh: Turn) {
  return old.status === "completed"
    ? {
        ...old,
        concept_annotations: fresh.concept_annotations,
        concept_annotation_status: fresh.concept_annotation_status,
      }
    : old
}
