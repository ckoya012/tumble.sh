import { useEffect, type EffectCallback } from "react"

// Cleanup must support StrictMode setup/cleanup replay.
export function useMountEffect(setup: EffectCallback) {
  // Mount-only by contract. Reactive resources belong in a domain-specific hook.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(setup, [])
}
