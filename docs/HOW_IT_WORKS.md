# How Tumble works

Tumble is a saved, branching learning conversation. Ask a question, follow a concept into a child panel, and come back to any saved branch without regenerating it.

This guide explains how the system fits together and why it is built that way. Runbooks live elsewhere: [README](../README.md) (setup and scheduled ingestion), [Knowledge platform config](KNOWLEDGE_PLATFORM.md), [Local snapshot](LOCAL_KB_SNAPSHOT.md), [GitHub Trending](GITHUB_TRENDING.md), [HN ingestion](../tools/hn-collection/README.md) and [operators](../tools/production-ops/README.md).

**Contents:** [Architecture](#1-architecture) · [Data and access](#2-data-and-access) · [Answering a question](#3-answering-a-question) · [Retrieval](#4-retrieval) · [Ingestion](#5-ingestion) · [Frontend](#6-frontend) · [Roadmaps](#7-roadmaps) · [Production](#production-deployment) · [Operations](#9-operations-and-security) · [Code map and checks](#10-code-map-and-checks)

## 1. Architecture

```
React browser ── JSON + SSE ── Rust API (one process; also serves the built frontend)
                                 ├── PostgreSQL: conversations, access, learning tools, usage, coordination
                                 ├── OpenRouter: answers and learning calls
                                 └── Optional retrieval
                                       ├── OpenAI: question embeddings (cached in memory)
                                       └── Turbopuffer, or a local pgvector snapshot of it
Ingestion CLIs (separate, scheduled) ── PostgreSQL state ── OpenAI embeddings ── Turbopuffer
```

React 19 + Vite on the frontend; Rust (Axum, Tokio, SQLx) on the backend. The Rust crates split responsibilities inside one deployable app; they are not microservices (incremental API rebuilds were already ~1.3 s, so the split is for structure, not build time).

**Key decisions**

- **PostgreSQL is the only coordinator.** Rate buckets, generation leases and admission locks all live there. No broker, queue service or distributed reservations until a workload proves they are needed.
- **No accounts yet.** Ownership is a capability token held by the browser (see below). Accounts are deliberately last on the roadmap.
- **Retrieval reads pre-ingested content.** Conversations never crawl the web live; ingestion is a separate batch pipeline.

## 2. Data and access

| Record      | Meaning                                                                                          |
| ----------- | ------------------------------------------------------------------------------------------------ |
| Exploration | A session: title, root panel, owner-token hash, default source policy                            |
| Node        | A panel: parent/depth, source override, and the frozen parent explanation that caused the branch |
| Turn        | One prompt/answer attempt with status, evidence, policy and generation identity                  |
| Revision    | A new turn linked to the older one; earlier answers and evidence are kept                        |

- **Branches freeze their parent context**, even when opened mid-stream, so a branch never changes under the learner. Matching siblings are reused; saved branches never regenerate.
- **Regeneration creates a new turn** rather than overwriting. Version navigation follows ID ancestry, not equal prompt text. Revising an exchange marks later exchanges _context-stale_: still readable, but excluded from model context until regenerated.
- **Ownership is a capability.** Creation returns a random token; the browser keeps it, the server stores only its BLAKE3 hash, and owner requests send `Authorization: Bearer …`. Losing browser storage loses ownership — the accepted cost of having no accounts. Format checks run before any database lookup.
- **Shares** are read-only and cover the whole exploration or one root-to-panel path (siblings and descendants excluded). The token stays in the URL fragment and is sent as `X-Share-Token`, never a query parameter, so it doesn't leak into logs. Every panel, history and search read rechecks scope.
- **Deletion** cascades content and share grants. Deleting during a live generation returns 409. Content-free usage accounting is kept.

| Store                     | Contents                                                                          |
| ------------------------- | --------------------------------------------------------------------------------- |
| PostgreSQL                | Conversations, shares, learning tools, roadmap context, `model_usage`             |
| Turbopuffer               | Published source passages and embeddings — never private conversations            |
| Local snapshot PostgreSQL | Read-only pgvector copies of Turbopuffer namespaces (development)                 |
| Browser storage           | Owner tokens, up to 200 recent explorations, roadmap progress                     |

**Migrations.** The schema starts from one baseline (`0001_current_schema.sql`), incompatible with databases that ran the old migration chain. Add new incremental migrations; never edit applied ones. Rolling back code does not roll back data, so stop old workers before incompatible changes.

## 3. Answering a question

1. **Prepare.** Authorize, check limits, and load the question, ancestor titles, the frozen parent explanation and up to eight recent local exchanges.
2. **Retrieve** evidence if the panel selects knowledge bases (otherwise no embedding or search happens).
3. **Admit.** One transaction rechecks capacity and the prepared inputs under the same locks that mutations use (exploration lock before node lock, to avoid inversion with branch creation). A racing edit returns 409 _before_ any provider money is spent.
4. **Save, then stream.** The turn and its evidence are saved, `start` is emitted, and provider SSE is parsed, persisted periodically and forwarded as browser SSE (`start`, `text`, `concept`, `done`, `error`, replay `snapshot`). Partials are saved before branch concepts become clickable.
5. **Complete and enrich.** The final answer is saved; background concept extraction may add validated links later without delaying completion.

**Prompt budget.** Provider input is capped at 100 KB of text (`apps/api/src/prompt.rs`): up to 12 KB for the parent explanation, then history as a _continuous_ recent sequence (selection stops at the first exchange that does not fit, so the model never sees gaps). The question and evidence are always kept. History slices are chosen before rendering, so omitted answers are never copied. Passages are marked as untrusted data.

**Recovery.** An `Idempotency-Key` identifies each action, so retrying an uncertain request reattaches to its saved attempt. PostgreSQL leases fence workers: writes need an unexpired running lease, so an expired worker cannot overwrite its replacement. A dropped connection is _not_ treated as a failed generation — the browser releases the stream and polls the saved attempt. Stop/disconnect cancels the provider call and keeps the saved partial.

**Provider.** All model calls go to OpenRouter with reasoning enabled and `provider.only = [OPENROUTER_PROVIDER]`, `allow_fallbacks: false`: an outage fails loudly instead of silently switching to a different provider. Helper calls use low reasoning effort because reasoning tokens count against `max_tokens`. Reasoning is neither shown nor stored; each request is rebuilt from saved history.

| Stage                   | Limit                         |
| ----------------------- | ----------------------------- |
| Retrieval preparation   | 15 s                          |
| Answer generation       | 120 s (up to 2 HTTP attempts) |
| Headers / first content | 15 s / 15 s                   |
| Content idle            | 20 s                          |

A request is never retried after content has arrived; final persistence is outside the inference deadline.

**Concepts.** `[[concept]]` markers and background suggestions become branch links only if they are exact phrases in eligible prose (not headings, code, links or quotes), deduplicated, not on the current path, and at most 15. The model picks; the server validates. Enrichment only runs for answers ≥ 200 characters when a concurrency slot is free, and only writes if the answer is unchanged.

## 4. Retrieval

Retrieval-augmented generation supplies stored passages to the answer model. It supplements model knowledge; it is not live search or fact-checking.

```
question → optional standalone rewrite (follow-ups, once for all selected KBs) → OpenAI embedding (cached)
        → Turbopuffer or local pgvector ANN → layout checks → similarity threshold
        → bounded evidence packing → answer with saved sources
```

- **Backend** is chosen by `KB_SEARCH_BACKEND`: `turbopuffer` (production), `local_snapshot` (development, see [Local snapshot](LOCAL_KB_SNAPSHOT.md)) or `disabled`. Unknown values fail closed. The knowledge-base config (`KB_CONFIG_PATH`, [format](KNOWLEDGE_PLATFORM.md)) is loaded once at startup; the browser only receives names, descriptions and availability from `/api/knowledge-bases`.
- **Embeddings** must match the index: rows carry `embedding_model`, `embedding_provider` and `provider_precision`, and index readiness is checked _before_ paying for an embedding. Up to 1,024 question vectors are cached per process; failed calls are not cached. Knowledge bases sharing a model share one call.
- **Selection is vector similarity only.** At most 3 documents per KB and 3 chunks per document, each scoring ≥ `MIN_SCORE` 0.46 (calibrated for `text-embedding-3-small`/256: relevant results scored 0.50–0.74, unrelated ≤ 0.43; re-measure if the model changes). An empty result stays empty rather than being padded with weak passages. The former reranker was removed because no route used it. Scores mean relevance, not truth or freshness.
- **Hacker News rows.** Articles and discussions are both evidence. Comment and post-text chunks of one thread form one source titled `HN discussion: <title>` that links to the thread, so a busy thread takes one document slot. The answer instructions tell the model that discussion is user opinion, to be attributed to commenters, not presented as article findings. Each chunk starts with a context header (the title); `body_offset` lets retrieval show the body without it.
- **Packing.** Candidates from all selected KBs are interleaved and packed once, URL-deduplicated, up to 5 sources and 6,000 bytes of serialized evidence. Each article gets up to 3 complementary excerpts made of whole paragraphs or sentences, chosen for question-term coverage and novelty (`crates/knowledge/src/evidence.rs`); text is never cut mid-sentence.
- **Failures** carry a `RetrievalFailure` kind; the browser gets that kind's message as a 503 and the log keeps the detail.
- **Policies.** Panels store sorted KB-ID arrays (`[]` = general knowledge; legacy `general`/`hacker_news` scalars still decode). Changes affect future answers only. Saved selections and citations stay readable after a KB is removed.

**Citations snapshot the evidence.** Each saved source has number, title, URL, excerpt, score, `provider` and provider metadata. Because the exact excerpt is saved with the answer version, later article edits or takedowns do not change old citations. A citation identifies _supplied_ evidence, not verified truth; unmatched citations stay plain links marked "Excerpt not matched".

## 5. Ingestion

Standalone Rust CLIs, independent of the API: `tools/hn-collection` (Hacker News), `tools/github-collection` (Trending and star backfill) and `tools/production-ops` (`tumble-ops provision-target`). They share `crates/ingestion-session` (provider session, failure classes) and `crates/ingestion-state` (PostgreSQL contracts).

**Targets pin identity.** A target row fixes KB, region, namespace, schema, embedding space, acquisition policy and optional `max_documents`. Only `provision-target` creates one, and one namespace has one target. Writers refuse to run against a mismatched config, so a model change can never mix vector spaces in one index.

**Publication is all-or-nothing per document.** A document's manifest points to one completely published chunk revision; chunks are written before the pointer, so readers never see partial revisions. Old chunks stay because in-flight readers may still hold the previous manifest (compaction would be a fresh-collection rebuild). PostgreSQL records a publication only after Turbopuffer confirms it, takedowns are durable so a replay cannot resurrect them, and a failed refresh keeps the last good content.

**HN `incremental` and `backfill`** walk item IDs in windows of `--batch-size` (default 1,000). Candidates are saved before the cursor moves; the window is drained (resolve → fetch comment tree → build → stage) before the next is discovered, and discovery pauses while more than 64 earlier jobs are unfinished. This bounds queued work by window size rather than backlog, so a stopped run leaves at most one window behind and memory stays at one thread plus 256 fetch claims. Stories need `min_score` points; low-scored stories are rechecked for 2 days. Threads are refreshed on new comments and on a decaying schedule (6 h for 3 days, then weekly to 30 days). Both commands share one target lease; production runs them back to back in `just hn-hourly`.

**Chunking.** HN items and GitHub READMEs are split by `markdown_chunks` (`crates/ingestion-session/src/chunking.rs`) into Markdown-aware chunks of at most 1,024 `cl100k_base` tokens with a 128-token overlap. If the Markdown parser panics on a document, that document is split as plain text with the same sizes and the run logs `Markdown parser panicked on <GitHub README owner/repo | HN item id>; split as plain text`.

**Embeddings: Batch for bulk, sync for freshness.**

- _Batch (default, all backfills):_ staged documents' missing inputs go to the OpenAI Batch API (≤ 20,000 inputs per batch, ≤ 4 open batches per target, `custom_id` = embedding key). Runs never wait; each run collects finished batches, publishes complete documents (6 writes in flight, because Turbopuffer commits a namespace's writes in batches) and submits more. Batch is half the price, at the cost of up to 24 h latency.
- _Sync (`--embeddings sync`, used by the scheduled `incremental` and `trending` runs):_ missing inputs are embedded through `/v1/embeddings` in the same run and published immediately, paced under `OPENAI_SYNC_TOKENS_PER_MINUTE` (default 500k, half the project limit, since the app embeds questions with the same key). Only never-requested inputs are embedded, so one key never gets vectors from both paths.
- Inputs OpenAI refuses are blocked (their document stays staged until `ingestion-admin approve-embedding`). Embedding queries use per-row `OFFSET 0` subqueries because on a fresh target without statistics PostgreSQL chose a cross-join plan that ran 40+ minutes; runs also `ANALYZE` the ingestion tables at most every 5 minutes.

