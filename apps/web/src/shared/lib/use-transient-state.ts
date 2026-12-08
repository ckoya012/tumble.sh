import { useCallback, useRef, useState } from "react"
import { useMountEffect } from "./use-mount-effect"

export function useTransientState<T>(empty: T, duration: number) {
  const [value, setValue] = useState(empty)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const update = useCallback(
    (next: T, lifetime = duration) => {
      if (timer.current !== null) clearTimeout(timer.current)
      setValue(next)
      timer.current =
        next === empty
          ? null
          : setTimeout(() => {
              timer.current = null
              setValue(empty)
            }, lifetime)
    },
    [empty, duration],
  )
  useMountEffect(() => () => {
    if (timer.current !== null) clearTimeout(timer.current)
  })
  return [value, update] as const
}
