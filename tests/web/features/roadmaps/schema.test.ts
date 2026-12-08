import { systemDesignRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/system-design"
import { describe, expect, it } from "vitest"
import { projectRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/end-to-end-project"
import { devopsRoadmap } from "../../../../apps/web/src/features/roadmaps/definitions/devops"
import {
  defineCatalog,
  defineRoadmap,
} from "../../../../apps/web/src/features/roadmaps/definitions/schema"

function projectCopy() {
  return structuredClone(projectRoadmap)
}

describe("Authored roadmap schema", () => {
  it("accepts the predefined curricula without changing their data", () => {
    expect(defineRoadmap(projectRoadmap)).toBe(projectRoadmap)
    expect(defineRoadmap(devopsRoadmap)).toBe(devopsRoadmap)
    expect(defineRoadmap(systemDesignRoadmap)).toBe(systemDesignRoadmap)
  })

  it("rejects duplicate section and topic identities", () => {
    const duplicateSection = projectCopy()
    duplicateSection.sections.push(structuredClone(duplicateSection.sections[0]))
    expect(() => defineRoadmap(duplicateSection)).toThrow("Duplicate roadmap section ID")
    const duplicateTopic = projectCopy()
    duplicateTopic.sections[0].topics.push({ ...duplicateTopic.sections[0].topics[0] })
    expect(() => defineRoadmap(duplicateTopic)).toThrow("Duplicate roadmap topic ID")
  })

  it("rejects empty goals, invalid versions and empty curricula", () => {
    expect(() => defineRoadmap({ ...projectRoadmap, version: 0 })).toThrow("positive integer")
    expect(() => defineRoadmap({ ...projectRoadmap, description: "" })).toThrow("description")
    expect(() => defineRoadmap({ ...projectRoadmap, sections: [] })).toThrow("contain a section")
    const emptyGoal = projectCopy()
    emptyGoal.sections[0].topics[0].objective = " "
    expect(() => defineRoadmap(emptyGoal)).toThrow("topic objective")
  })

  it.each(["", "Too short", "This description contains far too many words"])(
    "rejects nonminimal topic descriptions: %s",
    (description) => {
      const roadmap = projectCopy()
      roadmap.sections[0].topics[0].description = description
      expect(() => defineRoadmap(roadmap)).toThrow(/topic description/)
    },
  )

  it("requires stable topic IDs within their declared section", () => {
    const invalid = projectCopy()
    invalid.sections[0].topics[0].id = "another/topic"
    expect(() => defineRoadmap(invalid)).toThrow("belong to its section")
  })

  it("rejects duplicate public URLs or progress namespaces in the shared catalog", () => {
    expect(() =>
      defineCatalog([projectRoadmap, { ...devopsRoadmap, id: projectRoadmap.id }]),
    ).toThrow("Duplicate roadmap ID")
    expect(() =>
      defineCatalog([
        projectRoadmap,
        {
          ...devopsRoadmap,
          progressId: projectRoadmap.progressId,
          version: projectRoadmap.version,
        },
      ]),
    ).toThrow("Duplicate roadmap progress namespace")
  })
})