**Failure classes** decide what a run does next:

| Class       | Example                                                   | Effect                                                               |
| ----------- | --------------------------------------------------------- | -------------------------------------------------------------------- |
| Thread data | deleted story, invalid comment graph                      | Block that document with a code; continue. `requeue-blocked` retries |
| Dependency  | PostgreSQL down, OpenAI/Turbopuffer 429/5xx after retries | Stop and release the lease; the next run retries                     |
| Integrity   | identity mismatch, lost lease, ambiguous write            | Pause the target until an operator resumes it                        |

Every non-success OpenAI response is logged as `OpenAI <call>: HTTP <status>: <type>/<code>: <message>` from its `error` object (control characters replaced, at most 500 characters), so a run that stops or pauses on an OpenAI error records why.

The crawler does not run JavaScript, extract PDFs, bypass paywalls or enforce robots.txt. Spending limits are set at the provider; the app has no money budgets.

**GitHub.** `trending` collects the daily Trending page's READMEs only (no code or linked docs); `backfill` searches repositories above a star threshold by creation-date windows, halving any window over GitHub's 1,000-result cap, and checkpoints both the windows left and the repositories pending. README collection dates are never presented as publication dates.

## 6. Frontend

- **No `useEffect` in components or hooks.** The only call is in `shared/lib/use-mount-effect.ts`. Keyed resources (loading, polling, aborts) live in `useSyncExternalStore` subscriptions whose cleanup aborts the old resource; storage state uses `useSyncExternalStore` too. `tests/web/shared/no-component-effects.test.ts` enforces it. This keeps lifecycle bugs (double fetches, stale aborts) out of components.
- **Streaming stays cheap.** Text updates are batched per animation frame; only the streaming answer re-renders, and `conceptsToMarkdown` reparses only the unfinished tail (~0.75 ms per frame on a 6 KB answer).
- **Loading:** metadata first, then active and parent answers — never the whole tree. Hidden tabs pause polling.
- **Code splitting.** The entry chunk holds the shell, workspace, sidebar, homepage and roadmap data. The Markdown engine loads lazily and is preloaded while a conversation is fetched; syntax highlighting loads only once a fenced code block appears, Mermaid only for Mermaid blocks. The workspace route itself is _not_ lazy, because deep links would then wait for a chunk before fetching data. Roadmap pages are a lazy route.
- **Markdown** uses `@pierre/words` (WebAssembly, so the CSP allows `'wasm-unsafe-eval'` but not JS `eval`). Raw HTML and images are dropped and code never runs. Concepts and numbered citations become inline islands that carry a random per-page token, so a directive the model types itself renders as text.
- **Mobile.** The workspace is a fixed-height shell. `useKeyboardViewport` tracks `visualViewport` while a text field is focused so the composer stays above the iOS keyboard; `100dvh` is used because iOS `100vh` excludes the toolbar.
- **Rejected after measurement:** shared query caches, list virtualization and a persistence worker. Lock waits (< 1 ms), saves (~1.4 ms) and quiz latency (almost all provider wait) did not justify their privacy and correctness cost.

