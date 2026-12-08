// Opt-in, local-only diagnostics. Enable with sessionStorage['tumble:latency']='1'.
// Events never include prompts, source text, URLs, capabilities or persisted IDs.
type Stage =
  | "submitted"
  | "sse_start"
  | "first_content"
  | "first_render_opportunity"
  | "done"
  | "failed"
  | "cancelled"
let sequence = 0
const turns = new Map<
  string,
  { started: number; operation: number; action: "answer" | "revision"; seen: Set<Stage> }
>()
export function beginTurnTiming(turnId: string, revision: boolean) {
  try {
    if (sessionStorage.getItem("tumble:latency") !== "1") return
  } catch {
    return
  }
  if (turns.size >= 64) turns.delete(turns.keys().next().value!)
  turns.set(turnId, {
    started: performance.now(),
    operation: ++sequence,
    action: revision ? "revision" : "answer",
    seen: new Set(),
  })
  turnTiming(turnId, "submitted")
}
export function rekeyTurnTiming(from: string, to: string) {
  const timing = turns.get(from)
  if (timing) {
    turns.delete(from)
    turns.set(to, timing)
  }
}
export function turnTiming(turnId: string, stage: Stage) {
  const timing = turns.get(turnId)
  if (!timing || timing.seen.has(stage)) return
  timing.seen.add(stage)
  window.dispatchEvent(
    new CustomEvent("tumble:latency", {
      detail: {
        operation: timing.operation,
        action: timing.action,
        stage,
        elapsed_ms: performance.now() - timing.started,
      },
    }),
  )
}
