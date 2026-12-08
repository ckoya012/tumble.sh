import { useCallback, useRef, useState, useSyncExternalStore } from "react"
import { useMountEffect } from "../../shared/lib/use-mount-effect"
import {
  searchExploration,
  type LearningSearchCursor,
  type LearningSearchHit,
  type LearningSearchPage,
} from "../../shared/lib/api"
import { readRecent, readWriteToken } from "../../shared/lib/storage"

type Scope = {
  id: string
  share: string | null
  cursor: LearningSearchCursor | null
  first: boolean
}
type Hit = LearningSearchHit & { share: string | null }
type Session = {
  key: string
  query: string
  queue: Scope[]
  checked: number
  total: number
  unavailable: number
  items: Hit[]
  busy: boolean
}
type Snapshot = {
  items: Hit[]
  checked: number
  total: number
  unavailable: number
  loading: boolean
  more: boolean
}
const empty: Snapshot = {
  items: [],
  checked: 0,
  total: 0,
  unavailable: 0,
  loading: false,
  more: false,
}

function validPage(page: LearningSearchPage, id: string) {
  return (
    page &&
    Array.isArray(page.items) &&
    page.items.length <= 5 &&
    page.items.every(
      (item) =>
        item.exploration_id === id &&
        typeof item.exploration_title === "string" &&
        typeof item.node_title === "string" &&
        typeof item.node_id === "string" &&
        (item.turn_id === null || typeof item.turn_id === "string") &&
        ["topic", "exchange"].includes(item.kind) &&
        Array.isArray(item.excerpt) &&
        item.excerpt.length <= 100 &&
        item.excerpt.every(
          (part) =>
            typeof part.text === "string" &&
            part.text.length <= 1500 &&
            typeof part.matched === "boolean",
        ),
    ) &&
    (page.next_cursor === null ||
      (page.next_cursor &&
        page.next_cursor.exploration_id === id &&
        /^[a-f0-9]{64}$/.test(page.next_cursor.query_hash) &&
        [0, 1].includes(page.next_cursor.row_type) &&
        typeof page.next_cursor.id === "string" &&
        Number.isFinite(Date.parse(page.next_cursor.created_at))))
  )
}

