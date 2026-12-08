import type { CreatedExploration, ExplorationData } from "../../shared/lib/api"

// One short-lived, capability-scoped handoff, never persistent or usable by shares.
let pending: { id: string; token: string; data: ExplorationData; expires: number } | null = null
export function rememberFreshExploration(created: CreatedExploration) {
  const data = created.bootstrap
  const root = data?.nodes[0]
  if (
    !data?.can_write ||
    data.exploration.id !== created.exploration_id ||
    data.exploration.root_node_id !== created.root_node_id ||
    data.nodes.length !== 1 ||
    root?.id !== created.root_node_id ||
    root.parent_id !== null ||
    root.turns_loaded !== true ||
    root.turns.length !== 0
  )
    return
  pending = {
    id: created.exploration_id,
    token: created.write_token,
    data,
    expires: Date.now() + 60_000,
  }
}
export function freshExploration(id: string, token: string | null, share: string | null) {
  if (pending && Date.now() >= pending.expires) pending = null
  return !share && pending?.id === id && pending.token === token ? pending.data : null
}
export function forgetFreshExploration(id: string) {
  if (pending?.id === id) pending = null
}
