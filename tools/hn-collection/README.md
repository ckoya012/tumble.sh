# HN collection (Rust, PostgreSQL)

`hn-collection` discovers official Hacker News items through the Firebase API, fetches the complete nested comment tree and the linked article, keeps all durable state in PostgreSQL, embeds through the OpenAI Batch API and publishes complete thread revisions to Turbopuffer. The commands follow `github-collection`'s format.

```sh
cargo build --release -p hn-collection

# Read-only progress: cursors, thread/job counts, blocked threads, pause state
hn-collection [--root DIR] report      --kb-config FILE [--kb hacker_news] --target-id ID

# Paid: fetch, build and stage threads, submit OpenAI batches, publish finished ones (may incur charges)
hn-collection [--root DIR] incremental --kb-config FILE [--kb hacker_news] --target-id ID [--batch-size N] [--dry-run]
hn-collection [--root DIR] backfill    --kb-config FILE [--kb hacker_news] --target-id ID [--batch-size N] [--stop-at TIME] [--dry-run]

hn-collection ingestion-admin …   # audited recovery (see POSTGRES_INGESTION.md)
hn-collection ingest …            # finite supplied-chunk ingestion for other knowledge bases
```

`bun run hn:incremental -- --target-id ID`, `bun run hn:backfill -- …` and `bun run hn:report -- …` run the same commands through Cargo.

## Prerequisites

- **Runtime platform configuration**: `--kb-config`, or `KB_CONFIG_PATH`. The selected knowledge base must use the `hn_firebase` adapter.
- **Embedding model**: the configuration names it by variable (`"model_env": "OPENAI_EMBEDDING_MODEL"`), for example `OPENAI_EMBEDDING_MODEL=text-embedding-3-small`, with `dimensions` in the configuration (256 in production). The model and dimensions are part of the target identity, so changing either needs a new target.
- **Credentials**: `DATABASE_URL` and the key variables named in the configuration (normally `OPENAI_API_KEY` and `TURBOPUFFER_API_KEY`), read from the environment or `<root>/.env`. `report` and `--dry-run` need only `DATABASE_URL` (and the model variable).
- **Optional batch limits**: `OPENAI_BATCH_MAX_INPUTS` (inputs per batch, default 20,000, at most 50,000) and `OPENAI_BATCH_MAX_IN_FLIGHT` (open batches per target, default 4).
- **A provisioned target**: `tumble-ops provision-target --kb hacker_news --target-id ID --execute` registers the target and writes the `hn_postgres_handoff` marker. The commands refuse a target without a matching marker; they never create one.
- **A spending limit on the OpenAI project or key.** The commands have no document, per-run or runtime limit. `policy.max_documents` is optional; omitted means unlimited.

## Commands

| Command        | Behavior                                                                                                                                                                                                                                                                                                                                                         |
| -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `incremental`  | Continues from the saved `incremental_next` cursor up to HN's current maximum and reads the `updates` feed; new comments refresh their thread. Then exits when caught up; at most 64 jobs that wait for a later retry stay queued for the next run.                                                                                                              |
| `backfill`     | Scans item IDs from `backfill_next` down to item 1. Resumable; exits immediately once the cursor reaches 0 and nothing is left to build. It discovers no new window while 10,000 built threads wait for vectors. `--stop-at <RFC 3339 UTC>` stops gracefully after the current step and releases the lease. Without it, backfill runs until history is complete. |
| `--batch-size` | Item IDs per window, 1 to 100,000 (default 1,000). See **Windows**.                                                                                                                                                                                                                                                                                              |
| `report`       | Read-only. No lease, no provider client.                                                                                                                                                                                                                                                                                                                         |
| `--dry-run`    | Prints the planned ID range from the stored cursors and HN's maximum item. Writes nothing, takes no lease and calls no embedding or vector service.                                                                                                                                                                                                              |

**Windows.** Both commands repeat one cycle: save the next window of `--batch-size` item IDs as candidates and move the cursor past it, then drain the window. Draining resolves the candidates (32 Firebase requests at a time, admissions one at a time), fetches every admitted thread's comment tree, then builds and stages the threads one at a time. The next window is discovered only after that. A new window starts only when the previous one has at most 64 unfinished jobs, all waiting to retry, so a wide outage delays the next window instead of letting work pile up. Candidates deferred to later (score rechecks) do not hold a window back. Queued work follows the window size, not the backlog, and a stopped run leaves at most one window of durable jobs. Process memory is bounded by one thread at a time, 256 fetch claims and 1,000 candidates. Each window logs one line: its ID range, the number of thread builds and its duration.

**Embedding (OpenAI Batch API).** Building a thread stages its chunks in PostgreSQL. If every chunk's vector is already cached (a refresh with no new text), the thread is published at once. Otherwise it waits for a batch. At least once a minute, after each window and before exiting, the run:

