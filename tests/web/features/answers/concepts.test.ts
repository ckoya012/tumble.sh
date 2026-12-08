import { describe, expect, it } from "vitest"
import {
  citationDirective,
  conceptDirective,
  conceptsToMarkdown,
  createConceptRenderer,
} from "../../../../apps/web/src/features/answers/concepts"

describe("persisted concept markers", () => {
  it("converts Korean concepts between separate inline code spans", () => {
    const sentence =
      "예를 들어 DEFLATE는 [[LZ77]] 계열의 백레퍼런스와 [[허프만 부호화]]를 결합한다. ZIP과 gzip은 흔히 DEFLATE를 사용한다."
    expect(conceptsToMarkdown(sentence)).toContain(conceptDirective("LZ77"))
    expect(conceptsToMarkdown(sentence)).toContain(conceptDirective("허프만 부호화"))
    const mixed = sentence.replace("DEFLATE는", "`DEFLATE`는").replace("ZIP과", "`ZIP`과")
    expect(conceptsToMarkdown(mixed)).toContain(conceptDirective("LZ77"))
    expect(conceptsToMarkdown(mixed)).toContain(conceptDirective("허프만 부호화"))
  })

  it("normalizes LaTeX math without changing code or ordinary brackets", () => {
    expect(conceptsToMarkdown(String.raw`\[\text{decompress}(\text{compress}(x)) = x\]`)).toBe(
      "\n$$\n" + String.raw`\text{decompress}(\text{compress}(x)) = x` + "\n$$\n",
    )
    expect(conceptsToMarkdown(String.raw`Inline \(x^2\) here`)).toBe("Inline $x^2$ here")
    expect(conceptsToMarkdown(String.raw`[ \text{compress}(x) = x ]`)).toBe(
      "$$\n" + String.raw`\text{compress}(x) = x` + "\n$$",
    )
    expect(conceptsToMarkdown("[ordinary text] and [1, 2]")).toBe("[ordinary text] and [1, 2]")
    expect(conceptsToMarkdown(String.raw`\`\(x\)\``.replaceAll("\\`", "`"))).toBe(
      String.raw`\`\(x\)\``.replaceAll("\\`", "`"),
    )
    expect(conceptsToMarkdown("```python\n[ \\text{x} ]\n``` ")).toBe(
      "```python\n[ \\text{x} ]\n``` ",
    )
    expect(conceptsToMarkdown("$[[x]]$ then [[attention]]")).toBe(
      "$[[x]]$ then " + conceptDirective("attention"),
    )
  })

  it("preserves fenced code including incomplete fences and literal markers", () => {
    const source = "```python\nx = [[1, 2]]\nprint(x)\n```\nExplore [[attention]]"
    expect(conceptsToMarkdown(source)).toBe(
      source.replace("[[attention]]", conceptDirective("attention")),
    )
    expect(conceptsToMarkdown("~~~python\nx = [[tokens]]")).toBe("~~~python\nx = [[tokens]]")
    expect(conceptsToMarkdown("Use `[[tokens]]` then [[attention]]")).toBe(
      "Use `[[tokens]]` then " + conceptDirective("attention"),
    )
  })

  it("removes heading markers without making headings branch links or consuming prose selections", () => {
    const answer =
      "## [[Zeeq.ai repository]]\n\n### 2. [[AG-UI]] — interface between agents and your frontend\n\nAG-UI connects the frontend. [[Zeeq.ai repository]] provides the service."
    const result = conceptsToMarkdown(answer, ["AG-UI", "Zeeq.ai repository"])
    expect(result).toContain("## Zeeq.ai repository")
    expect(result).toContain("### 2. AG-UI — interface between agents and your frontend")
    expect(result).toContain(conceptDirective("AG-UI") + " connects the frontend.")
    expect(result).toContain(conceptDirective("Zeeq.ai repository") + " provides the service.")
    expect(result.match(/:concept\[/g)).toHaveLength(2)
    expect(result).not.toContain("[[")
    expect(answer).toContain("[[AG-UI]]")
  })

  it("cleans ATX, setext and emphasized headings while preserving heading code and math", () => {
    expect(conceptsToMarkdown("## **[[AG-UI]]**", [])).toBe("## **AG-UI**")
    expect(conceptsToMarkdown("[[AG-UI]]\n===")).toBe("AG-UI\n===")
    expect(conceptsToMarkdown("## `[[literal]]` and $[[x]]$ and [[AG-UI]]")).toBe(
      "## `[[literal]]` and $[[x]]$ and AG-UI",
    )
    expect(conceptsToMarkdown("## [[AG-UI", [])).toBe("## [[AG-UI")
  })

  it("converts concepts to safe local Markdown links", () => {
    expect(conceptsToMarkdown("Use [[self attention]] now.")).toBe(
      "Use " + conceptDirective("self attention") + " now.",
    )
  })
})

describe("validated answer annotations", () => {
  it("enriches the AKS answer with exact existing phrases without editing raw text", () => {
    const answer =
      "## eBPF\n\nCilium uses [[eBPF]] for packet processing. Its identity-based policy applies labels. It supports kube-proxy replacement. eBPF appears again."
    const result = conceptsToMarkdown(answer, [
      "eBPF",
      "identity-based policy",
      "kube-proxy replacement",
    ])
    expect(result).toContain("## eBPF")
    expect(result).toContain(conceptDirective("eBPF"))
    expect(result).toContain(conceptDirective("identity-based policy"))
    expect(result).toContain(conceptDirective("kube-proxy replacement"))
    expect(result.match(/:concept\[/g)).toHaveLength(3)
    expect(answer).toContain("[[eBPF]]")
    expect(result).not.toContain("[[eBPF]]")
  })

  it("skips protected Markdown, absent phrases, duplicates and the current path", () => {
    const answer =
      "# causal masking\n\n`causal masking` $causal masking$ [causal masking](https://example.org)\n\n> causal masking\n\n```txt\ncausal masking\n```\n\nProse explains causal masking. [[causal masking]] and [[current topic]] and [[extra mechanism]]."
    const result = conceptsToMarkdown(
      answer,
      ["causal masking", "causal masking", "invented", "current topic"],
      ["current topic"],
    )
    expect(result.match(/:concept\[/g)).toHaveLength(1)
    expect(result).toContain("Prose explains " + conceptDirective("causal masking"))
    expect(result).toContain(
      "`causal masking` $causal masking$ [causal masking](https://example.org)",
    )
    expect(result).not.toContain("[[extra mechanism]]")
  })

  it("links only the first occurrence of each selected concept", () => {
    const result = conceptsToMarkdown(
      "[[eBPF]] [[eBPF]] [[packet routing]] [[pod addressing]] [[service identity]]",
    )
    expect(result.match(/:concept\[/g)).toHaveLength(4)
    expect(result).not.toContain("[[")
    expect(conceptsToMarkdown("antiattention; attention", ["attention"])).toBe(
      "antiattention; " + conceptDirective("attention"),
    )
    expect(conceptsToMarkdown("多頭注意機構を説明します。", ["多頭注意機構"])).toContain(
      ":concept[多頭注意機構]",
    )
  })
})

it("respects adaptive selections independent of answer length with a 15-link safety ceiling", () => {
  const terms = [
    "eBPF",
    "network policy",
    "CNI plugin",
    "Azure CNI Overlay",
    "pod CIDR",
    "NAT",
    "Hubble",
    "kube-proxy replacement",
    "Gateway API",
    "private endpoints",
  ]
  const markers = terms.map((term) => `[[${term}]]`).join(". ")
  expect(conceptsToMarkdown(markers).match(/:concept\[/g)).toHaveLength(10)
  expect(
    conceptsToMarkdown(markers + " Supporting explanation.".repeat(160)).match(/:concept\[/g),
  ).toHaveLength(10)
  const longAnswer = terms.join(". ") + " Supporting explanation.".repeat(160)
  expect(conceptsToMarkdown(longAnswer, terms.slice(0, 2)).match(/:concept\[/g)).toHaveLength(2)
  expect(conceptsToMarkdown(longAnswer, []).match(/:concept\[/g)).toBeNull()
  const codeHeavy = `\`\`\`text\n${"code ".repeat(1000)}\n\`\`\`\n${markers}`
  expect(conceptsToMarkdown(codeHeavy).match(/:concept\[/g)).toHaveLength(10)
  const tooMany = Array.from({ length: 20 }, (_, i) => `mechanism ${i}`)
  expect(
    conceptsToMarkdown(tooMany.map((term) => `[[${term}]]`).join(". ")).match(/:concept\[/g),
  ).toHaveLength(15)
  expect(conceptsToMarkdown(tooMany.join(". "), tooMany).match(/:concept\[/g)).toHaveLength(15)
  expect(
    conceptsToMarkdown("**Emphasis alone** is not concept selection.").match(/:concept\[/g),
  ).toBeNull()
})

describe("streamed concept rendering", () => {
  const streamed = [
    "## Intro to [[attention]]\nA heading directly followed by prose about [[softmax]].\n\nNext paragraph.\n===\n\n[[setext]] candidate\n---\n\nTail [[term]].",
    "Before.\n\n```python\nx = [[not linked]]\n\nstill code\n```\n\nAfter [[fence]].\n\n~~~\nunclosed [[tilde]]\n\nstill code",
    "Prose.\n\n``` info`with`ticks\n[[not a fence]]\n\nMore [[prose]].\n\n```\n[[code]]\n```\n\nDone [[done]].",
    "Math:\n\n$$\n[[x]] + y\n\n= z\n$$\n\nThen [[algebra]] and $[[inline]]$.\n\n$$ meta\n[[open math]]\n\nstill math",
    String.raw`Display \[` +
      "\n\n" +
      String.raw`x = [[y]]` +
      "\n\n" +
      String.raw`\]` +
      "\n\nAnd " +
      String.raw`\(a\)` +
      " [[after math]].\n\n" +
      String.raw`Open \(` +
      "\n\n[[pending]]",
    "1. Step [[one]]\n\n   ```bash\n   echo [[shell]]\n   ```\n\n   continued [[step text]]\n\n2. Step two\n\n- bullet\n\n      indented code [[no]]\n\nOutside [[outside]].",
    "> Quote [[quoted]]\n\n> Second quote\nlazy [[lazy]]\n\n<div>\n[[html]]\n\n</div>\n\n<!--\n\n[[comment]]\n\n-->\n\nAfter [[comment end]].",
    "Use [ref] and [[linked]].\n\nMiddle [[middle]].\n\n[ref]: https://example.com\n\nEnd [[end]].",
    "See [[quoted]] and [quoted].\n\nMiddle [[middle]].\n\n> [quoted]: /url\n\nEnd [[end]].",
    "Types like `{ [key: string]: T }` and arr[i]: value.\n\nMore [[types]].\n\n```ts\nconst x: { [k: string]: number } = {};\n```\n\nDone [[done]].",
    Array.from(
      { length: 20 },
      (_, i) => `Paragraph ${i} explains [[mechanism ${i}]] and [[mechanism ${i % 3}]].`,
    ).join("\n\n"),
    "Text with `code\n\nspan` and [[after span]].\n\n`another [[inline]]` then [[visible]].",
  ]

  it("matches the full conversion at every streamed prefix", () => {
    for (const annotations of [undefined, ["softmax", "prose", "mechanism 4", "outside"]]) {
      for (const response of streamed) {
        const render = createConceptRenderer()
        // Every line boundary and its neighbours, plus a sample of mid-line positions.
        const ends = [...response].flatMap((character, index) =>
          character === "\n" ? [index, index + 1, index + 2] : index % 11 ? [] : [index],
        )
        for (const end of new Set([...ends, response.length])) {
          const prefix = response.slice(0, end)
          expect(render(prefix, annotations, ["Topic"]), JSON.stringify(prefix)).toBe(
            conceptsToMarkdown(prefix, annotations, ["Topic"]),
          )
        }
      }
    }
  }, 30_000)

  it("starts over when settings change or the response is replaced", () => {
    const render = createConceptRenderer()
    const response = "First [[alpha]].\n\nSecond [[beta]].\n\nThird gamma."
    expect(render(response)).toBe(conceptsToMarkdown(response))
    expect(render(response, ["gamma"])).toBe(conceptsToMarkdown(response, ["gamma"]))
    expect(render(response, ["gamma"], ["alpha"])).toBe(
      conceptsToMarkdown(response, ["gamma"], ["alpha"]),
    )
    expect(render("Replaced [[answer]].\n\nNew text.")).toBe(
      conceptsToMarkdown("Replaced [[answer]].\n\nNew text."),
    )
  })
})

it("turns numbered http(s) links into citation directives and leaves other links alone", () => {
  expect(conceptsToMarkdown("Fact [2](https://x.example/a?b=1).")).toBe(
    "Fact " + citationDirective("2", "https://x.example/a?b=1") + ".",
  )
  expect(conceptsToMarkdown("[3](javascript:alert(1)) and [docs](https://x.example)")).toBe(
    "[3](javascript:alert(1)) and [docs](https://x.example)",
  )
  expect(conceptsToMarkdown("`[4](https://x.example)`")).toBe("`[4](https://x.example)`")
  expect(conceptsToMarkdown("> Quoted [[term]] claim [5](https://x.example/q)")).toBe(
    "> Quoted [[term]] claim " + citationDirective("5", "https://x.example/q"),
  )
})

it("turns narrow no-break spaces between words into spaces but keeps number grouping", () => {
  expect(
    conceptsToMarkdown("## What an\u202f[[ion]]\u202fIs\n\nOne mole is 96\u202f485\u202fC.\n"),
  ).toBe("## What an ion Is\n\nOne mole is 96\u202f485\u202fC.\n")
})
