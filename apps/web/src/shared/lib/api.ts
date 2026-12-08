import { isExternalLink } from "./external-links"
import {
  knowledgeSourceName,
  knowledgeSourceDescription,
  parsePublicKnowledgeCatalog,
  publishKnowledgeCatalog,
  type KnowledgeBaseOption,
} from "./knowledge-catalog"
export type { KnowledgeBaseOption } from "./knowledge-catalog"
import type { QuizTiming } from "../../features/learning/quiz/quiz-latency"
import { notifyExplorationChanged } from "./storage"

export type KnowledgeBase = "general" | "hacker_news" | string[]
function isKnowledgeBase(value: unknown): value is KnowledgeBase {
  return (
    value === "general" ||
    value === "hacker_news" ||
    (Array.isArray(value) &&
      value.length <= 32 &&
      value.every(
        (id) => typeof id === "string" && /^[a-z0-9_]{1,64}$/.test(id) && id !== "general",
      ) &&
      new Set(value).size === value.length)
  )
}

export interface KnowledgeSettings {
  exploration_id: string
  knowledge_base: KnowledgeBase
  nodes: { id: string; knowledge_base: KnowledgeBase | null }[]
}

export type KnowledgeSource = {
  number: number
  title: string
  article_url: string
  excerpt: string
  score: number
} & (
  | { provider: string; metadata: Record<string, unknown>; hn_id?: never; discussion_url?: never }
  | { provider?: never; metadata?: never; hn_id: number; discussion_url: string }
)

export function sourceName(source: KnowledgeSource): string {
  const provider = source.provider ?? "hacker_news"
  return knowledgeSourceName(provider)
}
export function sourceDescription(source: KnowledgeSource): string {
  const provider = source.provider ?? "hacker_news"
  return knowledgeSourceDescription(provider)
}
export function sourcePublishedAt(source: KnowledgeSource): string | null {
  const date = source.metadata?.published_at
  return typeof date === "string" && Number.isFinite(Date.parse(date)) ? date : null
}

export function sourceIndexedAt(source: KnowledgeSource): string | null {
  const date = source.metadata?.indexed_at
  return typeof date === "string" && Number.isFinite(Date.parse(date)) ? date : null
}

/**
 * The separate discussion link of a source, if any. A discussion source (HN comments) already
 * links to its thread, so it has none. Old snapshots can still arrive from saved shares or an
 * older API.
 */
export function sourceDiscussion(source: KnowledgeSource): string | undefined {
  const url = source.provider ? source.metadata?.discussion_url : source.discussion_url
  return isExternalLink(url) && url !== source.article_url ? url : undefined
}

export interface Exploration {
  id: string
  title: string
  root_node_id: string
  knowledge_base?: KnowledgeBase
  created_at: string
}

type TurnStatus = "running" | "completed" | "failed"

export interface Turn {
  knowledge_base?: KnowledgeBase
  id: string
  node_id: string
  prompt: string
  response: string
  status: TurnStatus
  error: string | null
  created_at: string
  completed_at: string | null
  request_key?: string | null
  revises_turn_id?: string | null
  context_stale?: boolean
  retrieval_status?: "not_requested" | "matched" | "no_matches"
  sources?: KnowledgeSource[]
  concept_annotations?: string[]
  concept_annotation_status?: "not_requested" | "pending" | "ready" | "failed"
  generation_phase?: "preparing" | "generating"
  /** Browser-only overlay; never part of the server contract. */
  optimistic_previous?: Turn
}

export interface ConversationNode {
  knowledge_base?: KnowledgeBase | null
  id: string
  exploration_id: string
  parent_id: string | null
  origin_turn_id?: string | null
  origin_prompt?: string | null
  origin_turn_number?: number | null
  title: string
  depth: number
  created_at: string
  turns: Turn[]
  turns_loaded?: boolean
  turn_count?: number
}

