import { act, cleanup, render, screen } from "@testing-library/react"
import { afterEach, expect, it, vi } from "vitest"
import {
  fetchKnowledgeBases,
  sourceName,
  type KnowledgeSource,
} from "../../../apps/web/src/shared/lib/api"
import { knowledgeCatalogSnapshot } from "../../../apps/web/src/shared/lib/knowledge-catalog"
import { AnswerGrounding } from "../../../apps/web/src/features/answers/AnswerGrounding"
import { jsonResponse } from "../support/test-utils"

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})
const source: KnowledgeSource = {
  provider: "custom_research",
  metadata: {},
  number: 1,
  title: "Research",
  article_url: "https://example.org",
  excerpt: "Text",
  score: 0.9,
}

it("uses newly configured server sources in saved citations without rebuilding or leaking operational fields", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => jsonResponse([])),
  )
  await fetchKnowledgeBases()
  render(<AnswerGrounding status="matched" sources={[source]} />)
  expect(screen.getByRole("button", { name: "custom_research" })).toBeVisible()
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      jsonResponse([
        {
          id: "custom_research",
          name: "Research library",
          description: "Public research references.",
          available: true,
          namespace: "private-target",
          api_key: "private-credential",
        },
      ]),
    ),
  )
  await act(async () => {
    await fetchKnowledgeBases()
  })
  expect(screen.getByRole("button", { name: "Research library" })).toBeVisible()
  expect(JSON.stringify(knowledgeCatalogSnapshot())).not.toContain("private-")
})

it("keeps the last verified catalog on malformed responses and never invents allowed sources", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      jsonResponse([
        {
          id: "custom_research",
          name: "Research library",
          description: "Public research references.",
          available: false,
        },
      ]),
    ),
  )
  await fetchKnowledgeBases()
  for (const invalid of [
    { unexpected: true },
    [{ id: "custom_research", name: "Missing availability", description: "Text" }],
    [
      { id: "duplicate", name: "One", description: "Text", available: true },
      { id: "duplicate", name: "Two", description: "Text", available: true },
    ],
  ]) {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => jsonResponse(invalid)),
    )
    await expect(fetchKnowledgeBases()).rejects.toThrow("Invalid knowledge-base catalog response.")
    expect(sourceName(source)).toBe("Research library")
    expect(knowledgeCatalogSnapshot()).toHaveLength(1)
  }
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => jsonResponse([])),
  )
  await fetchKnowledgeBases()
  expect(sourceName(source)).toBe("custom_research")
  expect(knowledgeCatalogSnapshot()).toEqual([])
})
