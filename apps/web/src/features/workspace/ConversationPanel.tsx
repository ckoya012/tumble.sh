import { useKnowledgeCatalog } from "../../shared/lib/use-knowledge-catalog"
import { useRevisionHistory } from "../answers/use-revision-history"
import { useSearchReveal } from "./use-search-reveal"
import { Button } from "@ui-sdk/react/button"
import {
  sourceDiscussion,
  sourceIndexedAt,
  sourceName,
  sourcePublishedAt,
} from "../../shared/lib/api"
import { turnTiming } from "../../shared/lib/latency"
import { AnswerRenderer, SourceExcerpt } from "../answers/answer-renderer"
import {
  memo,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type RefObject,
} from "react"
import type { ConversationNode, Turn } from "../../shared/lib/api"
import { AnswerGrounding } from "../answers/AnswerGrounding"
import { AnswerBoundary } from "../answers/AnswerBoundary"
import { Quiz } from "../learning/quiz/Quiz"
import { CopyAnswer } from "../answers/CopyAnswer"
import { AnswerActionIcon } from "../answers/AnswerActionIcon"
import { SelectionBranch } from "../answers/SelectionBranch"
import { AnswerVersions } from "../answers/RevisionHistory"
import { answerIslands, ConceptLinkContext } from "../answers/answer-islands"

/** Detects if an excerpt appears truncated and adds ellipsis where needed. */
function formatExcerpt(text: string): string {
  const trimmed = text.trim()
  if (!trimmed) return trimmed
  // Leading ellipsis: starts lowercase or with common word fragments (mid-word cut)
  const startsIncomplete =
    /^[a-z]/.test(trimmed) && !/^(a|an|i|if|in|is|it|of|on|or|so|to|up|us|we)\b/i.test(trimmed)
  // Trailing ellipsis: doesn't end with sentence-ending punctuation
  const endsIncomplete = !/[.!?"'\)\]]$/.test(trimmed)
  const prefix = startsIncomplete ? "…" : ""
  const suffix = endsIncomplete ? "…" : ""
  return `${prefix}${trimmed}${suffix}`
}

function revealPrompt(list: HTMLElement, prompt: HTMLElement) {
  const top = Math.max(
    0,
    list.scrollTop + prompt.getBoundingClientRect().top - list.getBoundingClientRect().top - 12,
  )
  if (Math.abs(list.scrollTop - top) < 1) return
  if (list.scrollTo) list.scrollTo({ top, behavior: "instant" })
  else list.scrollTop = top
}

const USER_SCROLL_EVENTS = ["wheel", "touchstart", "pointerdown", "keydown"] as const

/** Holds the latest prompt at the top of the list until the reader scrolls or interacts. */
function pinPrompt(list: HTMLElement, prompt: () => HTMLElement | null, onRelease: () => void) {
  const hold = () => {
    const current = prompt()
    if (current) revealPrompt(list, current)
  }
  const release = () => {
    for (const type of USER_SCROLL_EVENTS) list.removeEventListener(type, release)
    list.removeEventListener("scroll", hold)
    onRelease()
  }
  for (const type of USER_SCROLL_EVENTS) list.addEventListener(type, release, { passive: true })
  // Scrolls that no reader input preceded are layout clamps; put the prompt back.
  list.addEventListener("scroll", hold, { passive: true })
  hold()
  return release
}

function focusPromptEditor(list: HTMLElement, editor: HTMLTextAreaElement) {
  editor.focus({ preventScroll: true })
  editor.setSelectionRange(editor.value.length, editor.value.length)
  const prompt = editor.closest<HTMLElement>(".user-message")
  if (prompt) revealPrompt(list, prompt)
}

/** Topology only: the fields that do not change while an answer streams. */
export type NodeOutline = Pick<ConversationNode, "id" | "parent_id" | "title">

/** Workspace actions addressed by node id, so their identity survives streamed updates. */
export interface PanelActions {
  concept: (nodeId: string, concept: string, originTurnId: string) => void | Promise<void>
  followUp: (nodeId: string, prompt: string) => void
  retry: (nodeId: string, turnId: string, prompt: string) => void
  stop: (nodeId: string) => void
}

const Composer = memo(function Composer({
  nodeId,
  title,
  disabled,
  blocked,
  onSubmit,
}: {
  nodeId: string
  title: string
  disabled: boolean
  blocked: boolean
  onSubmit: (prompt: string) => void
}) {
  const [prompt, setPrompt] = useState("")
  const textarea = useRef<HTMLTextAreaElement>(null)
  useLayoutEffect(() => {
    if (!textarea.current) return
    // The minimum comes from CSS: one row on phones, a taller field on desktop.
    const minimum = parseFloat(getComputedStyle(textarea.current).minHeight) || 0
    textarea.current.style.height = "0px"
    textarea.current.style.height = `${Math.min(180, Math.max(minimum, textarea.current.scrollHeight))}px`
  }, [prompt])

  function submit(event: FormEvent) {
    event.preventDefault()
    const value = prompt.trim()
    if (!value || disabled || blocked) return
    setPrompt("")
    onSubmit(value)
  }

  return (
    <form className="composer" onSubmit={submit}>
      <label className="sr-only" htmlFor={`followup-${nodeId}`}>
        Ask a follow-up about "{title}"
      </label>
      <div className="composer-surface">
        <textarea
          ref={textarea}
          id={`followup-${nodeId}`}
          rows={1}
          maxLength={8000}
          enterKeyHint="send"
          value={prompt}
          disabled={disabled}
          onChange={(event) => setPrompt(event.target.value)}
          placeholder="Ask anything"
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault()
              event.currentTarget.form?.requestSubmit()
            }
          }}
        />
        <div className="composer-controls">
          <button
            type="submit"
            className="composer-send"
            disabled={disabled || blocked || !prompt.trim()}
            aria-label="Send follow-up"
            title="Send message"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true">
              <path d="M12 19V5m-6 6 6-6 6 6" />
            </svg>
          </button>
        </div>
      </div>
    </form>
  )
})

