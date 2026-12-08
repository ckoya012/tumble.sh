import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import App from "../../../../apps/web/src/app/App"
import { createExploration } from "../../../../apps/web/src/shared/lib/api"
import { Roadmaps } from "../../../../apps/web/src/features/roadmaps/RoadmapPages"
import { systemDesignRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/system-design"
import { devopsRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/devops"
import {
  roadmapPath,
  roadmapPrompt,
  roadmapTopics,
} from "../../../../apps/web/src/features/roadmaps/definitions/catalog"
import {
  readTopicProgress,
  saveTopicProgress,
} from "../../../../apps/web/src/features/roadmaps/roadmap-storage"
import { roadmapViewKey } from "../../../../apps/web/src/features/roadmaps/roadmap-view"
import { pendingStarts } from "../../../../apps/web/src/app/navigation"

vi.mock("../../../../apps/web/src/shared/lib/api", async (original) => ({
  ...(await original<typeof import("../../../../apps/web/src/shared/lib/api")>()),
  createExploration: vi.fn(),
}))
vi.mock("../../../../apps/web/src/features/answers/answer-renderer", () => ({
  preloadAnswerRenderer: vi.fn(),
}))
beforeEach(() => localStorage.setItem(roadmapViewKey, "list"))
afterEach(() => {
  cleanup()
  localStorage.clear()
  pendingStarts.clear()
  vi.clearAllMocks()
  window.history.replaceState(null, "", "/")
})

describe("System Design knowledge map", () => {
  it("covers architecture, components, trade-offs and examples with short conceptual labels", () => {
    expect(systemDesignRoadmap.kind).toBe("knowledge")
    expect(systemDesignRoadmap.version).toBe(1)
    expect(systemDesignRoadmap.sections).toHaveLength(20)
    const topics = roadmapTopics(systemDesignRoadmap)
    expect(topics).toHaveLength(121)
    expect(topics.map((topic) => topic.title)).toEqual(
      expect.arrayContaining([
        "Requirements",
        "Language choice",
        "App servers",
        "CDNs",
        "Load balancers",
        "Relational",
        "Cache-aside",
        "Queues",
        "Search indexes",
        "Metrics",
        "Horizontal scaling",
        "Microservices",
        "Authorization",
        "CAP",
        "Ticket booking",
      ]),
    )
    for (const section of systemDesignRoadmap.sections) {
      expect(section.objective.length).toBeLessThanOrEqual(65)
      expect(section.objective).not.toMatch(/understand|—/i)
      expect(section.practice).toBe("")
      for (const topic of section.topics) {
        expect(topic.title.trim().split(/\s+/).length).toBeLessThanOrEqual(2)
        expect(topic.objective.length).toBeGreaterThan(30)
        expect(roadmapPrompt(systemDesignRoadmap, topic)).toBe(`Explain "${topic.title}".`)
      }
    }
  })

  it("opens its catalog-driven application route", async () => {
    window.history.replaceState(null, "", roadmapPath(systemDesignRoadmap))
    render(<App />)
    // Roadmap pages are a lazy chunk.
    expect(
      await screen.findByRole("heading", { level: 1, name: "System Design" }),
    ).toBeInTheDocument()
    expect(screen.getByText("Requirements and estimates")).toBeInTheDocument()
    expect(screen.getByRole("status")).toHaveTextContent("0 of 121 topics completed")
  })

  it("creates a short-question conversation with the selected system-design identity", async () => {
    vi.mocked(createExploration).mockResolvedValue({
      exploration_id: "design-exp",
      root_node_id: "design-root",
      write_token: "design-owner",
      roadmap_context: true,
    })
    render(<Roadmaps roadmap={systemDesignRoadmap} />)
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "Relational" } })
    fireEvent.click(screen.getByRole("button", { name: 'Explore "Relational"' }))
    await waitFor(() => expect(window.location.pathname).toBe("/e/design-exp/design-root"))
    expect(createExploration).toHaveBeenCalledWith(
      "System Design: Relational",
      undefined,
      "general",
      {
        roadmap_id: "system-design",
        version: 1,
        topic_id: "databases/relational",
      },
    )
    expect(pendingStarts.get("design-root")).toBe('Explain "Relational".')
    expect(readTopicProgress(systemDesignRoadmap, "databases/relational")?.explorationId).toBe(
      "design-exp",
    )
  })

  it("does not share completion with the same concept in another roadmap", () => {
    saveTopicProgress(devopsRoadmap, "networking/dns", { status: "completed" })
    expect(readTopicProgress(systemDesignRoadmap, "routing/dns")).toBeUndefined()
    saveTopicProgress(systemDesignRoadmap, "routing/dns", { status: "started" })
    expect(readTopicProgress(devopsRoadmap, "networking/dns")?.status).toBe("completed")
    expect(
      JSON.parse(localStorage.getItem("tumble:roadmap:system-design:v1:routing/dns")!),
    ).toEqual({ status: "started" })
  })
})