1. checks its open batches and, for each finished one, streams the result files and stores the vectors (an input OpenAI refused with a 4xx is recorded as blocked; inputs it did not return are submitted again);
2. publishes every staged thread whose vectors are all present, oldest first, up to 6 at a time (Turbopuffer commits a namespace's writes in batches, so one write at a time managed about one document a second; every started write is allowed to finish, even if another fails);
3. submits the missing inputs of staged threads as new batches (one input per request, `custom_id` = the embedding key), up to the batch limits.

**Synchronous mode (`--embeddings sync`).** Batch is the default. With `--embeddings sync` (used by the `hn-incremental` and `hn-hourly` recipes for the incremental step), step 3 instead embeds the missing inputs through the synchronous endpoint, in requests of 128, paced to `OPENAI_SYNC_TOKENS_PER_MINUTE` (default 500,000 on average), stores them and publishes the threads they complete in the same run. Open batches from earlier runs are still collected. A new story is searchable within the run that admits it; a local run admitted and published 24 threads (4,679 vectors, about 420,000 tokens) in 84 seconds. Backfill keeps batch.

In batch mode the run never waits for a batch: open batches stay at OpenAI and a later run collects them, so a new thread becomes searchable after its batch finishes (usually minutes to hours, at most 24 hours) and the next run. A batch OpenAI rejects as a whole (for example the project's enqueued-token limit) returns its inputs, and the run waits 10 minutes before submitting again. `report` shows `embedding_batches` (open batches, requested and refused inputs), `threads.ready` (a built revision waiting for vectors or publication), `threads.published` (the latest revision is live) and `threads.searchable` (any revision is live). A refreshed thread with new comments counts as `ready` until its new vectors arrive, but stays `searchable` with its previous revision.

**Planner statistics.** The embedding queries use per-row index lookups (`OFFSET 0` subqueries), so they do not depend on PostgreSQL statistics; without that, a fresh target's first publication query compared every chunk with every vector and ran for over 40 minutes on 99 threads. Each run also refreshes statistics on the ingestion tables (`ANALYZE`) at most every 5 minutes, because bulk staging outpaces autovacuum and other queries still plan from them.

**Retries.** Every network call is retried in place with exponential backoff (1 s, doubling up to 32 s, with jitter; a Retry-After of up to 60 s replaces the delay), so one failed call does not stop the batch:

| Call                                           | Retried on                                                                                      | In place | Then                                                                                                                                                              |
| ---------------------------------------------- | ----------------------------------------------------------------------------------------------- | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Firebase item                                  | transport, cut-off or invalid body, 429, 5xx                                                    | 4 times  | The item waits durably: 60 s, doubling to 1 hour. After 8 fetch attempts its thread is blocked with `source_unavailable`; a candidate waits 60 s and tries again. |
| Linked article                                 | transport, 408, 429, 5xx                                                                        | 2 times  | The thread publishes with `article_status: unavailable`.                                                                                                          |
| OpenAI batch upload, creation, status, results | transport, 408, 429, 5xx (creation: not after a transport failure, because the batch may exist) | 5 times  | The run stops without pausing; the next run continues.                                                                                                            |
| Turbopuffer write                              | transport, 429, 5xx                                                                             | 5 times  | 429/5xx: the run stops without pausing. Ambiguous transport failure: the target pauses for review.                                                                |

Other HTTP errors (400, 401, 403, 404) are never retried. A thread whose comments are still waiting to retry is checked again after 2 s, doubling up to about 1 minute.

**Candidates.** Stories below `min_score` are rechecked every 6 hours until they are 2 days old, then dropped. Backfill skips comments, polls and jobs without walking up to their story, because it reaches every story by its own ID. IDs still null 100,000 below the maximum are dropped as missing.

**Refreshes.** The `updates` feed lists only the last few minutes of changes, so both commands also refresh known threads on a schedule: every 6 hours while a thread is under 3 days old, then every 7 days until it is 30 days old. Older threads are refreshed only through `updates`.

**Storage.** After a thread generation is built, its per-comment source nodes and comment fetch jobs are deleted by exact key (`prune_source_generation`), and acknowledging a publication deletes the thread's superseded chunk revisions, so refreshes do not accumulate copies of a thread. `hn_owner:<item>` rows (one per fetched item, used to map new comments to their thread), root snapshots and cached embeddings are kept and grow with the corpus.

On a target's first run (whichever command runs first), both cursors are set from HN's newest item ID: `backfill_next = max` and `incremental_next = max + 1`. Backfill covers every ID at or below that point and incremental every ID above it, with no gap and no overlap. A thread already admitted by one command is recognized as known by the other.

Both commands share one target lease, so only one runs at a time. SIGTERM (`docker stop`) or Ctrl-C stops either one after its current step and releases the lease.

### Failures

| Class       | Examples                                                                                                                                                           | Behavior                                                                                                                                                                                                                                                                                                                           |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Thread data | no visible content, story deleted/dead/below `min_score`, thread over the size bounds (10,000 chunks, 16 MiB, 64 MiB source, 100,000 nodes), invalid comment graph | The thread's document and jobs are blocked with a stable code (`no_visible_content`, `not_eligible`, `thread_too_large`, `invalid_source_graph`, `source_unavailable`) and the run continues. Published rows stay searchable. `report` lists `blocked_jobs` by code; `ingestion-admin requeue-blocked [--code CODE]` retries them. |
| Dependency  | PostgreSQL unavailable; OpenAI transport, 401/402/403/408/429/5xx; Turbopuffer 429/5xx, after the retries in **Retries**                                           | The run stops **without pausing** and releases the lease. Queued work stays queued, so the next run retries it.                                                                                                                                                                                                                    |
| Integrity   | identity or generation mismatch, lost lease, invalid persisted cursor, ambiguous Turbopuffer write                                                                 | The target is paused with `ingestion_review_required` for operator review.                                                                                                                                                                                                                                                         |

## Ingestion flow

1. **Discover**: durably save candidate IDs before moving a native cursor
2. **Fetch**: durable root/comment jobs build the complete nested-comment frontier; publisher HTML/plain text is fetched with response bounds and shared host pacing, and Readability extracts content
3. **Construct**: validate the complete frontier and stage an immutable thread revision and its chunks
4. **Embed**: reuse PostgreSQL vectors keyed by full embedding identity; missing vectors come from OpenAI batches (see **Embedding**)
5. **Publish**: once every vector is present, replace complete thread rows in Turbopuffer through a fenced publication intent; PostgreSQL records acknowledgement only after confirmation

### Publisher behavior

- SSRF protections, DNS pinning, redirect validation, host pacing (500 ms) and a 4 MiB response limit
- Failures never become fake article vectors; the submission and comments publish with `article_status: unavailable`
- No PDF/browser execution, asset archival, paywall bypass or robots.txt enforcement

## Turbopuffer rows

Each row is one chunk of a story's text, its linked article or one comment, with a 256-dimension vector and these filterable attributes. Chunks hold at most 1,024 `cl100k_base` tokens with a 128-token overlap and split on Markdown structure (headings, paragraphs, sentences, then words). Each item is chunked on its own, so one comment never shares a chunk with another. Every chunk starts with a header that names the thread (the title, or `Comment on "<title>" (Hacker News)`), so a chunk is retrievable on its own; `body_offset` is the byte length of that header. A link story without post text has no `submission` row, because its title is already on every other row.

| Attribute                                             | Value                                                                                                                         |
| ----------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `thread_id`, `title`, `score`, `source_url`           | The story's ID, title, points and linked URL                                                                                  |
| `submitter`, `thread_created_at`                      | The story's author and posting time (Unix seconds), on every row                                                              |
| `domain`                                              | Host of `source_url`, lowercase without `www.`; empty for text posts                                                          |
| `story_type`                                          | `show_hn`, `ask_hn`, `launch_hn`, `tell_hn` or `story`, from the title prefix                                                 |
| `descendants`                                         | The story's comment count when it was last fetched                                                                            |
| `kind`                                                | `submission`, `article` or `comment`                                                                                          |
| `item_id`, `parent_id`, `depth`                       | The item the text comes from, the item it replies to, and its reply depth (0 for the story and article, 1 for a direct reply) |
| `author`, `created_at`                                | Who wrote this text and when (Unix seconds); `author` is empty on `article` rows                                              |
| `url`, `chunk_index`, `chunk_count`, `article_status` | Link to the item or article, chunk position, and whether the article was fetched                                              |
| `body_offset`                                         | Byte length of the context header at the start of `text`; the body starts here                                                |

For example, filter `["And", [["author", "Eq", "pg"], ["created_at", "Gte", 1704067200], ["created_at", "Lt", 1735689600]]]` with a vector query finds one user's comments in 2024. Values copied from the story are current as of the thread's last refresh (up to 30 days after posting).

## Supplied documents

`ingest` (alias `postgres-ingest`) handles **already normalized, complete documents**:

```sh
./target/release/hn-collection ingest --config APPROVED_CONFIG \
  --kb SOURCE_KB --target-id TARGET --input documents.jsonl --execute
```

Raw Algolia/Firebase/BigQuery exports are **not** valid supplied-document input.

## Source exports

For raw data acquisition only (not ingestion): `scripts/hn-source-export/bigquery-export.sh`.

See [POSTGRES_INGESTION.md](POSTGRES_INGESTION.md) for target identity and recovery.
