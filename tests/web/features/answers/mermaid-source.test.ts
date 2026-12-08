import { expect, it } from "vitest"
import { quoteMermaidLabels } from "../../../../apps/web/src/features/answers/mermaid-source"

it("quotes flowchart labels whose parentheses Mermaid would read as a new shape", () => {
  expect(
    quoteMermaidLabels(
      "flowchart LR\n    A[Anode (oxidation)] -->|e⁻| B[External load]\n    C{Is it (x)?} --> A",
    ),
  ).toBe(
    'flowchart LR\n    A["Anode (oxidation)"] -->|e⁻| B[External load]\n    C{"Is it (x)?"} --> A',
  )
})

it("leaves valid shapes, quoted labels and other diagram types unchanged", () => {
  const flowchart = 'graph TD\n  A[(Database)] --> B["Already (quoted)"] --> C[[Subroutine]]'
  expect(quoteMermaidLabels(flowchart)).toBe(flowchart)
  const sequence = "sequenceDiagram\n  A->>B: call(x)"
  expect(quoteMermaidLabels(sequence)).toBe(sequence)
})