// Phones show the title at the top of the answer and repeat it in the header bar once it
// has scrolled away; styles/features/workspace-chrome.css reads data-title-scrolled.
function observeTitleScroll(title: HTMLElement | null) {
  const panel = title?.closest<HTMLElement>(".conversation-panel")
  const list = title?.closest<HTMLElement>(".turns")
  if (!title || !panel || !list || typeof IntersectionObserver === "undefined") return
  const observer = new IntersectionObserver(
    ([entry]) => panel.toggleAttribute("data-title-scrolled", !entry.isIntersecting),
    { root: list },
  )
  observer.observe(title)
  return () => {
    observer.disconnect()
    panel.removeAttribute("data-title-scrolled")
  }
}


function explorationPathTitles(nodeId: string, nodes: readonly NodeOutline[]): string[] {
  const titles: string[] = []
  const seen = new Set<string>()
  let current = nodes.find((candidate) => candidate.id === nodeId)
  while (current && !seen.has(current.id)) {
    seen.add(current.id)
    titles.push(current.title)
    current = nodes.find((candidate) => candidate.id === current?.parent_id)
  }
  return titles
}

function FirstAnswerRender({ turnId }: { turnId: string }) {
  useLayoutEffect(() => {
    const frame = requestAnimationFrame(() => turnTiming(turnId, "first_render_opportunity"))
    return () => cancelAnimationFrame(frame)
  }, [turnId])
  return null
}

