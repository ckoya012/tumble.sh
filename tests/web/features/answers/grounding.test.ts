import { expect, it } from "vitest"
import dataset from "../../../../apps/web/eval/citation-support.json"
import { assessCitation } from "../../../../apps/web/src/features/answers/grounding"

const source = {
  number: 1,
  hn_id: 42,
  title: "Security fix timing",
  article_url: "https://example.org/security",
  discussion_url: "https://news.ycombinator.com/item?id=42",
  excerpt: "Ubuntu package updates are measured from public disclosure.",
  score: 0,
}

for (const example of dataset.cases) {
  it(`citation-support evaluation: ${example.id}`, () => {
    expect(
      assessCitation(
        example.claim,
        example.number,
        example.url,
        "empty_sources" in example ? [] : [source],
      ),
    ).toBe(example.expected)
  })
}
