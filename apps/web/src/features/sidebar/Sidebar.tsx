import { requestErrorMessage } from "../../shared/lib/request-error-message"
import { useTransientState } from "../../shared/lib/use-transient-state"
import { useRecentExplorations } from "../../shared/lib/use-storage-state"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import { ModalClose } from "../../shared/ui/ModalClose"
import { LearningSearch } from "./LearningSearch"
import { useSidebarMotion } from "./use-sidebar-motion"
import { useSidebarWidth } from "./use-sidebar-width"
import { createPortal } from "react-dom"
import { useCallback, useRef, useState, type ReactNode, type CSSProperties } from "react"
import { DeleteChatDialog } from "./DeleteChatDialog"
import { deleteExploration } from "../../shared/lib/api"
import logo from "../../assets/tumble.svg"
import { explorationPath, parseRoute } from "../../app/navigation"
import { navigate, subscribeLocation, useLocation } from "../../app/use-location"
import { forgetExploration, readWriteToken } from "../../shared/lib/storage"

function SidebarIcon({ close = false }: { close?: boolean }) {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      aria-hidden="true"
    >
      {close ? (
        <path d="m6 6 12 12M6 18 18 6" />
      ) : (
        <>
          <rect x="3" y="4" width="18" height="16" rx="2" />
          <path d="M9 4v16" />
        </>
      )}
    </svg>
  )
}

function NewExplorationIcon() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-7" />
      <path d="m15 3 6 6M10 14l-1 4 4-1L22 8a2.1 2.1 0 0 0-6-3Z" />
    </svg>
  )
}

function RoadmapIcon() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m3 5 6-2 6 2 6-2v16l-6 2-6-2-6 2Z" />
      <path d="M9 3v16M15 5v16" />
    </svg>
  )
}

function SearchIcon() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <circle cx="10.5" cy="10.5" r="6.5" />
      <path d="m16 16 5 5" />
    </svg>
  )
}

