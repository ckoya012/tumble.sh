# Retrieval labels and calibration fixtures

Data files for retrieval evaluation—not an executable workflow.

## Files

| File                      | Purpose                                                              |
| ------------------------- | -------------------------------------------------------------------- |
| `starter.json`            | Historical source-retrieval labels                                   |
| `corpus.jsonl`            | Public HN metadata snapshots                                         |
| `rerank-calibration.json` | Synthetic relevance labels (the reranker that used them was removed) |

## Status

- `legacy-search` and `legacy-evaluate` commands removed
- No replacement production-search evaluator
- Reranker code removed; search is vector-only

## Future evaluator

Should use:

- Explicit approval for paid reads and queries
- Isolated evaluation namespace
- Retained source coverage and negative controls
- Complete diagnostics without exposing private content

See [search configuration](../../../docs/LOCAL_KB_SNAPSHOT.md).
