import { ModalClose } from "../../shared/ui/ModalClose"
import { useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react"
import type { ConversationNode } from "../../shared/lib/api"

export interface ConversationMapBranch {
  node: ConversationNode
  children: ConversationMapBranch[]
}

/** Reconstruct only supplied, authorized metadata; never invent or fetch nodes. */
export function conversationForest(
  nodes: ConversationNode[],
  rootId: string,
): ConversationMapBranch[] {
  const byId = new Map<string, ConversationNode>()
  for (const node of nodes) if (!byId.has(node.id)) byId.set(node.id, node)
  const children = new Map<string, string[]>()
  for (const node of byId.values()) {
    if (node.parent_id)
      children.set(node.parent_id, [...(children.get(node.parent_id) ?? []), node.id])
  }
  const seen = new Set<string>()
  function branch(id: string): ConversationMapBranch | null {
    const node = byId.get(id)
    if (!node || seen.has(id)) return null
    seen.add(id)
    return {
      node,
      children: (children.get(id) ?? []).flatMap((child) => {
        const next = branch(child)
        return next ? [next] : []
      }),
    }
  }
  const roots = [
    rootId,
    ...[...byId.values()]
      .filter((node) => !node.parent_id || !byId.has(node.parent_id))
      .map((node) => node.id),
    ...byId.keys(),
  ]
  return roots.flatMap((id) => {
    const next = branch(id)
    return next ? [next] : []
  })
}

interface FlowItem {
  branch: ConversationMapBranch
  depth: number
  start: number
  end: number
  parentId: string | null
}
export function flowPlacement(forest: ConversationMapBranch[], collapsed: ReadonlySet<string>) {
  const items: FlowItem[] = []
  let column = 1
  function visit(branch: ConversationMapBranch, depth: number, parentId: string | null) {
    const item: FlowItem = { branch, depth, start: column, end: column + 1, parentId }
    items.push(item)
    const children = collapsed.has(branch.node.id) ? [] : branch.children
    if (children.length) for (const child of children) visit(child, depth + 1, branch.node.id)
    else column++
    item.end = column
  }
  for (const branch of forest) visit(branch, 0, null)
  return { items, columns: Math.max(1, column - 1) }
}
export function currentMapPath(nodes: ConversationNode[], activeId: string): Set<string> {
  const byId = new Map(nodes.map((node) => [node.id, node]))
  const path = new Set<string>()
  let node = byId.get(activeId)
  while (node && !path.has(node.id)) {
    path.add(node.id)
    node = node.parent_id ? byId.get(node.parent_id) : undefined
  }
  return path
}
export function branchOrigin(node: ConversationNode, parent?: ConversationNode) {
  const index = parent?.turns.findIndex((turn) => turn.id === node.origin_turn_id) ?? -1
  return {
    parent: parent?.title,
    prompt:
      node.origin_prompt ??
      (index >= 0 ? [...parent!.turns[index].prompt].slice(0, 180).join("") : undefined),
    number: node.origin_turn_number ?? (index >= 0 ? index + 1 : undefined),
  }
}
interface Edge {
  parent: string
  child: string
  path: string
}
function useFlowEdges(canvas: React.RefObject<HTMLDivElement | null>, key: string, zoom: number) {
  const [drawing, setDrawing] = useState<{ width: number; height: number; edges: Edge[] }>({
    width: 1,
    height: 1,
    edges: [],
  })
  const signature = useRef("")
  useLayoutEffect(() => {
    const element = canvas.current
    if (!element) return
    function measure() {
      if (!element) return
      const bounds = element.getBoundingClientRect()
      const scale = bounds.width / element.offsetWidth || 1
      const cards = new Map(
        [...element.querySelectorAll<HTMLElement>("[data-map-node]")].map((card) => [
          card.dataset.mapNode!,
          card,
        ]),
      )
      const edges: Edge[] = []
      for (const [child, card] of cards) {
        const parent = card.dataset.mapParent
        const source = parent ? cards.get(parent) : undefined
        if (!source || !parent) continue
        const a = source.getBoundingClientRect()
        const b = card.getBoundingClientRect()
        const x1 = (a.left + a.width / 2 - bounds.left) / scale
        const y1 = (a.bottom - bounds.top) / scale + 1
        const x2 = (b.left + b.width / 2 - bounds.left) / scale
        const y2 = (b.top - bounds.top) / scale - 7
        const mid = (y1 + y2) / 2
        edges.push({ parent, child, path: `M${x1},${y1} V${mid} H${x2} V${y2}` })
      }
      const next = { width: element.offsetWidth || 1, height: element.offsetHeight || 1, edges }
      const nextSignature = JSON.stringify(next)
      if (nextSignature !== signature.current) {
        signature.current = nextSignature
        setDrawing(next)
      }
    }
    measure()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    for (const card of element.querySelectorAll("[data-map-node]")) observer.observe(card)
    return () => observer.disconnect()
  }, [canvas, key, zoom])
  return drawing
}

export function ConversationMap({
  id,
  nodes,
  rootId,
  activeId,
  shared,
  hrefFor,
  onNavigate,
  onClose,
}: {
  id: string
  nodes: ConversationNode[]
  rootId: string
  activeId: string
  shared: boolean
  hrefFor: (id: string) => string
  onNavigate: (id: string) => void
  onClose: () => void
}) {
  const dialogRef = useRef<HTMLDialogElement>(null)
  const viewportRef = useRef<HTMLElement>(null)
  const canvasRef = useRef<HTMLDivElement>(null)
  const closeRef = useRef<HTMLButtonElement>(null)
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set())
  const [zoom, setZoom] = useState(100)
  const forest = useMemo(() => conversationForest(nodes, rootId), [nodes, rootId])
  const layout = useMemo(() => flowPlacement(forest, collapsed), [forest, collapsed])
  const path = currentMapPath(nodes, activeId)
  const byId = new Map(nodes.map((node) => [node.id, node]))
  const count = byId.size
  const layoutKey = layout.items
    .map(
      (item) => `${item.branch.node.id}:${item.parentId}:${item.depth}:${item.start}:${item.end}`,
    )
    .join("|")

  function revealCurrent(focus = false) {
    const current = dialogRef.current?.querySelector<HTMLAnchorElement>('a[aria-current="page"]')
    const viewport = viewportRef.current
    if (!current || !viewport) return
    if (focus) current.focus({ preventScroll: true })
    const row = current.getBoundingClientRect()
    const bounds = viewport.getBoundingClientRect()
    const top = Math.max(
      0,
      viewport.scrollTop +
        row.top -
        bounds.top -
        Math.max(20, (viewport.clientHeight - row.height) / 2),
    )
    const left = Math.max(
      0,
      viewport.scrollLeft +
        row.left -
        bounds.left -
        Math.max(20, (viewport.clientWidth - row.width) / 2),
    )
    if (viewport.scrollTo) viewport.scrollTo({ top, left, behavior: "instant" })
    else {
      viewport.scrollTop = top
      viewport.scrollLeft = left
    }
  }
  useLayoutEffect(() => {
    const dialog = dialogRef.current!
    dialog.showModal()
    if (dialog.querySelector('a[aria-current="page"]')) revealCurrent(true)
    else closeRef.current?.focus()
    return () => {
      if (dialog.open) dialog.close()
    }
  }, [])
  const drawing = useFlowEdges(canvasRef, layoutKey, zoom)

  function changeZoom(next: number) {
    const viewport = viewportRef.current
    const x = viewport ? (viewport.scrollLeft + viewport.clientWidth / 2) / zoom : 0
    const y = viewport ? (viewport.scrollTop + viewport.clientHeight / 2) / zoom : 0
    setZoom(next)
    window.requestAnimationFrame(() => {
      const view = viewportRef.current
      if (!view) return
      view.scrollLeft = Math.max(0, x * next - view.clientWidth / 2)
      view.scrollTop = Math.max(0, y * next - view.clientHeight / 2)
    })
  }
  function open(event: MouseEvent<HTMLAnchorElement>, nodeId: string) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
      return
    event.preventDefault()
    onNavigate(nodeId)
  }
  const activeEdge = (edge: Edge) => path.has(edge.parent) && path.has(edge.child)
  const orderedEdges = [
    ...drawing.edges.filter((edge) => !activeEdge(edge)),
    ...drawing.edges.filter(activeEdge),
  ]
  return (
    <dialog
      id={id}
      ref={dialogRef}
      className="conversation-map-dialog"
      aria-modal="true"
      aria-labelledby={`${id}-title`}
      aria-describedby={`${id}-description`}
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
      onKeyDown={(event) => {
        if (event.key !== "Tab") return
        const controls = event.currentTarget.querySelectorAll<HTMLElement>(
          "button:not([disabled]), a[href]",
        )
        const first = controls[0]
        const last = controls[controls.length - 1]
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault()
          last?.focus()
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault()
          first?.focus()
        }
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <header className="conversation-map-header">
        <div>
          <h2 id={`${id}-title`}>Conversation map</h2>
          <p id={`${id}-description`}>
            {shared
              ? "Only topics included in this shared conversation are shown."
              : "Follow the arrows from your root question. Select a topic to open its panel."}
          </p>
        </div>
        <ModalClose
          ref={closeRef}
          className="conversation-map-close"
          label="Close conversation map"
          onClick={onClose}
        />
      </header>
      <div className="conversation-map-tools" role="group" aria-label="Map controls">
        <div>
          <button
            type="button"
            onClick={() =>
              setCollapsed(
                new Set(
                  flowPlacement(forest, new Set())
                    .items.filter((item) => item.branch.children.length)
                    .map((item) => item.branch.node.id),
                ),
              )
            }
          >
            Collapse all
          </button>
          <button type="button" onClick={() => setCollapsed(new Set())}>
            Expand all
          </button>
        </div>
        <div className="conversation-map-zoom" role="group" aria-label="Map zoom">
          <button
            type="button"
            aria-label="Zoom out"
            title="Zoom out"
            disabled={zoom <= 50}
            onClick={() => changeZoom(zoom - 25)}
          >
            <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true">
              <path d="M4 10h12" fill="none" stroke="currentColor" strokeWidth="1.5" />
            </svg>
          </button>
          <button
            type="button"
            aria-label="Reset map zoom"
            title="Reset zoom"
            onClick={() => changeZoom(100)}
          >
            {zoom}%
          </button>
          <button
            type="button"
            aria-label="Zoom in"
            title="Zoom in"
            disabled={zoom >= 150}
            onClick={() => changeZoom(zoom + 25)}
          >
            <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true">
              <path d="M4 10h12M10 4v12" fill="none" stroke="currentColor" strokeWidth="1.5" />
            </svg>
          </button>
        </div>
      </div>
      <nav
        className="conversation-map-viewport"
        ref={viewportRef}
        aria-label="Conversation branches"
      >
        {layout.items.length ? (
          <div className="conversation-map-canvas" ref={canvasRef} style={{ zoom: zoom / 100 }}>
            <svg
              className="conversation-map-edges"
              viewBox={`0 0 ${drawing.width} ${drawing.height}`}
              aria-hidden="true"
              focusable="false"
            >
              {orderedEdges.map((edge) => (
                <path
                  key={edge.child}
                  data-parent={edge.parent}
                  data-child={edge.child}
                  data-on-path={activeEdge(edge) || undefined}
                  d={edge.path}
                />
              ))}
            </svg>
            <ul
              className="conversation-map-grid"
              style={{ gridTemplateColumns: `repeat(${layout.columns}, 244px)` }}
            >
              {layout.items.map(({ branch, depth, start, end, parentId }) => {
                const node = branch.node
                const current = node.id === activeId
                const root = node.id === rootId
                const origin = branchOrigin(
                  node,
                  node.parent_id ? byId.get(node.parent_id) : undefined,
                )
                return (
                  <li
                    className="conversation-map-item"
                    key={node.id}
                    style={{ gridRow: depth + 1, gridColumn: `${start} / ${end}` }}
                  >
                    <div
                      className="conversation-map-card"
                      data-map-node={node.id}
                      data-map-parent={parentId ?? undefined}
                      data-on-path={path.has(node.id) || undefined}
                      data-current={current || undefined}
                    >
                      <a
                        className="conversation-map-node"
                        href={hrefFor(node.id)}
                        onClick={(event) => open(event, node.id)}
                        aria-current={current ? "page" : undefined}
                        aria-label={`Open "${node.title}"${current ? ", current topic" : ""}`}
                        title={`Open "${node.title}"`}
                      >
                        <span className="conversation-map-node-meta">
                          {root && <span>Root</span>}
                          <span>Depth {depth}</span>
                          {current && <span>Current</span>}
                        </span>
                        <span className="conversation-map-node-title">{node.title}</span>
                        {origin.prompt && (
                          <span className="conversation-map-origin" title={origin.prompt}>
                            {origin.prompt}
                          </span>
                        )}
                      </a>
                      {branch.children.length > 0 && (
                        <button
                          type="button"
                          className="conversation-map-toggle"
                          aria-expanded={!collapsed.has(node.id)}
                          aria-label={`${collapsed.has(node.id) ? "Expand" : "Collapse"} branches from "${node.title}"`}
                          title={`${collapsed.has(node.id) ? "Expand" : "Collapse"} branches from "${node.title}"`}
                          onClick={() =>
                            setCollapsed((old) => {
                              const next = new Set(old)
                              if (next.has(node.id)) next.delete(node.id)
                              else next.add(node.id)
                              return next
                            })
                          }
                        >
                          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
                            <path
                              d={collapsed.has(node.id) ? "m6 3 5 5-5 5" : "m3 6 5 5 5-5"}
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.5"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                            />
                          </svg>
                          {branch.children.length}{" "}
                          {branch.children.length === 1 ? "branch" : "branches"}
                        </button>
                      )}
                    </div>
                  </li>
                )
              })}
            </ul>
          </div>
        ) : (
          <p className="conversation-map-empty">No saved topics are available.</p>
        )}
      </nav>
      <footer className="conversation-map-footer">
        <span>
          {count} {count === 1 ? "topic" : "topics"}
          {shared ? " in this share" : " in this conversation"}
        </span>
        {layout.items.length < count && <span>{layout.items.length} shown</span>}
        <span>Current path highlighted · Scroll to explore</span>
      </footer>
    </dialog>
  )
}