export interface ExplorationData {
  exploration: Exploration
  nodes: ConversationNode[]
  can_write: boolean
}

export interface CreatedExploration {
  roadmap_context?: boolean
  bootstrap?: ExplorationData
  exploration_id: string
  root_node_id: string
  write_token: string
}

type CreatedNode = Omit<ConversationNode, "turns"> & { created: boolean }

export type ShareScope = { scope: "path"; node_id: string } | { scope: "all" }

export type StreamEvent =
  | { type: "snapshot"; turn: Turn }
  | {
      type: "start"
      turn_id: string
      knowledge_base?: KnowledgeBase
      sources?: KnowledgeSource[]
      retrieval_status?: Turn["retrieval_status"]
    }
  | { type: "text"; text: string }
  | { type: "concept"; text: string }
  | {
      type: "done"
      turn_id: string
      concept_annotations?: string[]
      concept_annotation_status?: Turn["concept_annotation_status"]
    }
  | { type: "error"; message: string; retryable: boolean }

interface ApiError {
  error?: string
  message?: string
}

const baseUrl = import.meta.env.VITE_API_URL?.replace(/\/$/, "") ?? ""

export class ApiRequestError extends Error {
  constructor(
    message: string,
    public readonly status: number,
  ) {
    super(message)
    this.name = "ApiRequestError"
  }
}
async function errorFor(response: Response): Promise<Error> {
  try {
    const detail = (await response.json()) as ApiError
    return new ApiRequestError(
      detail.message ?? detail.error ?? `Request failed (${response.status})`,
      response.status,
    )
  } catch {
    return new ApiRequestError(`Request failed (${response.status})`, response.status)
  }
}

function authorization(token?: string | null): HeadersInit {
  return token ? { Authorization: `Bearer ${token}` } : {}
}

async function jsonRequest<T>(path: string, init: RequestInit = {}): Promise<T> {
  const response = await fetch(`${baseUrl}${path}`, {
    ...init,
    headers: { Accept: "application/json", ...init.headers },
  })
  if (!response.ok) throw await errorFor(response)
  if (init.method && init.method !== "GET") {
    const id = path.match(/^\/api\/explorations\/([^/?]+)/)?.[1]
    if (id) notifyExplorationChanged(decodeURIComponent(id))
  }
  return response.json() as Promise<T>
}

export interface ArticleSuggestion {
  id?: string
  provider?: string
  source_name?: string
  hn_id?: number | null
  title: string
  article_url: string
  discussion_url?: string | null
  shared_at: string
  published_at: string | null
}
export interface ArticleSuggestions {
  status: "ready" | "disabled" | "unavailable"
  items: ArticleSuggestion[]
}
export function fetchArticleSuggestions(signal?: AbortSignal): Promise<ArticleSuggestions> {
  return jsonRequest("/api/article-suggestions", { signal })
}