**Saved-answer search** uses paginated PostgreSQL full-text and prefix queries, rechecks access per request, and is bounded by a 5 s handler deadline, a 3 s statement timeout and an in-process semaphore.

**Homepage.** Recent Articles (`GET /api/article-suggestions`) reads the top HN threads of the last 24 h from the local snapshot without any model call and caches results for 10 minutes; Turbopuffer has no discovery, so it reports `unavailable` there.

**Learning tools** act on an explicit saved answer version. Quizzes stream 3–5 questions in one model call and reveal them together; answers stay server-side and grading needs no model call. Summary and Sketchboard are paused in the UI with their APIs intact. Concurrent requests for the same target are rejected (409) via nonblocking advisory locks.

## 7. Roadmaps

Three curricula: Build and Deploy (`/roadmaps/end-to-end-project`, a practical 12-stage path) and two concept maps, DevOps and System Design.

- **Static TypeScript definitions** (`apps/web/src/features/roadmaps/definitions/`), validated by `defineRoadmap`, not generated content. Every user of a build sees the same curriculum; the model only writes the conversations. `bun run roadmaps:generate` exports them for the API.
- **Explicit topic IDs** separate identity from copy, so titles can change without breaking saved progress. Build and Deploy keeps its old `tumble:roadmap:devops:v3:` storage key for that reason.
- **Server-pinned teaching context.** The browser sends only `{roadmap_id, version, topic_id}`; `apps/api/src/roadmap.rs` resolves trusted guidance from the embedded catalog (unknown IDs → 422) and saves an immutable snapshot with the exploration. Branches, retries and revisions keep it, and editing the visible question cannot change it.
- **Progress is browser-local**, matching the no-accounts model. The diagram uses HTML cards and measured SVG connectors rather than a graph library.

