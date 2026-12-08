import { lazy, Suspense, useRef } from "react"
import { LearningDialog } from "../../../shared/ui/LearningDialog"

const SketchboardActivity = lazy(() =>
  import("./SketchboardActivity").then((module) => ({ default: module.SketchboardActivity })),
)

export function Sketchboard({
  explorationId,
  token,
  showLabel = false,
}: {
  explorationId: string
  token: string
  showLabel?: boolean
}) {
  const dirty = useRef(false)
  return (
    <LearningDialog
      label="Sketchboard"
      title="Exploration sketchboard"
      className="share-button sketchboard-button"
      dialogClassName="sketchboard-dialog"
      showLabel={showLabel}
      beforeClose={() =>
        !dirty.current ||
        window.confirm(
          "Discard unsaved sketchboard changes? Save your sketchboard first to keep them.",
        )
      }
      icon={
        <svg
          width="20"
          height="20"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <rect x="3" y="4" width="18" height="14" rx="2" />
          <path d="m8 22 4-4 4 4M7 13l3-4 3 4 4-5" />
        </svg>
      }
    >
      <Suspense fallback={<p role="status">Loading sketchboard…</p>}>
        <SketchboardActivity
          explorationId={explorationId}
          token={token}
          onDirtyChange={(value) => {
            dirty.current = value
          }}
        />
      </Suspense>
    </LearningDialog>
  )
}