export async function fetchKnowledgeBases(signal?: AbortSignal): Promise<KnowledgeBaseOption[]> {
  const catalog = parsePublicKnowledgeCatalog(
    await jsonRequest<unknown>("/api/knowledge-bases", { signal }),
  )
  if (!signal?.aborted) publishKnowledgeCatalog(catalog)
  return catalog
}
export function updateKnowledgeBase(
  id: string,
  token: string,
  knowledgeBase: KnowledgeBase,
  nodeId?: string,
): Promise<KnowledgeSettings> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/knowledge-base`, {
    method: "PATCH",
    headers: { ...authorization(token), "Content-Type": "application/json" },
    body: JSON.stringify(
      nodeId
        ? { scope: "branch", node_id: nodeId, knowledge_base: knowledgeBase }
        : { scope: "conversation", knowledge_base: knowledgeBase },
    ),
  })
}

interface RoadmapSelection {
  roadmap_id: string
  version: number
  topic_id: string
}

export function createExploration(
  topic: string,
  signal?: AbortSignal,
  knowledgeBase: KnowledgeBase = "general",
  roadmap?: RoadmapSelection,
): Promise<CreatedExploration> {
  return jsonRequest("/api/explorations", {
    method: "POST",
    signal,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      topic,
      ...(knowledgeBase !== "general" ? { knowledge_base: knowledgeBase } : {}),
      ...(roadmap ? { roadmap } : {}),
    }),
  })
}

export function fetchExploration(
  id: string,
  token?: string | null,
  share?: string | null,
  signal?: AbortSignal,
  metadataOnly = false,
): Promise<ExplorationData> {
  return jsonRequest(
    `/api/explorations/${encodeURIComponent(id)}${metadataOnly ? "?metadata=true" : ""}`,
    {
      signal,
      headers: {
        ...authorization(token),
        ...(share ? { "X-Share-Token": share } : {}),
      },
    },
  )
}

export async function deleteExploration(id: string, token: string): Promise<void> {
  const response = await fetch(`${baseUrl}/api/explorations/${encodeURIComponent(id)}`, {
    method: "DELETE",
    headers: authorization(token),
  })
  if (!response.ok) throw await errorFor(response)
  notifyExplorationChanged(id)
}

export function createChild(
  explorationId: string,
  parentId: string,
  concept: string,
  token: string,
  originTurnId?: string,
): Promise<CreatedNode> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(explorationId)}/nodes`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...authorization(token) },
    body: JSON.stringify({
      parent_id: parentId,
      concept,
      ...(originTurnId ? { origin_turn_id: originTurnId } : {}),
    }),
  })
}

export function createShare(
  explorationId: string,
  token: string,
  scope: ShareScope,
): Promise<{ share_token: string }> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(explorationId)}/share`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...authorization(token) },
    body: JSON.stringify(scope),
  })
}

export interface ShareListing {
  id: string
  node_id: string | null
  title: string | null
  created_at: string
}

export function listShares(explorationId: string, token: string): Promise<ShareListing[]> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(explorationId)}/shares`, {
    headers: authorization(token),
  })
}

export async function revokeShare(
  explorationId: string,
  shareId: string,
  token: string,
): Promise<void> {
  const response = await fetch(
    `${baseUrl}/api/explorations/${encodeURIComponent(explorationId)}/shares/${encodeURIComponent(shareId)}`,
    {
      method: "DELETE",
      headers: authorization(token),
    },
  )
  if (!response.ok) throw await errorFor(response)
  notifyExplorationChanged(explorationId)
}

function decodeEvent(block: string): StreamEvent | null {
  let event = ""
  const data: string[] = []
  for (const line of block.split("\n")) {
    if (line.startsWith("event:")) event = line.slice(6).trim()
    if (line.startsWith("data:")) data.push(line.slice(5).trimStart())
  }
  if (!event || data.length === 0) return null

  const payload = JSON.parse(data.join("\n")) as Record<string, unknown>
  if (
    event === "snapshot" &&
    typeof payload.id === "string" &&
    typeof payload.node_id === "string" &&
    typeof payload.response === "string" &&
    ["running", "completed", "failed"].includes(String(payload.status))
  ) {
    return { type: "snapshot", turn: payload as unknown as Turn }
  }
  if (event === "start" || event === "done") {
    if (typeof payload.turn_id === "string") {
      if (event === "start")
        return {
          type: event,
          turn_id: payload.turn_id,
          ...(isKnowledgeBase(payload.knowledge_base)
            ? { knowledge_base: payload.knowledge_base }
            : {}),
          ...(Array.isArray(payload.sources)
            ? { sources: payload.sources as KnowledgeSource[] }
            : {}),
          ...(["matched", "no_matches", "not_requested"].includes(String(payload.retrieval_status))
            ? { retrieval_status: payload.retrieval_status as Turn["retrieval_status"] }
            : {}),
        }
      return {
        type: event,
        turn_id: payload.turn_id,
        ...(Array.isArray(payload.concept_annotations) &&
        payload.concept_annotations.every((term) => typeof term === "string")
          ? { concept_annotations: payload.concept_annotations as string[] }
          : {}),
        ...(["not_requested", "pending", "ready", "failed"].includes(
          String(payload.concept_annotation_status),
        )
          ? {
              concept_annotation_status:
                payload.concept_annotation_status as Turn["concept_annotation_status"],
            }
          : {}),
      }
    }
  }
  if (event === "text" || event === "concept") {
    if (typeof payload.text === "string") return { type: event, text: payload.text }
  }
  if (event === "error" && typeof payload.message === "string") {
    return { type: "error", message: payload.message, retryable: payload.retryable !== false }
  }
  return null
}