## Production deployment

One Hetzner VM runs Docker Compose: PostgreSQL (`db`) and the app (`app`, port 80). Cloudflare terminates HTTPS (the zone redirects HTTP, because `crypto.randomUUID` needs a secure page), and the Hetzner firewall admits port 80 only from Cloudflare's ranges. Pulumi (`infra/pulumi`) owns the ECR repositories (keep 5 images), DNS and firewall.

- **Images.** The `Dockerfile` builds the Rust workspace once and produces `app` (API plus built frontend) and `ingestion` (the three CLIs). `.github/workflows/deploy-image.yml` runs CI and builds both on every `main` push, tagging them with the short commit hash and `latest`.
- **Deploy.** `deploy/compose.yaml` and `deploy/Justfile` are copied to `/opt/tumble`. `just deploy TAG` pulls and restarts only `app`, waits up to 60 s for `/api/ready`, records the tag, and on failure restarts the previous tag. The workflow deploys automatically only when `AUTO_DEPLOY=true` and CI passed. Deploys never start ingestion.
- **Ingestion** is a profile-only compose service run from root's crontab as one-off containers at the deployed tag. Each recipe holds a host `flock`, so an overlapping run skips instead of fighting over the target lease. Schedules, health checks and troubleshooting are in the [README](../README.md#scheduled-ingestion-production).
- **Search** stays off until `.env` sets `KB_CONFIG_PATH=/config/knowledge-platform.json` and `KB_SEARCH_BACKEND=turbopuffer` (template: `config/knowledge-platform.production.json`); restart the app after changing it.

