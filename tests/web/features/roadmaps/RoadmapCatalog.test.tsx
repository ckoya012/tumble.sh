import { systemDesignRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/system-design"
import { useRoadmapConversation } from "../../../../apps/web/src/features/roadmaps/use-roadmap-conversation"
import { ConversationBreadcrumbs } from "../../../../apps/web/src/features/workspace/ConversationBreadcrumbs"
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import App from "../../../../apps/web/src/app/App"
import { createExploration } from "../../../../apps/web/src/shared/lib/api"
import { devopsRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/devops"
import { projectRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/end-to-end-project"
import {
  getRoadmap,
  roadmapCatalog,
  roadmapPath,
  roadmapPrompt,
  roadmapTopics,
} from "../../../../apps/web/src/features/roadmaps/definitions/catalog"
import { Roadmaps } from "../../../../apps/web/src/features/roadmaps/RoadmapPages"
import { RoadmapEntry } from "../../../../apps/web/src/features/roadmaps/RoadmapEntry"
import {
  linkedRoadmapTopic,
  readTopicProgress,
  roadmapInitialPrompt,
  saveTopicProgress,
} from "../../../../apps/web/src/features/roadmaps/roadmap-storage"
import { roadmapViewKey } from "../../../../apps/web/src/features/roadmaps/roadmap-view"
import { pendingStarts } from "../../../../apps/web/src/app/navigation"
import { rememberToken } from "../../../../apps/web/src/shared/lib/storage"

function RoadmapBreadcrumb({ explorationId }: { explorationId: string | null }) {
  const linked = useRoadmapConversation(explorationId)
  return (
    <ConversationBreadcrumbs
      showRoadmaps={linked}
      path={[]}
      activeId=""
      mapId="map"
      mapOpen={false}
      onNavigate={() => {}}
      onOpenMap={() => {}}
    />
  )
}

vi.mock("../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../apps/web/src/shared/lib/api")>()),
  createExploration: vi.fn(),
}))
vi.mock("../../../../apps/web/src/features/answers/answer-renderer", () => ({
  preloadAnswerRenderer: vi.fn(),
}))
const knowledgePython = devopsRoadmap.sections[0].topics[0]
const projectCommit = roadmapTopics(projectRoadmap).find((topic) => topic.id === "code/git")!

beforeEach(() => localStorage.setItem(roadmapViewKey, "list"))
afterEach(() => {
  cleanup()
  localStorage.clear()
  pendingStarts.clear()
  window.history.replaceState(null, "", "/")
  vi.clearAllMocks()
})