export async function streamTurn(
  explorationId: string,
  nodeId: string,
  prompt: string,
  token: string,
  onEvent: (event: StreamEvent) => void,
  signal?: AbortSignal,
  reviseId?: string,
  requestKey?: string,
): Promise<void> {
  const response = await fetch(
    `${baseUrl}/api/explorations/${encodeURIComponent(explorationId)}/nodes/${encodeURIComponent(nodeId)}/turns${reviseId ? `/${encodeURIComponent(reviseId)}/revise` : ""}`,
    {
      method: "POST",
      signal,
      headers: {
        Accept: "text/event-stream",
        "Content-Type": "application/json",
        ...authorization(token),
        ...(requestKey ? { "Idempotency-Key": requestKey } : {}),
      },
      body: JSON.stringify({ prompt }),
    },
  )
  if (!response.ok) throw await errorFor(response)
  if (!response.body) throw new Error("The response stream was unavailable.")

  const reader = response.body.getReader()
  const decoder = new TextDecoder()
  let buffer = ""
  let terminal = false

  const emit = (block: string) => {
    const event = decodeEvent(block)
    if (!event) return
    if (event.type === "done" || event.type === "error" || event.type === "snapshot")
      terminal = true
    onEvent(event)
    if (event.type === "start" || event.type === "done" || event.type === "error")
      notifyExplorationChanged(explorationId)
  }

  try {
    while (true) {
      const { done, value } = await reader.read()
      buffer = `${buffer}${decoder.decode(value, { stream: !done })}`.replaceAll("\r\n", "\n")
      let boundary = buffer.indexOf("\n\n")
      while (boundary >= 0) {
        emit(buffer.slice(0, boundary))
        buffer = buffer.slice(boundary + 2)
        boundary = buffer.indexOf("\n\n")
      }
      if (done) break
    }
    if (buffer.trim()) emit(buffer)
    if (!terminal) throw new Error("The stream ended before the response completed.")
  } finally {
    reader.releaseLock()
    notifyExplorationChanged(explorationId)
  }
}

