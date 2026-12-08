import { useDismissal } from "../../shared/lib/use-dismissal"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { navigate } from "../../app/use-location"
import { memo, useId, useRef, useState } from "react"
import { createPortal } from "react-dom"
import type { NodeOutline } from "./ConversationPanel"

export function breadcrumbItems<T extends NodeOutline>(path: T[]): (T | "ellipsis")[] {
  return path.length <= 3 ? path : [path[0], "ellipsis", ...path.slice(-2)]
}

export const ConversationBreadcrumbs = memo(function ConversationBreadcrumbs({
  nodes = [],
  path,
  activeId,
  mapId,
  mapOpen,
  onNavigate,
  onOpenMap,
  showRoadmaps = false,
}: {
  nodes?: readonly NodeOutline[]
  showRoadmaps?: boolean
  path: NodeOutline[]
  activeId: string
  mapId: string
  mapOpen: boolean
  onNavigate: (id: string) => void
  onOpenMap: (trigger: HTMLElement) => void
}) {
  const items = breadcrumbItems(path)
  const [popup, setPopup] = useState<{ node: NodeOutline; left: number; top: number } | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const trigger = useRef<HTMLButtonElement | null>(null)
  const popupRef = useRef<HTMLDivElement | null>(null)
  const popupId = useId()
  function cancelClose() {
    if (timer.current) clearTimeout(timer.current)
  }
  function closeSoon() {
    cancelClose()
    timer.current = setTimeout(() => setPopup(null), 180)
  }
  function show(node: NodeOutline, button: HTMLButtonElement) {
    cancelClose()
    if (!nodes.some((child) => child.parent_id === node.id)) {
      setPopup(null)
      return
    }
    trigger.current = button
    const rect = button.getBoundingClientRect()
    setPopup({
      node,
      left: Math.max(8, Math.min(rect.left, window.innerWidth - 296)),
      top: rect.bottom + 4,
    })
  }
  useMountEffect(() => () => {
    if (timer.current) clearTimeout(timer.current)
  })
  useDismissal({
    open: Boolean(popup),
    boundaries: [popupRef, trigger],
    onClose: () => setPopup(null),
    resize: true,
    onEscape: () => {
      setPopup(null)
      trigger.current?.focus()
    },
  })
  return (
    <>
      <nav className="breadcrumbs simple-breadcrumbs" aria-label="Current conversation path">
        <ol>
          {showRoadmaps && (
            <li data-kind="roadmaps">
              <a
                href="/roadmaps"
                className="breadcrumb-link"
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
                  setPopup(null)
                  navigate("/roadmaps")
                }}
              >
                <span>All Roadmaps</span>
              </a>
              <svg
                className="breadcrumb-separator"
                viewBox="0 0 16 16"
                width="14"
                height="14"
                aria-hidden="true"
              >
                <path
                  d="m6 3 5 5-5 5"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </li>
          )}
          {items.map((item, index) => (
            <li
              key={item === "ellipsis" ? item : item.id}
              data-kind={item === "ellipsis" ? "ellipsis" : index === 0 ? "root" : "topic"}
            >
              {item === "ellipsis" ? (
                <button
                  type="button"
                  className="breadcrumb-map-link"
                  aria-label="Open full conversation map"
                  title="Show the full conversation map"
                  aria-haspopup="dialog"
                  aria-expanded={mapOpen}
                  aria-controls={mapId}
                  onClick={(event) => onOpenMap(event.currentTarget)}
                >
                  …
                </button>
              ) : (
                <button
                  type="button"
                  className="breadcrumb-link"
                  aria-current={item.id === activeId ? "page" : undefined}
                  aria-label={`${index === 0 ? "Root:" : "Open"} "${item.title}"${item.id === activeId ? ", current topic" : ""}`}
                  title={item.title}
                  aria-expanded={
                    nodes.some((child) => child.parent_id === item.id)
                      ? popup?.node.id === item.id
                      : undefined
                  }
                  aria-controls={popup?.node.id === item.id ? popupId : undefined}
                  onMouseEnter={(event) => show(item, event.currentTarget)}
                  onMouseLeave={closeSoon}
                  onFocus={(event) => {
                    if (!window.matchMedia?.("(hover: none)").matches)
                      show(item, event.currentTarget)
                  }}
                  onBlur={closeSoon}
                  onKeyDown={(event) => {
                    if (event.key === "ArrowDown") {
                      event.preventDefault()
                      show(item, event.currentTarget)
                      requestAnimationFrame(() =>
                        popupRef.current?.querySelector<HTMLButtonElement>("button")?.focus(),
                      )
                    }
                  }}
                  onClick={(event) => {
                    if (
                      event.detail > 0 &&
                      window.matchMedia?.("(hover: none)").matches &&
                      nodes.some((child) => child.parent_id === item.id) &&
                      popup?.node.id !== item.id
                    ) {
                      show(item, event.currentTarget)
                      return
                    }
                    setPopup(null)
                    onNavigate(item.id)
                  }}
                >
                  <span>{index === 0 ? "Root" : item.title}</span>
                  {nodes.some((child) => child.parent_id === item.id) && (
                    <svg
                      className="breadcrumb-branch-chevron"
                      viewBox="0 0 16 16"
                      width="12"
                      height="12"
                      aria-hidden="true"
                    >
                      <path
                        d="m4 6 4 4 4-4"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.5"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    </svg>
                  )}
                </button>
              )}
              {index < items.length - 1 && (
                <svg
                  className="breadcrumb-separator"
                  viewBox="0 0 16 16"
                  width="14"
                  height="14"
                  aria-hidden="true"
                >
                  <path
                    d="m6 3 5 5-5 5"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
              )}
            </li>
          ))}
        </ol>
      </nav>
      {popup &&
        createPortal(
          <div
            ref={popupRef}
            id={popupId}
            className="breadcrumb-branches-popup"
            role="region"
            aria-label={`Branches from "${popup.node.title}"`}
            style={{ left: popup.left, top: popup.top }}
            onMouseEnter={cancelClose}
            onMouseLeave={closeSoon}
            onFocus={cancelClose}
            onBlur={closeSoon}
          >
            <p>Branches</p>
            <ul>
              {nodes
                .filter((child) => child.parent_id === popup.node.id)
                .map((child) => (
                  <li key={child.id}>
                    <button
                      type="button"
                      aria-label={`Open "${child.title}"`}
                      aria-current={child.id === activeId ? "page" : undefined}
                      onClick={() => {
                        setPopup(null)
                        onNavigate(child.id)
                      }}
                    >
                      {child.title}
                    </button>
                  </li>
                ))}
            </ul>
          </div>,
          document.body,
        )}
    </>
  )
})