export function useLearningSearch(
  initialQuery: string,
  shared?: { explorationId: string; token: string },
) {
  const [query, setQuery] = useState(initialQuery)
  const [revision, setRevision] = useState(0)
  const [store] = useState<{
    result: { key: string; snapshot: Snapshot } | null
    notify: () => void
  }>(() => ({ result: null, notify: () => {} }))
  const current = useRef<Session | null>(null)
  const request = useRef<AbortController | null>(null)
  const normalized = query.trim().replace(/\s+/g, " ")
  const sharedMode = shared !== undefined
  const sharedId = shared?.explorationId
  const sharedToken = shared?.token
  const key = JSON.stringify([normalized, revision, sharedMode, sharedId, sharedToken])

  useMountEffect(() => {
    const refresh = () => setRevision((value) => value + 1)
    const storage = (event: StorageEvent) => {
      if (event.key === null || event.key?.startsWith("tumble:write:")) refresh()
    }
    window.addEventListener("focus", refresh)
    window.addEventListener("storage", storage)
    return () => {
      window.removeEventListener("focus", refresh)
      window.removeEventListener("storage", storage)
    }
  })

  const load = useCallback(
    async (session: Session) => {
      function publish(session: Session, loading: boolean) {
        if (current.current !== session) return
        store.result = {
          key: session.key,
          snapshot: {
            items: [...session.items],
            checked: session.checked,
            total: session.total,
            unavailable: session.unavailable,
            loading,
            more: session.queue.length > 0 && session.items.length < 200,
          },
        }
        store.notify()
      }
      if (
        session.busy ||
        current.current !== session ||
        !session.queue.length ||
        session.items.length >= 200
      )
        return
      session.busy = true
      publish(session, true)
      const controller = new AbortController()
      request.current = controller
      const deadline = window.setTimeout(() => controller.abort(), 12000)
      try {
        let foundNew = false
        // Empty scopes are not a result page. Keep looking without another click.
        while (
          !foundNew &&
          session.queue.length &&
          session.items.length < 200 &&
          !controller.signal.aborted
        ) {
          const tasks = session.queue.splice(0, 4)
          const outcomes: { page?: LearningSearchPage }[] = new Array(tasks.length)
          let next = 0
          await Promise.all(
            [0, 1].map(async () => {
              while (next < tasks.length) {
                const index = next++
                const task = tasks[index]
                const token = task.share ? null : readWriteToken(task.id)
                if (!task.share && !token) {
                  outcomes[index] = {}
                  continue
                }
                try {
                  const page = await searchExploration(
                    task.id,
                    session.query,
                    token,
                    task.share,
                    task.cursor,
                    controller.signal,
                  )
                  if (!validPage(page, task.id)) throw new Error("Invalid search response")
                  outcomes[index] = { page }
                } catch {
                  outcomes[index] = {}
                }
              }
            }),
          )
          if (current.current !== session) return
          tasks.forEach((task, index) => {
            const page = outcomes[index]?.page
            if (!page && controller.signal.aborted) {
              session.queue.push(task)
              return
            }
            if (task.first) session.checked++
            if (!page) {
              session.unavailable++
              session.items = session.items.filter((item) => item.exploration_id !== task.id)
              return
            }
            for (const item of page.items) {
              if (
                !session.items.some(
                  (old) =>
                    old.exploration_id === item.exploration_id &&
                    old.node_id === item.node_id &&
                    old.turn_id === item.turn_id,
                )
              ) {
                session.items.push({ ...item, share: task.share })
                foundNew = true
              }
            }
            if (page.next_cursor)
              session.queue.push({ ...task, cursor: page.next_cursor, first: false })
          })
          session.items = session.items.slice(0, 200)
          publish(session, true)
        }
      } finally {
        window.clearTimeout(deadline)
        session.busy = false
        publish(session, false)
      }
    },
    [store],
  )
  // Each normalized query and scope is one search session: subscribing starts it after a
  // short pause, unsubscribing cancels it.
  const subscribe = useCallback(
    (notify: () => void) => {
      store.notify = notify
      request.current?.abort()
      current.current = null
      store.result = null
      if (Array.from(normalized).length < 2) return () => {}
      const scopes: Scope[] = sharedMode
        ? sharedId && sharedToken
          ? [{ id: sharedId, share: sharedToken, cursor: null, first: true }]
          : []
        : readRecent()
            .slice(0, 200)
            .filter(
              (item, index, rows) =>
                readWriteToken(item.explorationId) &&
                rows.findIndex((row) => row.explorationId === item.explorationId) === index,
            )
            .map((item) => ({ id: item.explorationId, share: null, cursor: null, first: true }))
      const session: Session = {
        key,
        query: normalized,
        queue: scopes,
        total: scopes.length,
        checked: 0,
        unavailable: 0,
        items: [],
        busy: false,
      }
      current.current = session
      store.result = {
        key,
        snapshot: { ...empty, total: scopes.length, loading: scopes.length > 0 },
      }
      const timer = window.setTimeout(() => {
        void load(session)
      }, 350)
      return () => {
        window.clearTimeout(timer)
        request.current?.abort()
        current.current = null
      }
    },
    [store, normalized, revision, sharedMode, sharedId, sharedToken, key, load],
  )
  const result = useSyncExternalStore(subscribe, () => store.result)
  const snapshot = result?.key === key ? result.snapshot : empty

  function cancel() {
    request.current?.abort()
    current.current = null
  }
  function loadMore() {
    if (current.current) void load(current.current)
  }
  return {
    query,
    setQuery,
    normalized,
    snapshot,
    retry: () => setRevision((value) => value + 1),
    loadMore,
    cancel,
  }
}