function readHeaders(token?: string | null, share?: string | null): HeadersInit {
  return { ...authorization(token), ...(share ? { "X-Share-Token": share } : {}) }
}
export function fetchNodeTurns(
  id: string,
  node: string,
  token?: string | null,
  share?: string | null,
  signal?: AbortSignal,
): Promise<Turn[]> {
  return jsonRequest(
    `/api/explorations/${encodeURIComponent(id)}/nodes/${encodeURIComponent(node)}/turns`,
    { signal, headers: readHeaders(token, share) },
  )
}
export function fetchTurn(
  id: string,
  node: string,
  turn: string,
  token?: string | null,
  share?: string | null,
  signal?: AbortSignal,
): Promise<Turn> {
  return jsonRequest(
    `/api/explorations/${encodeURIComponent(id)}/nodes/${encodeURIComponent(node)}/turns/${encodeURIComponent(turn)}`,
    { signal, headers: readHeaders(token, share) },
  )
}
export function fetchHistory(
  id: string,
  node: string,
  token?: string | null,
  share?: string | null,
  signal?: AbortSignal,
): Promise<Turn[]> {
  return jsonRequest(
    `/api/explorations/${encodeURIComponent(id)}/nodes/${encodeURIComponent(node)}/history`,
    { signal, headers: readHeaders(token, share) },
  )
}
interface SearchSegment {
  text: string
  matched: boolean
}
export interface LearningSearchHit {
  exploration_id: string
  exploration_title: string
  node_id: string
  node_title: string
  turn_id: string | null
  kind: "topic" | "exchange"
  excerpt: SearchSegment[]
}
export interface LearningSearchCursor {
  query_hash: string
  exploration_id: string
  created_at: string
  id: string
  row_type: number
}
export interface LearningSearchPage {
  items: LearningSearchHit[]
  next_cursor: LearningSearchCursor | null
}
export async function searchExploration(
  id: string,
  query: string,
  token: string | null,
  share: string | null,
  cursor: LearningSearchCursor | null,
  signal: AbortSignal,
): Promise<LearningSearchPage> {
  // Read-only POST: never publish a mutation hint or put query/capabilities in the URL.
  const response = await fetch(`${baseUrl}/api/explorations/${encodeURIComponent(id)}/search`, {
    method: "POST",
    signal,
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      ...readHeaders(token, share),
    },
    body: JSON.stringify({ query, cursor, limit: 5 }),
  })
  if (!response.ok) throw await errorFor(response)
  return response.json() as Promise<LearningSearchPage>
}

export interface LearningQuiz {
  id: string
  turn_id: string
  questions: { question: string; choices: string[] }[]
}
export interface QuizGrade {
  score: number
  total: number
  feedback: { correct: number; explanation: string; selected: number }[]
}
export async function createQuiz(
  id: string,
  turnId: string,
  token: string,
  signal?: AbortSignal,
  timing?: QuizTiming,
  onQuestions?: (quiz: LearningQuiz) => void,
): Promise<LearningQuiz> {
  timing?.mark("request_start")
  const response = await fetch(`${baseUrl}/api/explorations/${encodeURIComponent(id)}/quizzes`, {
    method: "POST",
    signal,
    headers: {
      Accept: onQuestions ? "application/x-ndjson" : "application/json",
      ...authorization(token),
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ turn_id: turnId }),
  })
  timing?.headers(response.headers)
  if (response.ok) notifyExplorationChanged(id)
  timing?.mark("body_read_start")
  if (response.ok && response.headers.get("content-type")?.includes("application/x-ndjson")) {
    if (!response.body) throw new Error("Quiz stream was empty. Try again.")
    const reader = response.body.getReader()
    const decoder = new TextDecoder()
    let buffer = ""
    let ready: LearningQuiz | undefined
    try {
      while (true) {
        const { value, done } = await reader.read()
        buffer += decoder.decode(value, { stream: !done })
        if (buffer.length > 65536) throw new Error("Quiz response was too large.")
        let newline: number
        while ((newline = buffer.indexOf("\n")) >= 0) {
          const line = buffer.slice(0, newline)
          buffer = buffer.slice(newline + 1)
          if (!line.trim()) continue
          const event = JSON.parse(line) as { type: string; quiz?: LearningQuiz; message?: string }
          if (event.type === "error")
            throw new Error(event.message ?? "Couldn't prepare this quiz.")
          if (event.type === "questions" && event.quiz) {
            timing?.mark("api_ready")
            onQuestions?.(event.quiz)
          }
          if (event.type === "ready" && event.quiz) ready = event.quiz
        }
        if (done) break
      }
      if (!ready || buffer.trim()) throw new Error("Quiz generation was interrupted. Try again.")
      timing?.mark("body_received")
      timing?.mark("json_decoded")
      timing?.mark("api_ready")
      return ready
    } finally {
      await reader.cancel().catch(() => {})
      reader.releaseLock()
    }
  }
  const text = await response.text()
  timing?.mark("body_received")
  let body: unknown
  try {
    body = JSON.parse(text)
  } catch (error) {
    if (!response.ok)
      throw new ApiRequestError(`Request failed (${response.status})`, response.status)
    throw error
  } finally {
    timing?.mark("json_decoded")
  }
  if (!response.ok) {
    const detail = body as ApiError | null
    throw new ApiRequestError(
      detail?.message ?? detail?.error ?? `Request failed (${response.status})`,
      response.status,
    )
  }
  timing?.mark("api_ready")
  return body as LearningQuiz
}
export function gradeQuiz(
  id: string,
  quizId: string,
  choices: number[],
  token: string,
  signal?: AbortSignal,
): Promise<QuizGrade> {
  return jsonRequest(
    `/api/explorations/${encodeURIComponent(id)}/quizzes/${encodeURIComponent(quizId)}/attempts`,
    {
      method: "POST",
      signal,
      headers: { ...authorization(token), "Content-Type": "application/json" },
      body: JSON.stringify({ choices }),
    },
  )
}

