import { useRoadmapConversation } from "../../../../apps/web/src/features/roadmaps/use-roadmap-conversation"
import { ConversationBreadcrumbs } from "../../../../apps/web/src/features/workspace/ConversationBreadcrumbs"
import { roadmapViewKey } from "../../../../apps/web/src/features/roadmaps/roadmap-view"
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { Roadmaps } from "../../../../apps/web/src/features/roadmaps/RoadmapPages"
import { createExploration } from "../../../../apps/web/src/shared/lib/api"
import {
  projectRoadmap,
  projectTopics,
} from "../../../../apps/web/src/features/roadmaps/definitions/end-to-end-project"
import { roadmapPrompt } from "../../../../apps/web/src/features/roadmaps/definitions/catalog"
import {
  linkedRoadmapTopic,
  readTopicProgress,
  roadmapInitialPrompt,
  saveTopicProgress,
} from "../../../../apps/web/src/features/roadmaps/roadmap-storage"
import {
  forgetExploration,
  readWriteToken,
  rememberToken,
} from "../../../../apps/web/src/shared/lib/storage"
import { pendingStarts } from "../../../../apps/web/src/app/navigation"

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
const code = projectRoadmap.sections.find((section) => section.id === "code")!
const commit = projectTopics.find((topic) => topic.id === "code/git")!

function showCommit() {
  render(<Roadmaps roadmap={projectRoadmap} />)
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "Save your first commit" } })
}

beforeEach(() => {
  localStorage.setItem(roadmapViewKey, "list")
})

afterEach(() => {
  cleanup()
  localStorage.clear()
  pendingStarts.clear()
  window.history.replaceState(null, "", "/")
  vi.clearAllMocks()
  vi.restoreAllMocks()
})

describe("Build and Deploy curriculum", () => {
  it("defines a service-lifecycle path with explicit skills, practice tasks and bounded prompts", () => {
    expect(projectRoadmap.version).toBe(3)
    expect(projectRoadmap).not.toHaveProperty("source")
    expect(projectRoadmap.sections).toHaveLength(12)
    for (const section of projectRoadmap.sections)
      expect(section.practice.length).toBeGreaterThan(40)
    expect(projectRoadmap.sections.map((section) => section.title)).toEqual([
      "Start here",
      "Set up your computer",
      "Write and save code",
      "Build a small app",
      "Test your app",
      "Package with Docker",
      "Automate checks",
      "Put your app online",
      "Update your app safely",
      "Keep your app healthy",
      "Protect your app and data",
      "Finish your project",
    ])
    expect(projectRoadmap.sections.map((section) => section.topics.length)).toEqual([
      1, 2, 4, 4, 5, 4, 4, 5, 5, 5, 5, 5,
    ])
    expect(projectTopics).toHaveLength(49)
    for (const section of projectRoadmap.sections)
      for (const topic of section.topics) {
        const prompt = roadmapPrompt(projectRoadmap, topic)
        expect(prompt.length).toBeLessThanOrEqual(500)
        expect(prompt).toContain(topic.title)
        expect(prompt).not.toContain(topic.objective)
        expect(prompt).not.toContain(section.practice)
        expect(prompt).toBe(`Help me with "${topic.title}".`)
        expect(topic.title.length).toBeLessThanOrEqual(32)
        expect(topic.objective.length).toBeGreaterThan(30)
      }
    expect(projectTopics.map((topic) => topic.title)).toEqual(
      expect.arrayContaining([
        "Save your first commit",
        "Unit tests",
        "Run app and database",
        "Your first deployment",
        "Restoring a backup",
        "Watching your costs",
      ]),
    )
  })
})

