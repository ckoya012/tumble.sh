import { requestErrorMessage } from "../../shared/lib/request-error-message"
import { useDismissal } from "../../shared/lib/use-dismissal"
import { useTransientState } from "../../shared/lib/use-transient-state"
import { useOwnerToken, useRememberedExploration } from "../../shared/lib/use-storage-state"
import { useRoadmapConversation } from "../roadmaps/use-roadmap-conversation"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { preloadAnswerRenderer } from "../answers/answer-renderer"
import { createPortal } from "react-dom"
import { useMediaQuery } from "../../shared/lib/use-media-query"
import { Help } from "../../shared/ui/Help"
import { useCallback, useId, useLayoutEffect, useMemo, useRef, useState } from "react"
import {
  createChild,
  createShare,
  listShares,
  revokeShare,
  type ShareListing,
  type ConversationNode,
  type ExplorationData,
  type KnowledgeSettings,
  type ShareScope,
} from "../../shared/lib/api"
import { ConversationBreadcrumbs } from "./ConversationBreadcrumbs"
import { rememberExploration } from "../../shared/lib/storage"
import { useExploration } from "./use-exploration"
import { navigate } from "../../app/use-location"
import { Brand, explorationPath, type Route, normalizeTitle } from "../../app/navigation"
import { ConversationPanel, type NodeOutline } from "./ConversationPanel"
import { useWorkspaceTurns } from "./use-workspace-turns"
import { useWorkspaceRefresh } from "./use-workspace-refresh"
import { useKeyboardViewport } from "./use-keyboard-viewport"
import { KnowledgeBasePicker } from "../knowledge-bases/KnowledgeBasePicker"
import { ConversationMap } from "./ConversationMap"

function LoadingWorkspace() {
  return (
    <div className="state-shell">
      <Brand />
      <div className="state-card" role="status">
        <span className="survey-mark" aria-hidden="true" />
        <p>Loading your questions…</p>
      </div>
    </div>
  )
}

function WorkspaceError({ message }: { message: string }) {
  return (
    <div className="state-shell">
      <Brand />
      <main className="state-card" role="alert">
        <h1>This conversation could not be opened.</h1>
        <p>{message}</p>
        <button className="primary-button" onClick={() => navigate("/")}>
          Return to Home
        </button>
      </main>
    </div>
  )
}

function pathTo<T extends NodeOutline>(nodes: readonly T[], activeId: string, rootId: string) {
  const byId = new Map(nodes.map((node) => [node.id, node]))
  const path: T[] = []
  const seen = new Set<string>()
  let current = byId.get(activeId) ?? byId.get(rootId)
  while (current && !seen.has(current.id)) {
    path.unshift(current)
    seen.add(current.id)
    current = current.parent_id ? byId.get(current.parent_id) : undefined
  }
  return path
}

