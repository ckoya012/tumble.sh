import { Suspense, type ReactNode } from "react"

export function AnswerBoundary({ children }: { children: ReactNode }) {
  return (
    <Suspense
      fallback={
        <div className="answer-loading" role="status" aria-label="Loading formatted answer">
          <span className="answer-loading-label">Loading answer…</span>
          <div className="answer-loading-lines" aria-hidden="true">
            <span />
            <span />
            <span />
          </div>
        </div>
      }
    >
      {children}
    </Suspense>
  )
}