function AssistantText({
  turn,
  nodeId,
  nodes,
  excluded,
  canWrite,
  onConcept,
}: {
  turn: Turn
  nodeId: string
  nodes: readonly NodeOutline[]
  excluded: string[]
  canWrite: boolean
  onConcept: PanelActions["concept"]
}) {
  const annotations =
    turn.concept_annotation_status && turn.concept_annotation_status !== "not_requested"
      ? turn.concept_annotations
      : undefined
  const sources = turn.sources
  const links = useMemo(
    () => ({ nodeId, nodes, canWrite, turnId: turn.id, sources: sources ?? [], onConcept }),
    [nodeId, nodes, canWrite, turn.id, sources, onConcept],
  )
  return (
    <ConceptLinkContext.Provider value={links}>
      <SelectionBranch
        enabled={canWrite && turn.status !== "running"}
        onBranch={(text) => onConcept(nodeId, text, turn.id)}
      >
        <div className="assistant-copy">
          <AnswerBoundary>
            <AnswerRenderer
              response={turn.response}
              annotations={annotations}
              excluded={excluded}
              streaming={turn.status === "running"}
              islands={answerIslands}
            />
            {turn.response && <FirstAnswerRender turnId={turn.id} />}
          </AnswerBoundary>
          {turn.status === "running" && <span className="stream-cursor" aria-hidden="true" />}
        </div>
      </SelectionBranch>
    </ConceptLinkContext.Provider>
  )
}

