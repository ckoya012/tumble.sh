import { useSyncExternalStore } from "react"

const navigationEvent = "tumble:navigate"

function currentLocation() {
  return `${window.location.pathname}${window.location.search}${window.location.hash}`
}

export function subscribeLocation(listener: () => void) {
  window.addEventListener("popstate", listener)
  window.addEventListener(navigationEvent, listener)
  return () => {
    window.removeEventListener("popstate", listener)
    window.removeEventListener(navigationEvent, listener)
  }
}

export function useLocation() {
  return useSyncExternalStore(subscribeLocation, currentLocation, () => "/")
}

export function navigate(path: string, replace = false) {
  window.history[replace ? "replaceState" : "pushState"](null, "", path)
  window.dispatchEvent(new Event(navigationEvent))
}