export function Sidebar({ children }: { children: ReactNode }) {
  const shell = useRef<HTMLDivElement>(null)
  const sizing = useSidebarWidth(shell)
  const location = useLocation()
  const route = parseRoute(location)
  const savedRecent = useRecentExplorations()
  const [forgottenIds, setForgottenIds] = useState<string[]>([])
  const recent = savedRecent.filter((item) => !forgottenIds.includes(item.explorationId))
  const [collapsed, setCollapsed] = useState(true)
  const motion = useSidebarMotion(shell, collapsed, sizing.resizing)
  const [drawerOpen, setDrawerOpen] = useState(false)
  const [searchOpen, setSearchOpen] = useState(false)
  const searchTrigger = useRef<HTMLElement | null>(null)
  const dialog = useRef<HTMLDialogElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  // Touch browsers (notably iOS Safari) show a focus ring when script moves focus
  // after a tap, so drawer focus moves only show the ring for keyboard users.
  const lastInputWasPointer = useRef(false)
  const desktopToggle = useRef<HTMLButtonElement>(null)
  const toggleFocusRequested = useRef(false)
  const focusDesktopToggle = useCallback(
    (element: HTMLButtonElement | null) => {
      desktopToggle.current = element
      if (element && toggleFocusRequested.current) {
        element.focus({ preventScroll: true })
        toggleFocusRequested.current = false
      }
    },
    [collapsed],
  )

  const [deletingId, setDeletingId] = useState<string | null>(null)
  const [deleteError, setDeleteError] = useState<string | null>(null)
  const [deleteFeedback, setDeleteFeedback] = useTransientState("", 4000)

  const [deleteTarget, setDeleteTarget] = useState<{
    item: (typeof recent)[number]
    token: string | null
    trigger: HTMLButtonElement
    nextLink: Element | null | undefined
  } | null>(null)

  function requestDelete(item: (typeof recent)[number], trigger: HTMLButtonElement) {
    if (deletingId) return
    setDeleteError(null)
    setDeleteFeedback("")
    setDeleteTarget({
      item,
      token: readWriteToken(item.explorationId),
      trigger,
      nextLink: trigger.closest("li")?.nextElementSibling?.querySelector("a"),
    })
  }

  function cancelDelete() {
    if (deletingId || !deleteTarget) return
    const trigger = deleteTarget.trigger
    setDeleteTarget(null)
    window.requestAnimationFrame(() => trigger.focus())
  }

  async function removeSaved() {
    if (deletingId || !deleteTarget) return
    const { item, token, nextLink } = deleteTarget
    setDeletingId(item.explorationId)
    setDeleteError(null)
    try {
      if (token) await deleteExploration(item.explorationId, token)
      forgetExploration(item.explorationId)
      // Keep local removal visible even when browser storage rejects writes.
      setForgottenIds((ids) => [...ids, item.explorationId])
      setDeleteFeedback(token ? "Exploration deleted." : "Saved link removed from this browser.")
      setDeleteTarget(null)
      if (route?.explorationId === item.explorationId) navigate("/")
      window.requestAnimationFrame(() => {
        if (nextLink instanceof HTMLElement && nextLink.isConnected) nextLink.focus()
        else
          (dialog.current?.open
            ? dialog.current.querySelector<HTMLButtonElement>("[data-exploration-search]")
            : shell.current?.querySelector<HTMLButtonElement>(
                ".learning-sidebar [data-exploration-search]",
              )
          )?.focus()
      })
    } catch (cause) {
      setDeleteError(
        `Could not delete this exploration. ${requestErrorMessage(cause)} Your saved link has been kept; try again.`,
      )
    } finally {
      setDeletingId(null)
    }
  }

  function closeDrawer() {
    dialog.current?.close()
    setDrawerOpen(false)
    trigger.current?.focus(drawerFocusOptions())
  }
  function drawerFocusOptions(): FocusOptions {
    // `focusVisible` is not yet in TypeScript's DOM lib.
    return { preventScroll: true, focusVisible: !lastInputWasPointer.current } as FocusOptions
  }
  useMountEffect(() =>
    subscribeLocation(() => {
      dialog.current?.close()
      setDrawerOpen(false)
      setSearchOpen(false)
    }),
  )
  useMountEffect(() => {
    if (!window.matchMedia) return
    const media = window.matchMedia("(min-width: 901px)")
    const resized = () => {
      if (media.matches) {
        dialog.current?.close()
        setDrawerOpen(false)
      }
    }
    media.addEventListener("change", resized)
    return () => media.removeEventListener("change", resized)
  })

  function toggleDesktop() {
    motion.prepare()
    toggleFocusRequested.current = true
    setCollapsed(!collapsed)
  }
  function go(path: string) {
    closeDrawer()
    navigate(path)
  }
  function newExploration() {
    go("/")
    const focus = () =>
      shell.current
        ?.querySelector<HTMLInputElement | HTMLTextAreaElement>("#topic")
        ?.focus({ preventScroll: true })
    focus()
    window.requestAnimationFrame(focus)
  }
  function openContentSearch(trigger: HTMLElement) {
    searchTrigger.current = trigger
    closeDrawer()
    setSearchOpen(true)
  }
  function closeContentSearch() {
    setSearchOpen(false)
    const from = searchTrigger.current
    if (from?.isConnected && (!from.closest("dialog") || from.closest("dialog")?.open))
      from.focus({ preventScroll: true })
    else trigger.current?.focus({ preventScroll: true })
  }

  function contents(mobile: boolean) {
    return (
      <>
        <div className="learning-sidebar-heading">
          <button
            type="button"
            className="brand sidebar-brand"
            aria-label="Tumble home"
            onClick={() => go("/")}
          >
            <img className="brand-logo" src={logo} alt="" width="36" height="36" />
            <strong>Tumble</strong>
          </button>
          {mobile ? (
            <ModalClose
              className="sidebar-icon"
              label="Close saved explorations"
              onClick={closeDrawer}
            />
          ) : (
            <button
              ref={focusDesktopToggle}
              type="button"
              className="sidebar-icon"
              aria-label="Collapse sidebar"
              title="Collapse sidebar"
              onClick={toggleDesktop}
            >
              <SidebarIcon />
            </button>
          )}
        </div>
        <button className="sidebar-new" type="button" onClick={newExploration}>
          <NewExplorationIcon />
          <span>New exploration</span>
        </button>
        <button
          className="sidebar-content-search"
          type="button"
          onClick={() => go("/roadmaps")}
          aria-current={location.startsWith("/roadmaps") ? "page" : undefined}
        >
          <RoadmapIcon />
          <span>Roadmaps</span>
        </button>
        {route?.share ? (
          <>
            <p className="sidebar-hint">
              Shared conversation. Return home to access your saved explorations.
            </p>
            <button
              type="button"
              className="sidebar-content-search"
              data-exploration-search
              onClick={(event) => openContentSearch(event.currentTarget)}
            >
              <SearchIcon />
              Search this shared exploration
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="sidebar-content-search"
              data-exploration-search
              onClick={(event) => openContentSearch(event.currentTarget)}
            >
              <SearchIcon />
              Search explorations
            </button>
            <nav aria-label="Saved explorations" className="sidebar-history">
              <h2>Your explorations</h2>
              {recent.length ? (
                <ul>
                  {recent.map((item) => (
                    <li key={item.explorationId}>
                      <a
                        href={explorationPath(item.explorationId, item.nodeId)}
                        aria-label={`Open "${item.title}"`}
                        aria-current={
                          route?.explorationId === item.explorationId ? "page" : undefined
                        }
                        title={item.title}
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
                          go(explorationPath(item.explorationId, item.nodeId))
                        }}
                      >
                        <span>{item.title}</span>
                        <time dateTime={item.updatedAt}>
                          {Number.isFinite(Date.parse(item.updatedAt))
                            ? new Date(item.updatedAt).toLocaleDateString()
                            : ""}
                        </time>
                      </a>
                      <button
                        type="button"
                        className="delete-saved"
                        disabled={deletingId !== null}
                        aria-busy={deletingId === item.explorationId || undefined}
                        title={
                          readWriteToken(item.explorationId)
                            ? "Delete saved exploration"
                            : "Remove saved link"
                        }
                        aria-label={`${readWriteToken(item.explorationId) ? "Delete saved exploration" : "Remove saved link"}: "${item.title}"`}
                        onClick={(event) => requestDelete(item, event.currentTarget)}
                      >
                        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
                          <path
                            d="m7 7 10 10M17 7 7 17"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.5"
                            strokeLinecap="round"
                          />
                        </svg>
                        {deletingId === item.explorationId && (
                          <span className="sr-only">Deleting…</span>
                        )}
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="sidebar-hint">
                  Your explorations will appear here after you ask a question.
                </p>
              )}
            </nav>
          </>
        )}
      </>
    )
  }

  return (
    <div
      ref={shell}
      onPointerDownCapture={() => (lastInputWasPointer.current = true)}
      onKeyDownCapture={() => (lastInputWasPointer.current = false)}
      style={{ "--sidebar-width": `${sizing.width}px` } as CSSProperties}
      className={`learning-shell${collapsed ? " sidebar-collapsed" : ""}${sizing.resizing ? " sidebar-resizing" : ""}`}
    >
      <aside className="learning-sidebar" aria-label="Learning navigation">
        {collapsed ? (
          <>
            <button
              type="button"
              className="sidebar-compact-brand"
              aria-label="Tumble home"
              title="Tumble home"
              onClick={() => go("/")}
            >
              <img className="brand-logo" src={logo} alt="" width="36" height="36" />
            </button>
            <button
              ref={focusDesktopToggle}
              className="sidebar-icon"
              type="button"
              aria-label="Expand sidebar"
              title="Expand sidebar"
              onClick={toggleDesktop}
            >
              <SidebarIcon />
            </button>
            <button
              className="sidebar-icon"
              type="button"
              aria-label="New exploration"
              title="New exploration"
              onClick={newExploration}
            >
              <NewExplorationIcon />
            </button>
            <button
              className="sidebar-icon"
              type="button"
              aria-label="Roadmaps"
              title="Roadmaps"
              onClick={() => go("/roadmaps")}
            >
              <RoadmapIcon />
            </button>
            <button
              className="sidebar-icon"
              type="button"
              data-exploration-search
              aria-label="Search explorations"
              title="Search explorations"
              onClick={(event) => openContentSearch(event.currentTarget)}
            >
              <SearchIcon />
            </button>
          </>
        ) : (
          contents(false)
        )}
        {!collapsed && (
          <div
            className="sidebar-resize-handle"
            role="separator"
            aria-label="Resize sidebar"
            aria-orientation="vertical"
            aria-valuemin={sizing.minimum}
            aria-valuemax={sizing.maximum}
            aria-valuenow={sizing.width}
            tabIndex={0}
            title="Drag to resize sidebar. Use arrow keys when focused."
            {...sizing.handlers}
          />
        )}
      </aside>
      <div className="learning-content">
        <div className="mobile-learning-brand">
          <button
            ref={trigger}
            type="button"
            className="sidebar-mobile-trigger"
            aria-label="Open saved explorations"
            aria-haspopup="dialog"
            aria-expanded={drawerOpen}
            onClick={() => {
              dialog.current?.showModal()
              // Safari ignores `focusVisible: false` for the dialog's initial focus, so
              // tap opens focus the drawer itself instead of ringing its first button.
              if (lastInputWasPointer.current) dialog.current?.focus({ preventScroll: true })
              setDrawerOpen(true)
            }}
          >
            <SidebarIcon />
          </button>
        </div>
        {children}
      </div>
      <dialog
        ref={dialog}
        className="learning-drawer"
        tabIndex={-1}
        aria-label="Saved explorations"
        onKeyDownCapture={(event) => {
          if (event.key === "Escape") {
            event.preventDefault()
            event.stopPropagation()
            closeDrawer()
          }
        }}
        onCancel={(event) => {
          event.preventDefault()
          closeDrawer()
        }}
        onClick={(event) => {
          if (event.target !== event.currentTarget) return
          const bounds = event.currentTarget.getBoundingClientRect()
          if (
            event.clientX < bounds.left ||
            event.clientX > bounds.right ||
            event.clientY < bounds.top ||
            event.clientY > bounds.bottom
          )
            closeDrawer()
        }}
      >
        {contents(true)}
      </dialog>
      {deleteFeedback &&
        createPortal(
          <div className="saved-chat-toast" role="status" aria-live="polite">
            <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
              <path
                d="m5 12 4 4L19 6"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            <span>{deleteFeedback}</span>
          </div>,
          drawerOpen && dialog.current ? dialog.current : document.body,
        )}
      {searchOpen && (
        <LearningSearch
          shared={
            route?.share ? { explorationId: route.explorationId, token: route.share } : undefined
          }
          onClose={closeContentSearch}
        />
      )}
      {deleteTarget && (
        <DeleteChatDialog
          title={deleteTarget.item.title}
          localOnly={!deleteTarget.token}
          pending={deletingId !== null}
          error={deleteError}
          onCancel={cancelDelete}
          onConfirm={() => void removeSaved()}
        />
      )}
    </div>
  )
}
