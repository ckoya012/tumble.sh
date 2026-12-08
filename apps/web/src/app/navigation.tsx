import logo from "../assets/tumble.svg"
import { navigate } from "./use-location"
export interface Route {
  explorationId: string
  nodeId: string
  share: string | null
  turnId?: string | null
}

export const pendingStarts = new Map<string, string>()

export function parseRoute(location: string): Route | null {
  const url = new URL(location, window.location.origin)
  const match = url.pathname.match(/^\/e\/([^/]+)\/([^/]+)\/?$/)
  if (!match) return null
  try {
    return {
      explorationId: decodeURIComponent(match[1]),
      nodeId: decodeURIComponent(match[2]),
      share: new URLSearchParams(url.hash.slice(1)).get("share"),
      turnId: new URLSearchParams(url.hash.slice(1)).get("turn"),
    }
  } catch {
    return null
  }
}

export function explorationPath(
  explorationId: string,
  nodeId: string,
  share?: string | null,
  turnId?: string | null,
) {
  const parts = [
    share ? `share=${encodeURIComponent(share)}` : "",
    turnId ? `turn=${encodeURIComponent(turnId)}` : "",
  ].filter(Boolean)
  const fragment = parts.length ? `#${parts.join("&")}` : ""
  return `/e/${encodeURIComponent(explorationId)}/${encodeURIComponent(nodeId)}${fragment}`
}

export function Brand() {
  return (
    <button className="brand" onClick={() => navigate("/")} aria-label="Tumble home">
      <img className="brand-logo" src={logo} alt="" width="44" height="44" />
      <strong>Tumble</strong>
    </button>
  )
}

export function normalizeTitle(title: string) {
  return title.trim().toLocaleLowerCase()
}
