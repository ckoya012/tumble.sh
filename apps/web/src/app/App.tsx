import { lazy, Suspense } from "react"
import { useMountEffect } from "../shared/lib/use-mount-effect"
import { getRoadmap } from "../features/roadmaps/definitions/catalog"
import { Sidebar } from "../features/sidebar/Sidebar"
import { Landing } from "../features/landing/Landing"
import { ExplorationRoute } from "../features/workspace/Workspace"
import { parseRoute } from "./navigation"
import { useLocation } from "./use-location"

// Roadmap pages (catalog, diagram, topic actions) load only on /roadmaps routes.
const Roadmaps = lazy(() =>
  import("../features/roadmaps/RoadmapPages").then((module) => ({ default: module.Roadmaps })),
)

export default function App() {
  useMountEffect(() => {
    const pointer = () => {
      document.documentElement.dataset.input = "pointer"
    }
    const keyboard = () => {
      document.documentElement.dataset.input = "keyboard"
    }
    document.addEventListener("pointerdown", pointer, true)
    document.addEventListener("keydown", keyboard, true)
    return () => {
      document.removeEventListener("pointerdown", pointer, true)
      document.removeEventListener("keydown", keyboard, true)
      delete document.documentElement.dataset.input
    }
  })
  const location = useLocation()
  const route = parseRoute(location)
  const pathname = location.split(/[?#]/)[0].replace(/\/$/, "")
  const roadmap = getRoadmap(pathname.match(/^\/roadmaps\/([^/]+)$/)?.[1] ?? "")
  return (
    <Sidebar>
      {route ? (
        <ExplorationRoute key={route.explorationId} route={route} />
      ) : pathname === "/roadmaps" || roadmap ? (
        <Suspense fallback={null}>
          <Roadmaps key={roadmap?.id ?? "catalog"} roadmap={roadmap} />
        </Suspense>
      ) : (
        <Landing />
      )}
    </Sidebar>
  )
}