## 9. Operations and security

- **Limits** (PostgreSQL-coordinated): 4 concurrent generations; tree depth/panels/turns 20/100/30. `Limits::from_env` rejects invalid values at startup. These bound load, not cost — spending caps belong at the provider.
- **Edge:** forwarded client-IP headers are not trusted; same-origin CSP; API responses are `no-store`; `RETENTION_DAYS=0` disables content deletion.
- **Shutdown** uses one `CancellationToken`; keep the container grace period above `SHUTDOWN_TIMEOUT_SECONDS` (15).
- **Usage accounting.** `model_usage` records every model attempt, outcome, tokens and an optional price snapshot (`MODEL_PRICING_JSON`, integer micro-USD) without prompts or keys. Missing usage stays _unknown_, never zero. Report: `cargo run -p tumble-api -- --usage-report --hours 24`.
- **Health:** `/api/health` (liveness), `/api/ready` (PostgreSQL, 2 s), `/api/monitoring` (passive dependency probes behind `MONITORING_TOKEN`, no billable calls). `tumble-ops monitor` polls it.
- **Latency:** `RUST_LOG=tumble=info,tumble_api::timing=debug,tumble_retrieval=debug` gives content-free stage timings; `sessionStorage.setItem('tumble:latency','1')` enables browser timings; `tests/browser/latency.spec.ts` plus `bun run latency:summary` produce p50/p95 per stage. A 100k-turn database raised admission preflight from 0.33 ms to 6.9 ms — under 1% of time to first text, so no counter table was added.
- **Secrets:** Gitleaks runs as a pre-commit hook (`bun run hooks:install`) and in CI over history.

## 10. Code map and checks

| Location                         | Responsibility                                                                                                                                                                   |
| -------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/web/src/features/`         | `workspace/` (panels, streams), `answers/` (renderer, concepts, citations), `sidebar/`, `landing/`, `roadmaps/`, `learning/`, `knowledge-bases/`                                 |
| `apps/web/src/shared/lib/api.ts` | Browser HTTP/SSE contracts                                                                                                                                                       |
| `apps/api/src/`                  | `lib.rs`/`main.rs` wiring; `*_routes.rs` handlers; `generation.rs` SSE orchestration; `db.rs` transactions; `prompt.rs`; `concepts.rs`; `learning.rs`; `search.rs`; `roadmap.rs` |
| `crates/provider`                | OpenRouter client, usage and pricing                                                                                                                                             |
| `crates/knowledge`               | KB policy, retrieval orchestration, evidence packing                                                                                                                             |
| `crates/retrieval`               | Turbopuffer and local-snapshot readers                                                                                                                                           |
| `crates/ingestion-*`, `tools/`   | Ingestion state, session, adapters and CLIs; operators                                                                                                                           |

Dependencies point inward: `api → knowledge → provider → telemetry`, `knowledge`/`production-ops → retrieval`.

```sh
bun run typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
bun run test          # Rust workspace + Vitest
bun run test:e2e      # Playwright against a real API and database
```

Database tests need a disposable PostgreSQL (`REQUIRE_DATABASE_TESTS=1` with `DATABASE_URL`); browser tests also need `E2E_DATABASE_CONFIRMED=1`. Never run mutation tests against production data. API tests pass the checked-in display catalog to `AppState::new` instead of reading `KB_CONFIG_PATH`. Paused features' test suites (Sketchboard, Summary) are excluded.
