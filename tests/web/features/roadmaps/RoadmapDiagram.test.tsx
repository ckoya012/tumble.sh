import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import {
  RoadmapDiagram,
  clampDiagramZoom,
  fitDiagramWidth,
} from "../../../../apps/web/src/features/roadmaps/RoadmapDiagram"
import { projectRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/end-to-end-project"
import {
  readRoadmapView,
  roadmapViewKey,
  useRoadmapView,
} from "../../../../apps/web/src/features/roadmaps/roadmap-view"

const section = projectRoadmap.sections.find((section) => section.id === "code")!
const renderTopic = (_section: unknown, topic: { title: string }) => (
  <button>{`Explore "${topic.title}"`}</button>
)
function ViewHarness() {
  const { view, selectView } = useRoadmapView()
  return (
    <>
      <p>View: {view}</p>
      <button onClick={() => selectView("diagram")}>Diagram</button>
    </>
  )
}
function media(compact: boolean) {
  vi.stubGlobal("matchMedia", () => ({
    matches: compact,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }))
}
afterEach(() => {
  cleanup()
  localStorage.clear()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe("Roadmap diagram", () => {
  it("groups clickable topics with quoted section collapse controls", () => {
    render(
      <RoadmapDiagram
        roadmap={projectRoadmap}
        sections={[section]}
        searching={false}
        renderTopic={renderTopic}
      />,
    )
    fireEvent.click(screen.getByRole("button", { name: 'Hide topics in "Write and save code"' }))
    expect(
      screen.queryByRole("button", { name: 'Explore "Save your first commit"' }),
    ).not.toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: 'Show topics in "Write and save code"' }),
    ).toHaveAttribute("aria-expanded", "false")
    expect(screen.getByText("Show topics")).toBeInTheDocument()
    fireEvent.click(screen.getByRole("button", { name: 'Show topics in "Write and save code"' }))
    expect(
      screen.getByRole("button", { name: 'Explore "Save your first commit"' }),
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: 'Hide topics in "Write and save code"' }),
    ).toHaveAttribute("aria-expanded", "true")
    expect(
      screen.getByRole("button", { name: 'Hide topics in "Write and save code"' }),
    ).toHaveAccessibleDescription(section.objective)
    expect(screen.queryByText("About this stage")).not.toBeInTheDocument()
    expect(screen.getByText("Hide topics")).toBeInTheDocument()
  })

  it("supports collapse-all and keeps search results expanded without losing collapse state", () => {
    const props = { roadmap: projectRoadmap, sections: [section], renderTopic }
    const { rerender } = render(<RoadmapDiagram {...props} searching={false} />)
    fireEvent.click(screen.getByRole("button", { name: "Collapse all" }))
    expect(
      screen.queryByRole("button", { name: 'Explore "Save your first commit"' }),
    ).not.toBeInTheDocument()
    rerender(<RoadmapDiagram {...props} searching />)
    expect(
      screen.getByRole("button", { name: 'Explore "Save your first commit"' }),
    ).toBeInTheDocument()
    expect(screen.getByRole("button", { name: "Collapse all" })).toBeDisabled()
    rerender(<RoadmapDiagram {...props} searching={false} />)
    expect(
      screen.queryByRole("button", { name: 'Explore "Save your first commit"' }),
    ).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole("button", { name: "Expand all" }))
    expect(
      screen.getByRole("button", { name: 'Explore "Save your first commit"' }),
    ).toBeInTheDocument()
  })

  it("bounds zoom, provides keyboard scrolling, and resets to readable size", () => {
    render(
      <RoadmapDiagram
        roadmap={projectRoadmap}
        sections={[section]}
        searching={false}
        renderTopic={renderTopic}
      />,
    )
    const region = screen.getByRole("region", { name: 'Scrollable "Build and Deploy" diagram' })
    expect(region).toHaveAttribute("tabindex", "0")
    expect(region).not.toHaveAttribute("aria-describedby")
    expect(screen.queryByText(/Switch to List for easier reading/)).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole("button", { name: "Reset zoom" }))
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }))
    expect(screen.getByLabelText("Zoom level")).toHaveTextContent("110%")
    fireEvent.click(screen.getByRole("button", { name: "Zoom out" }))
    expect(screen.getByLabelText("Zoom level")).toHaveTextContent("100%")
    expect(clampDiagramZoom(0)).toBe(50)
    expect(clampDiagramZoom(500)).toBe(150)
    expect(fitDiagramWidth(824)).toBe(80)
    expect(fitDiagramWidth(300)).toBe(50)
  })
})

describe("Roadmap view preference", () => {
  it("defaults to list on compact screens and diagram on desktop", () => {
    media(true)
    const { unmount } = render(<ViewHarness />)
    expect(screen.getByText("View: list")).toBeInTheDocument()
    unmount()
    media(false)
    render(<ViewHarness />)
    expect(screen.getByText("View: diagram")).toBeInTheDocument()
  })

  it("honors a saved preference regardless of viewport width", () => {
    media(true)
    localStorage.setItem(roadmapViewKey, "diagram")
    render(<ViewHarness />)
    expect(screen.getByText("View: diagram")).toBeInTheDocument()
  })

  it("ignores invalid values and allows switching when browser storage is blocked", () => {
    localStorage.setItem(roadmapViewKey, "invalid")
    expect(readRoadmapView()).toBeNull()
    media(true)
    vi.spyOn(window.localStorage, "setItem").mockImplementation(() => {
      throw new Error("Storage blocked")
    })
    render(<ViewHarness />)
    fireEvent.click(screen.getByRole("button", { name: "Diagram" }))
    expect(screen.getByText("View: diagram")).toBeInTheDocument()
  })
})
