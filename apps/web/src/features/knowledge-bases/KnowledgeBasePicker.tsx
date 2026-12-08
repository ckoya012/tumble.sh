import { useKnowledgeCatalog } from "../../shared/lib/use-knowledge-catalog"
import { memo, useId, useRef, useState } from "react"
import { useDismissal } from "../../shared/lib/use-dismissal"
import type { KnowledgeBase, KnowledgeSettings } from "../../shared/lib/api"
import { KnowledgeBaseSelect } from "./KnowledgeBaseSelect"
import { knowledgeBaseName } from "./knowledge-base-options"
import { useKnowledgeBaseSettings } from "./use-knowledge-base-settings"

type Props = {
  explorationId: string
  nodeId: string
  nodeTitle: string
  current: KnowledgeBase
  token: string
  onApplied: (settings: KnowledgeSettings, message: string) => void
  onBusyChange: (busy: boolean) => void
}

export const KnowledgeBasePicker = memo(function KnowledgeBasePicker(props: Props) {
  return (
    <KnowledgeBaseController key={JSON.stringify([props.explorationId, props.token])} {...props} />
  )
})

function KnowledgeBaseController(props: Props) {
  const settings = useKnowledgeBaseSettings(
    props.explorationId,
    props.token,
    props.onApplied,
    props.onBusyChange,
  )
  return <KnowledgeBaseMenu key={props.nodeId} {...props} settings={settings} />
}

function KnowledgeBaseMenu({
  nodeId,
  nodeTitle,
  current,
  settings,
}: Props & { settings: ReturnType<typeof useKnowledgeBaseSettings> }) {
  useKnowledgeCatalog()
  const menu = useRef<HTMLDetailsElement>(null)
  const [open, setOpen] = useState(false)
  const [draft, setDraft] = useState<KnowledgeBase>(current)
  const selectId = useId()
  const [error, setError] = useState<string | null>(null)
  const { options, loading, saving } = settings
  const shownError = error ?? settings.catalogError
  function close(restoreFocus = false) {
    if (menu.current) menu.current.open = false
    setOpen(false)
    if (restoreFocus) menu.current?.querySelector("summary")?.focus()
  }
  useDismissal({ open, boundaries: [menu], onClose: () => close(), focusOutside: true })
  async function load() {
    setError(null)
    await settings.load()
  }
  async function apply(scope: "branch" | "conversation") {
    if (saving) return
    setError(null)
    try {
      if (await settings.apply(draft, scope, nodeId, nodeTitle)) close(true)
    } catch (failure) {
      if (menu.current) {
        setError(
          failure instanceof Error ? failure.message : "Could not change the knowledge base.",
        )
        menu.current.open = true
      }
    }
  }

  return (
    <details
      className="kb-menu"
      ref={menu}
      onToggle={(event) => {
        setOpen(event.currentTarget.open)
        if (event.currentTarget.open) {
          event.currentTarget
            .closest(".workspace-actions")
            ?.querySelectorAll<HTMLDetailsElement>("details[open]")
            .forEach((other) => {
              if (other !== event.currentTarget) other.open = false
            })
          setDraft(current)
          void load()
        }
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault()
          close(true)
        }
      }}
    >
      <summary
        className="share-button kb-button"
        aria-label="Change knowledge base"
        title={`Knowledge base: ${knowledgeBaseName(current)}`}
      >
        <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
          <path
            d="M12 6v15m0-15C9.8 4.3 6.5 4 3 4v15c3.5 0 6.8.3 9 2m0-15c2.2-1.7 5.5-2 9-2v15c-3.5 0-6.8.3-9 2"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      </summary>
      {open && (
        <section
          className="kb-popover"
          aria-label="Knowledge base settings"
          aria-busy={saving || loading || undefined}
        >
          {/* The title labels the dropdown, which starts with this panel's current sources. */}
          <h2>
            <label htmlFor={selectId}>Knowledge base</label>
          </h2>
          {loading && <p role="status">Loading knowledge bases…</p>}
          {options && (
            <>
              <KnowledgeBaseSelect
                id={selectId}
                value={draft}
                onChange={setDraft}
                options={options}
                disabled={saving}
              />
              <button
                type="button"
                className="kb-scope-button"
                disabled={saving}
                onClick={() => void apply("branch")}
              >
                <span>Apply to this branch</span>
                <small>Only "{nodeTitle}". Other panels keep their settings.</small>
              </button>
              <button
                type="button"
                className="kb-scope-button"
                disabled={saving}
                onClick={() => void apply("conversation")}
              >
                <span>Apply to entire conversation</span>
                <small>All panels, replacing any branch-specific choices.</small>
              </button>
              <p className="kb-future-note">
                Future answers and regenerations only. Saved answers and citations stay unchanged.
              </p>
              <div className="kb-footer">
                <button type="button" disabled={saving} onClick={() => close(true)}>
                  Cancel
                </button>
              </div>
            </>
          )}
          {!options && !loading && shownError && (
            <button type="button" className="kb-load-retry" onClick={() => void load()}>
              Retry loading knowledge bases
            </button>
          )}
          {saving && <p role="status">Saving knowledge base…</p>}
          {shownError && (
            <p className="kb-error" role="alert">
              {shownError}
            </p>
          )}
        </section>
      )}
    </details>
  )
}