interface SummaryItem {
  text: string
  sources: number[]
}
export interface LearningSummary {
  id: string
  created_at: string
  stale: boolean
  total_answers: number
  shortened: boolean
  content: { concepts: SummaryItem[]; connections: SummaryItem[]; next_steps: SummaryItem[] }
  sources: {
    turn_id: string
    node_id: string
    title: string
    question: string
    shortened: boolean
  }[]
}
export function fetchSummary(
  id: string,
  token: string,
  signal?: AbortSignal,
): Promise<LearningSummary | null> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/summaries`, {
    signal,
    headers: authorization(token),
  })
}
export function createSummary(
  id: string,
  token: string,
  signal?: AbortSignal,
): Promise<LearningSummary> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/summaries`, {
    method: "POST",
    signal,
    headers: authorization(token),
  })
}

export interface SketchStroke {
  tool: "pen" | "eraser"
  color: string
  points: [number, number][]
}
export interface SketchDocument {
  strokes: SketchStroke[]
  focus: string
  interpretation: string
}
interface SketchFeedbackItem {
  text: string
  sources: number[]
}
export interface SketchBoard {
  revision: number
  document: SketchDocument
  recognition: { interpretation: string; uncertainties: string[] } | null
  recognition_stale: boolean
  assessment: { correct: SketchFeedbackItem[]; improvements: SketchFeedbackItem[] } | null
  assessment_stale: boolean
  assessment_sources: LearningSummary["sources"]
  assessment_total_answers: number
  assessment_shortened: boolean
  vision_available: boolean
  vision_provider: string | null
  assessment_available: boolean
  updated_at: string | null
}
export function fetchSketchboard(
  id: string,
  token: string,
  signal?: AbortSignal,
): Promise<SketchBoard> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/sketchboard`, {
    signal,
    headers: authorization(token),
  })
}
export function saveSketchboard(
  id: string,
  revision: number,
  document: SketchDocument,
  token: string,
  signal?: AbortSignal,
): Promise<SketchBoard> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/sketchboard`, {
    method: "PUT",
    signal,
    headers: { ...authorization(token), "Content-Type": "application/json" },
    body: JSON.stringify({ revision, document }),
  })
}
export function recognizeSketch(
  id: string,
  revision: number,
  png: string,
  token: string,
  signal?: AbortSignal,
): Promise<SketchBoard> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/sketchboard/recognize`, {
    method: "POST",
    signal,
    headers: { ...authorization(token), "Content-Type": "application/json" },
    body: JSON.stringify({ revision, png }),
  })
}
export function assessSketch(
  id: string,
  revision: number,
  reviewed: boolean,
  token: string,
  signal?: AbortSignal,
): Promise<SketchBoard> {
  return jsonRequest(`/api/explorations/${encodeURIComponent(id)}/sketchboard/assess`, {
    method: "POST",
    signal,
    headers: { ...authorization(token), "Content-Type": "application/json" },
    body: JSON.stringify({ revision, reviewed }),
  })
}
