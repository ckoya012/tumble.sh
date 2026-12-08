# PostgreSQL ingestion state

`tumble-ingestion-state` owns durable state for any configured knowledge base. It does not fetch sources, call models, publish vectors, read credentials, open connection pools, apply migrations, or run workers.

## Schema

Migration `0003_kb_ingestion_state.sql` creates empty tables without seeding targets or work:

| Table                       | Purpose                                                                                                           |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `kb_ingestion_targets`      | Immutable namespace/region/model/schema/acquisition/policy identity, monotonic admission count, worker generation |
| `kb_ingestion_documents`    | Source observations, desired/published revisions, permanent local replay block                                    |
| `kb_ingestion_checkpoints`  | Exact adapter-owned named native cursors                                                                          |
| `kb_ingestion_jobs`         | Generic fetch/construct/embed/publish/reconcile queues, outcomes, retries, attempt tokens                         |
| `kb_ingestion_cache`        | Target-scoped private source/article/adapter JSON, fetched time, optional expiry                                  |
| `kb_ingestion_embeddings`   | Immutable model-identified float32 vectors, stored little-endian                                                  |
| `kb_ingestion_chunks`       | Immutable document/chunk revisions, attributes, embedding references                                              |
| `kb_ingestion_publications` | Durable pending/uncertain/acknowledged publication intents                                                        |

Follow-up migrations:

- `0004_kb_publication_dispatch.sql`: Single-dispatch fence, marks pre-existing unresolved intents uncertain
- `0005_kb_discovery_candidates.sql`: Durable unadmitted source candidates
- `0007_remove_budgets.sql`: Targets no longer need a budget. `kb_ingestion_budgets` and `kb_ingestion_paid_requests` stay as unread history

## Worker protocol

1. **Register target**: Caller supplies validated `TargetDefinition`, `TargetKey`, `EmbeddingSpace`, `TimestampBasis`. Existing identity must match exactly, including document cap; a `budget_id` saved by older code is ignored

2. **Acquire lease**: 1–3,600 seconds. Expired leases cannot renew; replacement workers receive new random owner and higher generation

3. **Write safely**: Each write locks target row and checks owner/generation/expiry after lock acquisition and before commit. 5-second lock wait, 15-second statement timeout. No transaction spans external HTTP

4. **Discovery**: `commit_discovery_batch` compares expected native cursor, admits bounded eligible observations, queues deterministic fetch work, advances dates/cursors atomically. Ceiling/cursor/input failure rolls back entire batch

5. **Job execution**: Generic enqueue uses stable `(target, kind, work_key)` identities. Conflicting payloads, missing/blocked document followups, or stale completion tokens roll back. Claims have unique attempt tokens; retries observe delay

6. **Release**: Release lease on orderly stop; uncompleted jobs remain durable. `pause_target` persists review code and prevents reacquisition (no automatic resume)

### Bounds

- Discovery/job/cache batches: at most 1,000 items and 8MiB aggregate JSON
- Individual source/job inputs: 1MiB
- JSON cache entries: 4MiB
- Chunk revisions: 10,000 chunks / 16MiB serialized

## Cache and publication

**Caches**: Isolated by target generation. Batches reject nonfinite/zero vectors, wrong dimensions, duplicate inputs, conflicting already-cached values. Source/article cache refreshes cannot replace later observations with older ones.

**Staging**: Requires every fetch/frontier job for the document to have succeeded. `stage_document` requires expected desired revision (or idempotent same-revision retry). Chunk set cannot change after superseded.

**Publication**: `prepare_publication` returns durable intent with ordered valid cached chunks and deterministic row IDs, or `None` for already-published revision. Unresolved intent blocks staging different revision. `acknowledge_publication` requires complete remote write acknowledgement—storage never infers success from local vectors.

**Blocking**: `block_document` is local replay fence preventing staging/claiming/preparing—does not erase remote content. `block_document_work` also blocks the document's unfinished jobs with an `error_code`, so a run can skip one document's bad source data without leaving queued work; `requeue_blocked_documents` (audited, no active worker, current epoch) requeues those jobs and unblocks the documents. `release_rejected_publication` reopens a pending publication's dispatch fence after a definite remote refusal.

**Report**: `pipeline_report` returns `max_documents` (null when unlimited), `admitted_documents`, `paused`, `pause_code`, `blocked_jobs` by code, thread/job counts and both HN cursors. `unfinished_job_counts` is a cheap index-served count of queued fetch and construct jobs.

**Embedding batches**: `unrequested_embeddings` lists inputs of staged documents with no vector, no open request and no block; `record_embedding_batch` stores a submitted provider batch and one `kb_ingestion_embedding_requests` row per key; `save_batch_embeddings` stores only vectors that batch requested; `block_embedding_inputs` records refused inputs; `finish_embedding_batch` deletes the batch and its requests, so unreturned keys are requested again. `publishable_documents` lists staged documents whose desired revision has every vector and no unfinished fetch, and `missing_document_embeddings` counts one document's missing vectors. `embedding_backlog` counts staged documents, open batches and requested inputs.

**Housekeeping**: `prune_source_generation` deletes one finished generation's per-item source cache rows and succeeded child fetch jobs by prefix. `due_document_refreshes` takes both a refresh interval and a source-age window, so only recent documents are refreshed on a schedule. `due_candidate_payloads` returns due candidates with their payloads.

## Usage

```rust
let store = PgIngestionStore::new(pool);  // Performs no I/O

// Caller owns:
// - Target registration
// - Lease management
// - Job execution
// - Provider communication
// - Remote reconciliation
```

## Tests

Regression cases use real store and full application migration chain in unique disposable schemas:

```sh
INGESTION_TEST_DATABASE_URL=postgres://... REQUIRE_DATABASE_TESTS=1 \
  cargo test -p tumble-ingestion-state
```

Each test removes its own schema on success; failed cases may leave schema for diagnosis.

See [integration contract](../../tools/hn-collection/POSTGRES_INGESTION.md).