/** One saved exchange. Memoized so a streamed update re-renders only the turn that changed. */
const TurnView = memo(function TurnView({
  turn,
  index,
  latest,
  latestPromptRef,
  editorRef,
  editing,
  editedPrompt,
  setEditing,
  setEditedPrompt,
  nodeId,
  explorationId,
  nodes,
  excluded,
  history,
  highlighted,
  running,
  canGenerate,
  canWrite,
  streamOwned,
  token,
  actions,
}: {
  turn: Turn
  index: number
  latest: boolean
  latestPromptRef: RefObject<HTMLDivElement | null>
  editorRef: RefObject<HTMLTextAreaElement | null>
  editing: boolean
  editedPrompt: string
  setEditing: (turnId: string | null) => void
  setEditedPrompt: (prompt: string) => void
  nodeId: string
  explorationId: string
  nodes: readonly NodeOutline[]
  excluded: string[]
  history: ReturnType<typeof useRevisionHistory>
  highlighted: boolean
  running: boolean
  canGenerate: boolean
  canWrite: boolean
  streamOwned: boolean
  token: string | null
  actions: PanelActions
}) {
  // Source names come from the knowledge catalog; a catalog update must reach memoized turns.
  useKnowledgeCatalog()
  return (
    <AnswerVersions
      turn={turn}
      history={history.turns}
      loading={history.loading}
      error={history.error}
      onRetry={history.retry}
    >
      {(answer, historical, pager) => (
        <section
          className="turn"
          data-turn-id={turn.id}
          data-search-target={highlighted || undefined}
          tabIndex={-1}
          aria-label={`Saved answer ${index + 1}`}
          aria-busy={turn.status === "running"}
        >
          <div className="user-message" ref={latest ? latestPromptRef : undefined}>
            <span>YOU / {String(index + 1).padStart(2, "0")}</span>
            {editing ? (
              <form
                className="prompt-edit"
                onSubmit={(event) => {
                  event.preventDefault()
                  const prompt = editedPrompt.trim()
                  if (!prompt || prompt === turn.prompt.trim() || running || !canGenerate) return
                  setEditing(null)
                  actions.retry(nodeId, turn.id, prompt)
                }}
              >
                <textarea
                  ref={editorRef}
                  aria-label="Edit user prompt"
                  rows={3}
                  maxLength={8000}
                  value={editedPrompt}
                  onChange={(event) => setEditedPrompt(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing) return
                    if (event.key === "Escape") {
                      event.preventDefault()
                      setEditing(null)
                    }
                    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                      event.preventDefault()
                      event.currentTarget.form?.requestSubmit()
                    }
                  }}
                />
                <div className="prompt-edit-actions">
                  <button
                    type="button"
                    className="prompt-edit-cancel"
                    onClick={() => setEditing(null)}
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    className="prompt-edit-send"
                    aria-label="Send edited prompt"
                    title="Send edited prompt and regenerate answer"
                    disabled={
                      !editedPrompt.trim() ||
                      editedPrompt.trim() === turn.prompt.trim() ||
                      running ||
                      !canGenerate
                    }
                  >
                    Send
                  </button>
                </div>
              </form>
            ) : (
              <p className="user-prompt">{historical ? answer.prompt : turn.prompt}</p>
            )}
          </div>
          {!editing && (
            <div className="turn-actions prompt-actions" role="group" aria-label="Prompt actions">
              <CopyAnswer
                key={`prompt-${answer.id}`}
                response={historical ? answer.prompt : turn.prompt}
                kind="prompt"
              />
              {canGenerate && !historical && !running && !turn.optimistic_previous && (
                <Button
                  type="button"
                  className="turn-action"
                  aria-label="Edit prompt"
                  title="Edit prompt"
                  onClick={() => {
                    setEditing(turn.id)
                    setEditedPrompt(turn.prompt)
                  }}
                >
                  <AnswerActionIcon name="edit" />
                </Button>
              )}
            </div>
          )}
          <div className="assistant-message">
            {answer.context_stale && (
              <p className="source-empty" role="note">
                An earlier answer changed. This saved answer uses the previous context; regenerate
                it to update.
              </p>
            )}
            <div className="answer-toolbar">
              <span className="speaker">ANSWER</span>
              {turn.status === "running" && !streamOwned && (
                <span role="status">Checking generation…</span>
              )}
            </div>
            {turn.optimistic_previous &&
              (turn.status === "running" ? (
                <p className="source-empty" role="status" aria-label="Preparing replacement answer">
                  Preparing new answer…
                </p>
              ) : (
                <p className="source-empty" role="note">
                  Previous saved answer. The replacement has not been confirmed yet.
                </p>
              ))}
            {turn.status === "running" &&
              streamOwned &&
              !answer.response &&
              !turn.optimistic_previous && (
                <p className="source-empty" role="status">
                  {turn.generation_phase === "generating"
                    ? "Generating answer…"
                    : "Preparing this answer…"}
                </p>
              )}
            <AssistantText
              key={answer.id}
              turn={answer}
              nodeId={nodeId}
              nodes={nodes}
              excluded={excluded}
              canWrite={canGenerate && !historical && !turn.optimistic_previous}
              onConcept={actions.concept}
            />
            <AnswerGrounding status={answer.retrieval_status} sources={answer.sources} />
            {answer.sources && answer.sources.length > 0 && (
              <details className="answer-sources">
                <summary>
                  <svg className="answer-sources-chevron" viewBox="0 0 16 16" aria-hidden="true">
                    <path d="m4 6 4 4 4-4" />
                  </svg>
                  Sources ({answer.sources.length})
                </summary>
                <ol>
                  {answer.sources.map((source) => (
                    <li key={source.number}>
                      <a href={source.article_url} target="_blank" rel="noreferrer">
                        [{source.number}] {source.title}
                      </a>
                      <span className="source-discussion">
                        {sourceName(source)}
                        {sourcePublishedAt(source) && (
                          <>
                            {" "}
                            · Published{" "}
                            <time dateTime={sourcePublishedAt(source)!}>
                              {new Date(sourcePublishedAt(source)!).toLocaleDateString()}
                            </time>
                          </>
                        )}
                        {sourceIndexedAt(source) && (
                          <>
                            {" "}
                            · Saved{" "}
                            <time dateTime={sourceIndexedAt(source)!}>
                              {new Date(sourceIndexedAt(source)!).toLocaleDateString()}
                            </time>
                          </>
                        )}
                      </span>
                      {sourceDiscussion(source) && (
                        <a
                          className="source-discussion"
                          href={sourceDiscussion(source)}
                          target="_blank"
                          rel="noreferrer"
                        >
                          {!source.provider || source.provider === "hacker_news"
                            ? "HN discussion"
                            : "Discussion"}
                        </a>
                      )}
                      <blockquote
                        id={`evidence-${answer.id}-${source.number}`}
                        tabIndex={-1}
                        aria-label={`Saved passage for citation ${source.number}`}
                      >
                        <SourceExcerpt text={formatExcerpt(source.excerpt)} />
                      </blockquote>
                    </li>
                  ))}
                </ol>
              </details>
            )}
            {pager}
            {answer.status === "completed" && (historical || turn.status === "completed") && (
              <div className="turn-actions" role="group" aria-label="Answer actions">
                <CopyAnswer key={answer.id} response={answer.response} />
                {canGenerate && !historical && !running && (
                  <>
                    <button
                      type="button"
                      className="turn-action"
                      aria-label="Regenerate answer"
                      title="Regenerate answer"
                      onClick={() => actions.retry(nodeId, turn.id, turn.prompt)}
                    >
                      <AnswerActionIcon name="regenerate" />
                    </button>
                  </>
                )}
                {canWrite && token && !turn.optimistic_previous && (
                  <Quiz
                    key={`quiz-${answer.id}`}
                    explorationId={explorationId}
                    turnId={answer.id}
                    token={token}
                  />
                )}
              </div>
            )}
            {(historical ? answer.status : turn.status) === "failed" && (
              <div className="turn-error" role="alert">
                <p>{(historical ? answer.error : turn.error) ?? "Generation interrupted."}</p>
                {canGenerate && !historical && !running && (
                  <button
                    type="button"
                    className="turn-action"
                    aria-label="Retry answer"
                    title="Retry answer"
                    onClick={() => actions.retry(nodeId, turn.id, turn.prompt)}
                  >
                    <AnswerActionIcon name="regenerate" />
                  </button>
                )}
              </div>
            )}
          </div>
        </section>
      )}
    </AnswerVersions>
  )
})