describe("Roadmap learning loop", () => {
  it("shows a simple project section description without a stage dropdown", () => {
    showCommit()
    expect(
      screen.getByRole("heading", { name: `${code.title} ${code.objective}` }),
    ).toBeInTheDocument()
    expect(screen.queryByText("About this stage")).not.toBeInTheDocument()
    expect(screen.getByText(commit.description)).toHaveClass("roadmap-topic-objective")
  })

  it("creates a private exploration and hands the curriculum prompt to the existing stream flow", async () => {
    vi.mocked(createExploration).mockResolvedValue({
      exploration_id: "roadmap-exp",
      root_node_id: "roadmap-root",
      write_token: "roadmap-owner",
      roadmap_context: true,
    })
    showCommit()
    fireEvent.click(screen.getByRole("button", { name: 'Explore "Save your first commit"' }))
    await waitFor(() => expect(window.location.pathname).toBe("/e/roadmap-exp/roadmap-root"))
    expect(createExploration).toHaveBeenCalledTimes(1)
    expect(createExploration).toHaveBeenCalledWith(
      "Build and Deploy: Save your first commit",
      undefined,
      "general",
      { roadmap_id: projectRoadmap.id, version: projectRoadmap.version, topic_id: commit.id },
    )
    expect(roadmapInitialPrompt("roadmap-exp")).toContain('Help me with "Save your first commit".')
    expect(pendingStarts.get("roadmap-root")).toContain('Help me with "Save your first commit".')
    expect(readWriteToken("roadmap-exp")).toBe("roadmap-owner")
    expect(readTopicProgress(projectRoadmap, commit.id)).toEqual({
      status: "started",
      explorationId: "roadmap-exp",
      nodeId: "roadmap-root",
    })
  })

  it("does not start a short-prompt answer against an older API without stored roadmap context", async () => {
    vi.mocked(createExploration).mockResolvedValue({
      exploration_id: "legacy-api-exp",
      root_node_id: "legacy-api-root",
      write_token: "legacy-api-owner",
    })
    showCommit()
    fireEvent.click(screen.getByRole("button", { name: 'Explore "Save your first commit"' }))
    expect(await screen.findByRole("alert")).toHaveTextContent("Restart the API")
    expect(pendingStarts.has("legacy-api-root")).toBe(false)
    expect(readTopicProgress(projectRoadmap, commit.id)).toBeUndefined()
    expect(readWriteToken("legacy-api-exp")).toBe("legacy-api-owner")
  })

  it("resumes an existing conversation without another creation", () => {
    rememberToken("resume-exp", "resume-owner")
    saveTopicProgress(projectRoadmap, commit.id, {
      status: "started",
      explorationId: "resume-exp",
      nodeId: "resume-root",
    })
    showCommit()
    fireEvent.click(
      screen.getByRole("button", { name: 'Continue learning about "Save your first commit"' }),
    )
    expect(window.location.pathname).toBe("/e/resume-exp/resume-root")
    expect(createExploration).not.toHaveBeenCalled()
  })

  it("requires explicit completion and can undo it without losing the conversation link", () => {
    saveTopicProgress(projectRoadmap, commit.id, {
      status: "started",
      explorationId: "complete-exp",
      nodeId: "complete-root",
    })
    showCommit()
    fireEvent.click(
      screen.getByRole("button", { name: 'Mark completed: "Save your first commit"' }),
    )
    expect(screen.getByRole("status")).toHaveTextContent("1 of 49 topics completed")
    fireEvent.click(
      screen.getByRole("button", { name: 'Mark incomplete: "Save your first commit"' }),
    )
    expect(readTopicProgress(projectRoadmap, commit.id)).toEqual({
      status: "started",
      explorationId: "complete-exp",
      nodeId: "complete-root",
    })
  })

  it("shows retryable creation errors without marking a topic started", async () => {
    vi.mocked(createExploration).mockRejectedValue(new Error("Service unavailable. Try again."))
    showCommit()
    fireEvent.click(screen.getByRole("button", { name: 'Explore "Save your first commit"' }))
    expect(await screen.findByRole("alert")).toHaveTextContent("Service unavailable")
    expect(readTopicProgress(projectRoadmap, commit.id)).toBeUndefined()
    expect(screen.getByRole("button", { name: 'Explore "Save your first commit"' })).toBeEnabled()
  })

  it("does not silently duplicate conversations when owner access is missing", () => {
    saveTopicProgress(projectRoadmap, commit.id, {
      status: "started",
      explorationId: "missing-exp",
      nodeId: "missing-root",
    })
    showCommit()
    fireEvent.click(
      screen.getByRole("button", { name: 'Continue learning about "Save your first commit"' }),
    )
    expect(screen.getByRole("alert")).toHaveTextContent("owner access")
    expect(createExploration).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole("button", { name: "Start a new conversation" }))
    expect(readTopicProgress(projectRoadmap, commit.id)?.explorationId).toBeUndefined()
  })

  it("keeps progress when removing a saved conversation and removes catalog navigation when unlinked", () => {
    rememberToken("linked-exp", "linked-owner")
    saveTopicProgress(projectRoadmap, commit.id, {
      status: "completed",
      explorationId: "linked-exp",
      nodeId: "linked-root",
    })
    render(<RoadmapBreadcrumb explorationId="linked-exp" />)
    expect(screen.getByRole("link", { name: "All Roadmaps" })).toHaveAttribute("href", "/roadmaps")
    act(() => forgetExploration("linked-exp"))
    expect(linkedRoadmapTopic("linked-exp")).toBeUndefined()
    expect(readTopicProgress(projectRoadmap, commit.id)).toEqual({ status: "completed" })
    expect(screen.queryByRole("link")).not.toBeInTheDocument()
  })

  it("ignores malformed records and unknown topic IDs", () => {
    localStorage.setItem(
      `tumble:roadmap:devops:v${projectRoadmap.version}:${commit.id}`,
      '{"status":"mastered"}',
    )
    expect(readTopicProgress(projectRoadmap, commit.id)).toBeUndefined()
    expect(saveTopicProgress(projectRoadmap, "unknown", { status: "completed" })).toBe(false)
  })

  it("does not infer current progress from the old curriculum or erase old conversations", () => {
    const oldKey = "tumble:roadmap:devops:v1:language/python"
    const oldProgress = { status: "completed", explorationId: "legacy-exp", nodeId: "legacy-root" }
    localStorage.setItem(oldKey, JSON.stringify(oldProgress))
    // Even a matching topic ID in the old namespace must not confer current completion.
    localStorage.setItem(`tumble:roadmap:devops:v1:${commit.id}`, JSON.stringify(oldProgress))
    localStorage.setItem(`tumble:roadmap:devops:v2:${commit.id}`, JSON.stringify(oldProgress))
    rememberToken("legacy-exp", "legacy-owner")
    expect(readTopicProgress(projectRoadmap, commit.id)).toBeUndefined()
    expect(linkedRoadmapTopic("legacy-exp")).toBeUndefined()
    saveTopicProgress(projectRoadmap, commit.id, { status: "started" })
    expect(JSON.parse(localStorage.getItem(oldKey)!)).toEqual(oldProgress)
    expect(
      JSON.parse(
        localStorage.getItem(`tumble:roadmap:devops:v${projectRoadmap.version}:${commit.id}`)!,
      ),
    ).toEqual({ status: "started" })
    expect(readWriteToken("legacy-exp")).toBe("legacy-owner")
  })

  it("retains session progress if browser storage rejects writes", () => {
    const scripts = code.topics.find((topic) => topic.id === "code/scripts")!
    vi.spyOn(window.localStorage, "setItem").mockImplementation(() => {
      throw new Error("Storage blocked")
    })
    expect(saveTopicProgress(projectRoadmap, scripts.id, { status: "completed" })).toBe(false)
    expect(readTopicProgress(projectRoadmap, scripts.id)).toEqual({ status: "completed" })
    vi.restoreAllMocks()
    saveTopicProgress(projectRoadmap, scripts.id, { status: "started" })
  })

  it("resets a stale link without deleting progress or the old owner capability", () => {
    rememberToken("reset-exp", "reset-owner")
    saveTopicProgress(projectRoadmap, commit.id, {
      status: "completed",
      explorationId: "reset-exp",
      nodeId: "reset-root",
    })
    showCommit()
    const actions = screen.getByRole("group", { name: 'Actions for "Save your first commit"' })
    expect(actions).toContainElement(
      screen.getByRole("button", { name: 'Mark incomplete: "Save your first commit"' }),
    )
    const more = screen.getByRole("button", { name: 'More actions for "Save your first commit"' })
    expect(actions).toContainElement(more)
    expect(screen.queryByRole("menuitem")).not.toBeInTheDocument()
    fireEvent.click(more)
    const reset = screen.getByRole("menuitem", {
      name: 'Reset conversation link for "Save your first commit"',
    })
    expect(reset).toHaveTextContent("Reset conversation")
    fireEvent.click(reset)
    expect(readTopicProgress(projectRoadmap, commit.id)).toEqual({ status: "completed" })
    expect(readWriteToken("reset-exp")).toBe("reset-owner")
  })

  it("shares completion and search when switching views and remembers the selection", () => {
    showCommit()
    fireEvent.click(
      screen.getByRole("button", { name: 'Mark completed: "Save your first commit"' }),
    )
    const page = screen.getByRole("main")
    expect(page).toHaveClass("roadmap-page-detail")
    fireEvent.click(screen.getByRole("button", { name: "Diagram" }))
    expect(page).toHaveClass("roadmap-page-detail")
    expect(page).not.toHaveClass("roadmap-page-diagram")
    expect(screen.getByRole("button", { name: "Diagram" })).toHaveAttribute("aria-pressed", "true")
    expect(localStorage.getItem(roadmapViewKey)).toBe("diagram")
    expect(screen.getByRole("searchbox")).toHaveValue("Save your first commit")
    expect(screen.getByText(commit.description)).toHaveClass("roadmap-topic-objective")
    const incomplete = screen.getByRole("button", {
      name: 'Mark incomplete: "Save your first commit"',
    })
    expect(incomplete).toHaveAttribute("aria-pressed", "true")
    expect(incomplete).toHaveAttribute("title", 'Mark incomplete: "Save your first commit"')
    expect(incomplete).not.toHaveTextContent("Mark incomplete")
    expect(incomplete.closest("li")).toHaveAttribute("data-completed", "true")
    fireEvent.click(screen.getByRole("button", { name: "List" }))
    expect(
      screen.getByRole("button", { name: 'Mark incomplete: "Save your first commit"' }),
    ).toBeInTheDocument()
    expect(screen.getByText(commit.description)).toHaveClass("roadmap-topic-objective")
    expect(createExploration).not.toHaveBeenCalled()
  })

  it("offers a useful empty search state", () => {
    showCommit()
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "not-a-real-tool" } })
    expect(screen.getByText("No topics match your search. Try another term.")).toBeInTheDocument()
  })
})