function Workspace({
  initial,
  route,
  token,
}: {
  initial: ExplorationData
  route: Route
  token: string | null
}) {
  const [data, setData] = useState(() => ({
    ...initial,
    nodes: initial.nodes.map((node) => ({ ...node, turns: node.turns ?? [] })),
  }))
  const mobile = useMediaQuery("(max-width: 900px)")
  const moreMenu = useRef<HTMLDetailsElement>(null)
  useDismissal({
    open: mobile,
    boundaries: [moreMenu],
    onClose: () => moreMenu.current?.removeAttribute("open"),
    onEscape: () => {
      if (moreMenu.current?.open) {
        moreMenu.current.removeAttribute("open")
        moreMenu.current.querySelector<HTMLElement>("summary")?.focus()
      }
    },
  })
  const [mapOpen, setMapOpen] = useState(false)
  const mapId = useId()
  const mapTrigger = useRef<HTMLButtonElement>(null)
  const mapReturnFocus = useRef<HTMLElement | null>(null)
  const [knowledgeSaving, setKnowledgeSaving] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const [toastFeedback, setToastFeedback] = useTransientState<{ message: string } | null>(
    null,
    2500,
  )
  const noticeRetry = useRef<(() => void) | null>(null)
  const [shares, setShares] = useState<ShareListing[] | null>(null)
  const branching = useRef(new Set<string>())
  const focusRequested = useRef<string | null>(null)
  const roadmapConversation = useRoadmapConversation(
    !route.share && data.can_write && token ? data.exploration.id : null,
  )
  const activePath = pathTo(data.nodes, route.nodeId, data.exploration.root_node_id)
  const activeId = activePath.at(-1)?.id ?? data.exploration.root_node_id
  // Keep the complete path in breadcrumbs, but show only the current node and its parent.
  const visiblePath = activePath.slice(-2)
  const activeNode = activePath.at(-1)
  const currentKnowledge =
    activeNode?.knowledge_base ?? data.exploration.knowledge_base ?? "general"
  // Streamed text replaces node objects on every frame; titles and links change only on navigation or branching.
  const outlineKey = JSON.stringify(
    data.nodes.map(({ id, parent_id, title }) => ({ id, parent_id, title })),
  )
  const outline = useMemo(() => JSON.parse(outlineKey) as NodeOutline[], [outlineKey])
  const pathOutline = useMemo(
    () => pathTo(outline, route.nodeId, data.exploration.root_node_id),
    [outline, route.nodeId, data.exploration.root_node_id],
  )
  const [previousTrail, setPreviousTrail] = useState(() => activePath.map((node) => node.id))
  const trail =
    !previousTrail.includes(activeId) || activePath.length > previousTrail.length
      ? activePath.map((node) => node.id)
      : previousTrail
  if (trail !== previousTrail) setPreviousTrail(trail)
  const trailIndex = trail.indexOf(activeId)

  function goToNode(nodeId: string) {
    if (data.can_write && !route.share)
      rememberExploration({
        explorationId: data.exploration.id,
        nodeId,
        title: data.exploration.title,
      })
    navigate(explorationPath(data.exploration.id, nodeId, route.share))
  }

  function openMap(trigger: HTMLElement) {
    // A trigger inside a header menu is hidden once the menu closes; return to the menu button.
    mapReturnFocus.current =
      trigger.closest("details")?.querySelector<HTMLElement>(":scope > summary") ?? trigger
    trigger
      .closest(".workspace-header")
      ?.querySelectorAll<HTMLDetailsElement>("details[open]")
      .forEach((disclosure) => {
        disclosure.open = false
      })
    setMapOpen(true)
  }
  function closeMap() {
    setMapOpen(false)
    window.requestAnimationFrame(() =>
      (mapReturnFocus.current?.isConnected ? mapReturnFocus.current : mapTrigger.current)?.focus({
        preventScroll: true,
      }),
    )
  }
  function openMapTopic(nodeId: string) {
    setMapOpen(false)
    focusRequested.current = nodeId
    goToNode(nodeId)
    // Native dialog dismissal may restore its trigger after React's ref callbacks.
    window.requestAnimationFrame(() =>
      document.getElementById(`node-${nodeId}`)?.focus({ preventScroll: true }),
    )
  }

  const { startTurn, controllers, announcement, panelErrors, retryPanels } = useWorkspaceTurns(
    data,
    setData,
    activeId,
    visiblePath,
    token,
    route.share,
    knowledgeSaving,
    setNotice,
  )
  useKeyboardViewport()
  useWorkspaceRefresh(
    data,
    token,
    route.share,
    visiblePath.map((node) => node.id),
    controllers,
    setData,
    (message) => {
      noticeRetry.current = null
      setNotice(message)
    },
  )

  useRememberedExploration(
    data.exploration.id,
    activeId,
    data.exploration.title,
    data.can_write && !route.share,
  )

  const activePanelRef = useCallback(
    (element: HTMLElement | null) => {
      if (!element) return
      // Scroll only the horizontal panel viewport. scrollIntoView can also scroll the page
      // vertically, pushing the header out of view when switching between panels.
      const viewport = element.closest<HTMLElement>(".panel-viewport")
      if (viewport) {
        const left =
          viewport.scrollLeft +
          element.getBoundingClientRect().left -
          viewport.getBoundingClientRect().left
        const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
        viewport.scrollTo?.({
          left,
          behavior:
            reducedMotion || document.documentElement.dataset.input !== "pointer"
              ? "instant"
              : "smooth",
        })
      }
      if (focusRequested.current === activeId) {
        element.querySelector<HTMLElement>("h2")?.focus({ preventScroll: true })
        focusRequested.current = null
      }
    },
    [activeId],
  )

  async function followConcept(parent: ConversationNode, concept: string, originTurnId: string) {
    const title = concept.trim()
    const normalized = normalizeTitle(title)
    const existing = data.nodes.find(
      (node) => node.parent_id === parent.id && normalizeTitle(node.title) === normalized,
    )
    if (existing) {
      focusRequested.current = existing.id
      goToNode(existing.id)
      return
    }
    if (!title || !token || !data.can_write || knowledgeSaving) return
    const branchKey = `${parent.id}:${normalized}`
    if (branching.current.has(branchKey)) return
    branching.current.add(branchKey)
    setNotice(null)
    try {
      const child = await createChild(
        data.exploration.id,
        parent.id,
        title,
        token,
        originTurnId.startsWith("pending-") ? undefined : originTurnId,
      )
      const { created, ...createdNode } = child
      const next = { ...createdNode, turns: [], turns_loaded: created, turn_count: 0 }
      setData((current) =>
        current.nodes.some((node) => node.id === next.id)
          ? current
          : { ...current, nodes: [...current.nodes, next] },
      )
      focusRequested.current = next.id
      goToNode(next.id)
      if (created) startTurn(next, title)
    } catch (error) {
      noticeRetry.current = () => {
        void followConcept(parent, concept, originTurnId)
      }
      setNotice(requestErrorMessage(error))
    } finally {
      branching.current.delete(branchKey)
    }
  }

  function nodeById(nodeId: string) {
    return data.nodes.find((node) => node.id === nodeId)
  }
  // Children receive stable handlers that always run against the latest committed workspace.
  const handlers = {
    concept(nodeId: string, concept: string, originTurnId: string) {
      const parent = nodeById(nodeId)
      return parent && followConcept(parent, concept, originTurnId)
    },
    followUp(nodeId: string, prompt: string) {
      const node = nodeById(nodeId)
      if (node) startTurn(node, prompt)
    },
    retry(nodeId: string, turnId: string, prompt: string) {
      const node = nodeById(nodeId)
      if (node) startTurn(node, prompt, turnId)
    },
    stop(nodeId: string) {
      controllers.current.get(nodeId)?.abort()
    },
    navigateTo(nodeId: string) {
      focusRequested.current = nodeId
      goToNode(nodeId)
    },
    openMap,
    applyKnowledge(settings: KnowledgeSettings, message: string) {
      setData((current) => ({
        ...current,
        exploration: { ...current.exploration, knowledge_base: settings.knowledge_base },
        nodes: current.nodes.map((node) => {
          const setting = settings.nodes.find((entry) => entry.id === node.id)
          return setting ? { ...node, knowledge_base: setting.knowledge_base } : node
        }),
      }))
      setToastFeedback({ message: `${message} Saved answers are unchanged.` }, 5000)
    },
  }
  const latestHandlers = useRef(handlers)
  useLayoutEffect(() => {
    latestHandlers.current = handlers
  })
  const [stable] = useState(() => ({
    concept: (nodeId: string, concept: string, originTurnId: string) =>
      latestHandlers.current.concept(nodeId, concept, originTurnId),
    followUp: (nodeId: string, prompt: string) => latestHandlers.current.followUp(nodeId, prompt),
    retry: (nodeId: string, turnId: string, prompt: string) =>
      latestHandlers.current.retry(nodeId, turnId, prompt),
    stop: (nodeId: string) => latestHandlers.current.stop(nodeId),
    navigateTo: (nodeId: string) => latestHandlers.current.navigateTo(nodeId),
    openMap: (trigger: HTMLElement) => latestHandlers.current.openMap(trigger),
    applyKnowledge: (settings: KnowledgeSettings, message: string) =>
      latestHandlers.current.applyKnowledge(settings, message),
  }))

  async function loadShares() {
    if (!token) return
    setNotice(null)
    try {
      setShares(await listShares(data.exploration.id, token))
    } catch (error) {
      noticeRetry.current = () => {
        void loadShares()
      }
      setNotice(requestErrorMessage(error))
    }
  }

  async function removeShare(id: string) {
    if (!token || !window.confirm("Revoke this read-only link? It will stop working immediately."))
      return
    setNotice(null)
    try {
      await revokeShare(data.exploration.id, id, token)
      setShares((current) => current?.filter((share) => share.id !== id) ?? null)
      setToastFeedback({ message: "Read-only link revoked." })
    } catch (error) {
      noticeRetry.current = () => {
        void removeShare(id)
      }
      setNotice(requestErrorMessage(error))
    }
  }

  async function copyShareLink(url: string) {
    setNotice(null)
    try {
      if (!navigator.clipboard?.writeText)
        throw new Error("Clipboard access is unavailable. Enable clipboard access and retry.")
      await navigator.clipboard.writeText(url)
      setToastFeedback({ message: "Read-only link copied to clipboard." })
    } catch (error) {
      noticeRetry.current = () => {
        void copyShareLink(url)
      }
      setNotice(`Couldn't copy the read-only link. ${requestErrorMessage(error)}`)
    }
  }

  async function share(scope: ShareScope) {
    if (!token) return
    setNotice(null)
    setToastFeedback(null)
    try {
      const result = await createShare(data.exploration.id, token, scope)
      const url = new URL(
        explorationPath(data.exploration.id, activeId, result.share_token),
        window.location.origin,
      ).href
      void loadShares()
      await copyShareLink(url)
    } catch (error) {
      noticeRetry.current = () => {
        void share(scope)
      }
      setNotice(requestErrorMessage(error))
    }
  }

  const shareControls = data.can_write ? (
    <details
      className="share-menu"
      onToggle={(event) => {
        if (event.currentTarget.open) void loadShares()
      }}
    >
      <summary className="share-button" aria-label="Share read-only" title="Share read-only">
        <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
          <path
            d="M12 16V3m0 0L7 8m5-5 5 5M4 14v5a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
        {mobile && <span>Share</span>}
      </summary>
      <div>
        <button
          onClick={(event) => {
            event.currentTarget.closest("details")?.removeAttribute("open")
            void share({ scope: "path", node_id: activeId })
          }}
        >
          Current path
        </button>
        <button
          onClick={(event) => {
            event.currentTarget.closest("details")?.removeAttribute("open")
            void share({ scope: "all" })
          }}
        >
          All paths
        </button>
        <div className="share-list" aria-label="Existing read-only links">
          {shares?.length === 0 && <p>No active links.</p>}
          {shares?.map((share) => (
            <div key={share.id}>
              <div className="share-path-info">
                <a
                  className="share-path-link"
                  href={explorationPath(
                    data.exploration.id,
                    share.node_id ?? data.exploration.root_node_id,
                  )}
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
                    event.currentTarget.closest("details")?.removeAttribute("open")
                    const nodeId = share.node_id ?? data.exploration.root_node_id
                    focusRequested.current = nodeId
                    goToNode(nodeId)
                  }}
                >
                  {share.node_id ? `Path: "${share.title ?? "Unknown"}"` : "All paths"}
                </a>
                <time dateTime={share.created_at}>
                  {new Date(share.created_at).toLocaleDateString()}
                </time>
              </div>
              <button onClick={() => void removeShare(share.id)}>Revoke</button>
            </div>
          ))}
        </div>
      </div>
    </details>
  ) : (
    <span className="shared-badge">Shared conversation</span>
  )

  const mapButton = (
    <button
      ref={mapTrigger}
      type="button"
      className="share-button map-button"
      aria-label="Open conversation map"
      title="Conversation map"
      aria-haspopup="dialog"
      aria-expanded={mapOpen}
      aria-controls={mapId}
      onClick={(event) => openMap(event.currentTarget)}
    >
      <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
        <rect
          x="9"
          y="2"
          width="6"
          height="5"
          rx="1"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
        />
        <rect
          x="2"
          y="17"
          width="6"
          height="5"
          rx="1"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
        />
        <rect
          x="16"
          y="17"
          width="6"
          height="5"
          rx="1"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
        />
        <path
          d="M12 7v5M5 17v-5h14v5"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinejoin="round"
        />
      </svg>
      {mobile && <span>Map</span>}
    </button>
  )
  // On phones the breadcrumb row only earns its height when there is a path to show.
  const showPathRow = !mobile || activePath.length > 1 || roadmapConversation

  return (
    <div className="workspace-shell">
      <header className="workspace-header">
        {mobile && (
          <p className="workspace-title" aria-hidden="true">
            {activeNode?.title ?? data.exploration.title}
          </p>
        )}
        {showPathRow && (
          <div className="workspace-path-row">
            <ConversationBreadcrumbs
              showRoadmaps={roadmapConversation}
              nodes={outline}
              path={pathOutline}
              activeId={activeId}
              mapId={mapId}
              mapOpen={mapOpen}
              onOpenMap={stable.openMap}
              onNavigate={stable.navigateTo}
            />
            {mobile && (
              <nav className="mobile-panel-navigation" aria-label="Navigate panels">
                {activePath.length > 1 && (
                  <button
                    className="panel-previous"
                    aria-label="Previous panel"
                    onClick={() => goToNode(activePath[activePath.length - 2].id)}
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d="m14 5-7 7 7 7" />
                    </svg>
                  </button>
                )}
                {trailIndex >= 0 && trailIndex < trail.length - 1 && (
                  <button
                    className="panel-next"
                    aria-label="Next panel"
                    disabled={trailIndex < 0 || trailIndex >= trail.length - 1}
                    onClick={() => goToNode(trail[trailIndex + 1])}
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d="m10 5 7 7-7 7" />
                    </svg>
                  </button>
                )}
              </nav>
            )}
          </div>
        )}
        <div className="workspace-actions">
          {!mobile && <Help />}
          {/* Summaries and sketchboard are paused for MVP; retain their implementations without importing them. */}
          {data.can_write && token && (
            <KnowledgeBasePicker
              explorationId={data.exploration.id}
              nodeId={activeId}
              nodeTitle={activeNode?.title ?? data.exploration.title}
              current={currentKnowledge}
              token={token}
              onBusyChange={setKnowledgeSaving}
              onApplied={stable.applyKnowledge}
            />
          )}
          {!mobile && mapButton}
          {mobile ? (
            <details ref={moreMenu} className="mobile-more-menu">
              <summary
                className="share-button"
                aria-label="More conversation options"
                title="More options"
              >
                <svg
                  width="20"
                  height="20"
                  viewBox="0 0 24 24"
                  fill="currentColor"
                  aria-hidden="true"
                >
                  <circle cx="5" cy="12" r="1.7" />
                  <circle cx="12" cy="12" r="1.7" />
                  <circle cx="19" cy="12" r="1.7" />
                </svg>
              </summary>
              <div className="mobile-more-popover">
                {mapButton}
                <Help showLabel />
                {shareControls}
              </div>
            </details>
          ) : (
            <>{shareControls}</>
          )}
        </div>
      </header>

      {toastFeedback &&
        createPortal(
          <div className="workspace-toast" role="status" aria-live="polite">
            {toastFeedback.message}
          </div>,
          document.body,
        )}
      {notice && (
        <div className="notice notice-error" role="alert">
          {notice && <span>{notice}</span>}
          {notice && noticeRetry.current && (
            <button onClick={() => noticeRetry.current?.()}>Retry</button>
          )}
          <button aria-label="Dismiss notification" onClick={() => setNotice(null)}>
            ×
          </button>
        </div>
      )}

      <p className="sr-only" role="status" aria-live="polite">
        {announcement}
      </p>
      <div className="panel-stage">
        <main className="panel-viewport" id="main" aria-label="Conversation path">
          <div className="panel-track" data-panel-count={visiblePath.length}>
            {visiblePath.map((node) => (
              <ConversationPanel
                key={node.id}
                node={node}
                nodes={outline}
                canWrite={data.can_write}
                mutationPending={knowledgeSaving}
                active={node.id === activeId}
                streamOwned={controllers.current.has(node.id)}
                panelRef={node.id === activeId ? activePanelRef : undefined}
                searchTurnId={node.id === activeId ? route.turnId : null}
                actions={stable}
                loadError={panelErrors[node.id]}
                onLoadRetry={retryPanels}
                token={token}
                share={route.share}
              />
            ))}
          </div>
        </main>
        {!mobile && (
          <nav className="panel-navigation" aria-label="Navigate panels">
            {activePath.length > 1 && (
              <button
                className="panel-previous"
                aria-label="Previous panel"
                onClick={() => goToNode(activePath[activePath.length - 2].id)}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="m14 5-7 7 7 7" />
                </svg>
              </button>
            )}
            {(activePath.length > 1 || (trailIndex >= 0 && trailIndex < trail.length - 1)) && (
              <button
                className="panel-next"
                aria-label="Next panel"
                disabled={trailIndex < 0 || trailIndex >= trail.length - 1}
                onClick={() => goToNode(trail[trailIndex + 1])}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="m10 5 7 7-7 7" />
                </svg>
              </button>
            )}
          </nav>
        )}
      </div>
      {mapOpen && (
        <ConversationMap
          id={mapId}
          nodes={data.nodes}
          rootId={data.exploration.root_node_id}
          activeId={activeId}
          shared={!data.can_write}
          hrefFor={(nodeId) => explorationPath(data.exploration.id, nodeId, route.share)}
          onNavigate={openMapTopic}
          onClose={closeMap}
        />
      )}
    </div>
  )
}

export function ExplorationRoute({ route }: { route: Route }) {
  // Fetch the answer renderer alongside the conversation instead of after it arrives.
  useMountEffect(preloadAnswerRenderer)
  const ownerToken = useOwnerToken(route.explorationId)
  const token = route.share ? null : ownerToken
  const result = useExploration(route.explorationId, token, route.share)
  if (result.status === "loading") return <LoadingWorkspace />
  if (result.status === "error") return <WorkspaceError message={result.error} />
  return (
    <Workspace
      key={`${route.explorationId}:${route.share ?? "private"}`}
      initial={result.data}
      route={route}
      token={token}
    />
  )
}