export const ConversationPanel = memo(function ConversationPanel({
  node,
  nodes,
  canWrite,
  mutationPending = false,
  active,
  streamOwned,
  panelRef,
  actions,
  loadError,
  onLoadRetry,
  token,
  share,
  searchTurnId,
}: {
  node: ConversationNode
  nodes: readonly NodeOutline[]
  canWrite: boolean
  mutationPending?: boolean
  active: boolean
  streamOwned: boolean
  panelRef?: (element: HTMLElement | null) => void
  actions: PanelActions
  loadError?: string
  onLoadRetry: () => void
  token: string | null
  share: string | null
  searchTurnId?: string | null
}) {
  const { turnsRef, bindTurns, searchHighlight, searchMissing } = useSearchReveal(
    node.id,
    searchTurnId,
    active,
    node.turns_loaded !== false,
  )
  const latestPromptRef = useRef<HTMLDivElement>(null)
  const scrollOnAppend = useRef(false)
  const releasePin = useRef<(() => void) | null>(null)
  const previousTurnCount = useRef(node.turns.length)
  useLayoutEffect(() => {
    const appended = node.turns.length > previousTurnCount.current
    previousTurnCount.current = node.turns.length
    const list = turnsRef.current
    const prompt = latestPromptRef.current
    if (!appended || !scrollOnAppend.current) {
      // Scroll only this panel, never the document or horizontal branch viewport. Keep the
      // new prompt at the top while its answer arrives: replacing the pending turn with the
      // saved one briefly shortens the list, and WebKit clamps the scroll position then.
      if (releasePin.current && list && prompt) revealPrompt(list, prompt)
    } else {
      scrollOnAppend.current = false
      // data-follow-up gives the newest turn a full-height minimum
      // (styles/features/answers.css), so its prompt can reach the top before the answer.
      if (list && prompt) {
        list.setAttribute("data-follow-up", "")
        releasePin.current?.()
        releasePin.current = pinPrompt(
          list,
          () => latestPromptRef.current,
          () => (releasePin.current = null),
        )
      }
    }
  }, [node.turns])
  useLayoutEffect(() => () => releasePin.current?.(), [])
  const [editingTurn, setEditingTurn] = useState<string | null>(null)
  const [editedPrompt, setEditedPrompt] = useState("")
  const editorRef = useRef<HTMLTextAreaElement>(null)
  useLayoutEffect(() => {
    if (!editingTurn || !editorRef.current || !turnsRef.current) return
    // Focus without allowing the browser to move the document or branch viewport.
    focusPromptEditor(turnsRef.current, editorRef.current)
  }, [editingTurn])
  const excludedKey = explorationPathTitles(node.id, nodes).join("\0")
  const excluded = useMemo(() => excludedKey.split("\0"), [excludedKey])
  const running = node.turns.some((turn) => turn.status === "running")
  const canGenerate = canWrite && !mutationPending
  const history = useRevisionHistory({
    explorationId: node.exploration_id,
    nodeId: node.id,
    token,
    share,
    revisionKey: node.turns
      .filter((turn) => turn.revises_turn_id && !turn.id.startsWith("pending-"))
      .map((turn) => turn.id)
      .join(","),
    enabled:
      node.turns_loaded !== false &&
      node.turns.some((turn) => turn.revises_turn_id && !turn.id.startsWith("pending-")),
  })
  const { followUp } = actions
  const submitFollowUp = useCallback(
    (prompt: string) => {
      scrollOnAppend.current = true
      followUp(node.id, prompt)
    },
    [followUp, node.id],
  )
  return (
    <article
      className="conversation-panel"
      data-active={active || undefined}
      ref={panelRef}
      aria-labelledby={`node-${node.id}`}
    >
      <header className="panel-header">
        <div>
          <span>DEPTH / {String(node.depth).padStart(2, "0")}</span>
          {running && streamOwned ? (
            <button className="stop-button" onClick={() => actions.stop(node.id)}>
              ■ Stop generating
            </button>
          ) : (
            <i aria-hidden="true" />
          )}
        </div>
        <h2 id={`node-${node.id}`} tabIndex={-1}>
          {node.title}
        </h2>
      </header>
      <div className="turns" ref={bindTurns}>
        <p className="turns-title" aria-hidden="true" ref={observeTitleScroll}>
          {node.title}
        </p>
        {searchMissing && (
          <p className="source-empty" role="status">
            The searched answer changed or is no longer current. Showing the latest saved answers.
          </p>
        )}
        {loadError ? (
          <p role="alert">
            {loadError} <button onClick={onLoadRetry}>Retry loading panel</button>
          </p>
        ) : (
          node.turns_loaded === false && <p role="status">Loading answers…</p>
        )}
        {node.turns_loaded !== false && node.turns.length === 0 && (
          <p className="empty-turn" role="status">
            Preparing this answer…
          </p>
        )}
        {node.turns.map((turn, index) => (
          <TurnView
            key={turn.id}
            turn={turn}
            index={index}
            latest={index === node.turns.length - 1}
            latestPromptRef={latestPromptRef}
            editorRef={editorRef}
            editing={editingTurn === turn.id}
            editedPrompt={editingTurn === turn.id ? editedPrompt : ""}
            setEditing={setEditingTurn}
            setEditedPrompt={setEditedPrompt}
            nodeId={node.id}
            explorationId={node.exploration_id}
            nodes={nodes}
            excluded={excluded}
            history={history}
            highlighted={searchHighlight === turn.id}
            running={running}
            canGenerate={canGenerate}
            canWrite={canWrite}
            streamOwned={streamOwned}
            token={token}
            actions={actions}
          />
        ))}
      </div>
      {canWrite ? (
        <Composer
          key={node.id}
          nodeId={node.id}
          title={node.title}
          blocked={mutationPending}
          disabled={running || node.turns_loaded === false}
          onSubmit={submitFollowUp}
        />
      ) : (
        <p className="read-only-note">READ-ONLY CONVERSATION</p>
      )}
    </article>
  )
})