describe("Project and knowledge roadmaps", () => {
  it("offers distinct catalog entries and canonical URLs", () => {
    render(<RoadmapEntry />)
    expect(screen.getByText("Build and Deploy").closest("a")).toHaveAttribute(
      "href",
      "/roadmaps/end-to-end-project",
    )
    expect(screen.getByText("DevOps").closest("a")).toHaveAttribute("href", "/roadmaps/devops")
    expect(getRoadmap("end-to-end-project")).toBe(projectRoadmap)
    expect(getRoadmap("devops")).toBe(devopsRoadmap)
    expect(getRoadmap("system-design")).toBe(systemDesignRoadmap)
    expect(screen.getByText("System Design").closest("a")).toHaveAttribute(
      "href",
      "/roadmaps/system-design",
    )
    expect(new Set(roadmapCatalog.map((roadmap) => roadmap.progressId)).size).toBe(3)
  })

  it("opens the correct roadmap on each application route", async () => {
    window.history.replaceState(null, "", roadmapPath(projectRoadmap))
    const { unmount } = render(<App />)
    // Roadmap pages are a lazy chunk.
    expect(
      await screen.findByRole("heading", { level: 1, name: "Build and Deploy" }),
    ).toBeInTheDocument()
    unmount()
    window.history.replaceState(null, "", roadmapPath(devopsRoadmap))
    render(<App />)
    expect(await screen.findByRole("heading", { level: 1, name: "DevOps" })).toBeInTheDocument()
    expect(screen.getByText("Programming languages")).toBeInTheDocument()
  })

  it("defines short conceptual topics, without required practice assignments", () => {
    expect(devopsRoadmap.kind).toBe("knowledge")
    expect(devopsRoadmap.sections).toHaveLength(20)
    for (const section of devopsRoadmap.sections) {
      expect(section.objective).not.toMatch(/understand|—/i)
      expect(section.objective.length).toBeLessThanOrEqual(60)
    }
    const topics = roadmapTopics(devopsRoadmap)
    expect(topics).toHaveLength(128)
    for (const section of devopsRoadmap.sections) {
      expect(section.practice).toBe("")
      for (const topic of section.topics) {
        expect(topic.title.trim().split(/\s+/).length).toBeLessThanOrEqual(2)
        const prompt = roadmapPrompt(devopsRoadmap, topic)
        expect(prompt).not.toContain(topic.objective)
        expect(prompt).toBe(`Explain "${topic.title}".`)
        expect(prompt.length).toBeLessThanOrEqual(500)
      }
    }
    expect(topics.map((topic) => topic.title)).toEqual(
      expect.arrayContaining([
        "Python",
        "Ruby",
        "Rust",
        "Bash",
        "Docker",
        "Kubernetes",
        "AWS",
        "Terraform",
        "Backups",
        "SLOs",
      ]),
    )
  })

  it("keeps concept-only entries in DevOps and applied steps in Build and Deploy", () => {
    const projectTitles = roadmapTopics(projectRoadmap).map((topic) => topic.title)
    const knowledgeTitles = new Set(
      roadmapTopics(devopsRoadmap).map((topic) => topic.title.toLowerCase()),
    )
    for (const title of [
      "What is DevOps?",
      "Linux basics",
      "Python",
      "Git basics",
      "GitHub",
      "HTTPS",
      "Health checks",
    ])
      expect(projectTitles).not.toContain(title)
    expect(projectTitles.filter((title) => knowledgeTitles.has(title.toLowerCase()))).toEqual([])
    expect(projectTitles).toEqual(
      expect.arrayContaining([
        "Save your first commit",
        "Create a workflow",
        "Enable HTTPS",
        "Add a health endpoint",
      ]),
    )
    localStorage.setItem(
      "tumble:roadmap:devops:v3:code/python",
      JSON.stringify({
        status: "completed",
        explorationId: "retired-topic",
        nodeId: "retired-root",
      }),
    )
    expect(linkedRoadmapTopic("retired-topic")).toBeUndefined()
    expect(localStorage.getItem("tumble:roadmap:devops:v3:code/python")).toContain("retired-topic")
  })

  it("shows knowledge descriptions in headings without an extra dropdown in either view", () => {
    render(<Roadmaps roadmap={devopsRoadmap} />)
    const systems = devopsRoadmap.sections.find((section) => section.id === "systems")!
    const heading = screen.getByRole("heading", { name: `${systems.title} ${systems.objective}` })
    expect(heading).toBeInTheDocument()
    expect(screen.queryByText("About this section")).not.toBeInTheDocument()
    expect(screen.queryByText("About this stage")).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole("button", { name: "Diagram" }))
    expect(
      screen.getByRole("button", { name: 'Hide topics in "Operating systems"' }),
    ).toHaveAccessibleDescription(systems.objective)
    expect(screen.queryByText("About this section")).not.toBeInTheDocument()
    expect(screen.queryByText("About this stage")).not.toBeInTheDocument()
  })

  it("preserves existing project records and does not transfer them to the new DevOps path", () => {
    localStorage.setItem(
      "tumble:roadmap:devops:v3:code/git",
      JSON.stringify({ status: "completed", explorationId: "old-project", nodeId: "old-root" }),
    )
    expect(readTopicProgress(projectRoadmap, projectCommit.id)?.status).toBe("completed")
    expect(readTopicProgress(devopsRoadmap, knowledgePython.id)).toBeUndefined()
    expect(linkedRoadmapTopic("old-project")?.roadmap).toBe(projectRoadmap)
    saveTopicProgress(devopsRoadmap, knowledgePython.id, {
      status: "started",
      explorationId: "new-knowledge",
      nodeId: "new-root",
    })
    expect(readTopicProgress(projectRoadmap, projectCommit.id)?.explorationId).toBe("old-project")
    expect(roadmapInitialPrompt("old-project")).toBe(`Help me with "${projectCommit.title}".`)
    expect(roadmapInitialPrompt("new-knowledge")).toBe('Explain "Python".')
  })

  it("starts conceptual conversations with the correct roadmap context", async () => {
    vi.mocked(createExploration).mockResolvedValue({
      exploration_id: "knowledge-exp",
      root_node_id: "knowledge-root",
      write_token: "knowledge-owner",
      roadmap_context: true,
    })
    render(<Roadmaps roadmap={devopsRoadmap} />)
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "Python" } })
    fireEvent.click(screen.getByRole("button", { name: 'Explore "Python"' }))
    await waitFor(() =>
      expect(createExploration).toHaveBeenCalledWith("DevOps: Python", undefined, "general", {
        roadmap_id: devopsRoadmap.id,
        version: devopsRoadmap.version,
        topic_id: knowledgePython.id,
      }),
    )
    expect(pendingStarts.get("knowledge-root")).toBe('Explain "Python".')
    expect(readTopicProgress(devopsRoadmap, knowledgePython.id)?.explorationId).toBe(
      "knowledge-exp",
    )
  })

  it("adds catalog navigation only for owned linked conversations", () => {
    rememberToken("return-knowledge", "return-owner")
    saveTopicProgress(devopsRoadmap, knowledgePython.id, {
      status: "started",
      explorationId: "return-knowledge",
      nodeId: "return-root",
    })
    render(<RoadmapBreadcrumb explorationId="return-knowledge" />)
    expect(screen.getByRole("link", { name: "All Roadmaps" })).toHaveAttribute("href", "/roadmaps")
  })
})
