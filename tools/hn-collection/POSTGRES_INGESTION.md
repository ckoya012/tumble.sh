# PostgreSQL ingestion contracts

`hn-collection incremental | backfill | report` and `ingest` use PostgreSQL-only state. No SQLite fallback exists.

## HN commands

```sh
cargo run -p hn-collection -- incremental --kb-config CONFIG --target-id hn-te3small-256-v1 --batch-size 1000
cargo run -p hn-collection -- backfill --kb-config CONFIG --target-id hn-te3small-256-v1 --batch-size 1000 --stop-at 2026-01-01T10:55:00Z
cargo run -p hn-collection -- report --kb-config CONFIG --target-id hn-te3small-256-v1
```

Required: `--kb-config`/`KB_CONFIG_PATH`, `--target-id` and `DATABASE_URL` (environment or `<root>/.env`); `incremental` and `backfill` also need the provider keys named in the configuration.

Old `--state`, `--budget-state`, `--source-state` flags fail before reading archives or environment.

## HN target identity

```json
{
  "entrypoint": "hn_firebase_v1",
  "acquisition": { "adapter": "hn_firebase", "options": { "min_score": 20 } },
  "publication": {
    "schema": "hn_threads_v1",
    "identity_field": "thread_id",
    "row_id_field": "source_row_id"
  }
}
```

## Target requirements

Targets are created only by `tumble-ops provision-target`, which registers the identity and, for HN, writes the `hn_postgres_handoff` marker naming the target and namespace. A dry run prints the identity; `--execute` writes it, is a no-op when repeated, and refuses an HN target that already has admitted work but no marker. The HN commands refuse a target without a matching marker and never create targets.

Preserve:

- Native cursors (`backfill_next` and `incremental_next`)
- Admitted IDs and cached content
- Publication acknowledgements

There is no document limit unless `policy.max_documents` is set. `max_documents` is part of the stored identity, so changing it needs a new target. Set spending limits at the model provider.

## Ingestion flow

1. **Register target**: Match existing immutable identity and columns without creating row
2. **Acquire lease**: Worker lease 1–3,600 seconds; expired leases cannot renew
3. **Discovery**: Save the next `--batch-size` window of item IDs as candidates, then compare the expected native cursor and advance it; admit bounded eligible observations and queue deterministic fetch work atomically. Steps 4–5 drain this window before the next one is discovered
4. **Fetch jobs**: Build complete nested-comment frontier; completing a fetch waits until all child followup batches persist
5. **Construction**: Wait for all source work, check graph identity/completeness, publish an already-staged revision whose vectors are ready, then stage the new revision
6. **Embed**: Reuse PostgreSQL vectors; missing text is submitted as OpenAI batches (`kb_ingestion_embedding_batches` and `kb_ingestion_embedding_requests`, migration `0008`), whose results a later step stores
7. **Publish**: When every chunk of the staged revision has a vector: fenced single-dispatch through Turbopuffer; PostgreSQL records acknowledgement only after confirmation
8. **Release**: Release lease on orderly stop; uncompleted jobs remain durable

### Key constraints

- Each write checks owner/generation/expiry after lock acquisition and before commit
- 5-second lock wait, 15-second statement timeout
- No transaction spans external HTTP
- Durable candidates precede native cursor movement
- Thread-data failures (deleted/below-score roots, empty or oversized threads, invalid comment graphs) block only that thread's document and jobs with a stable `error_code`; published rows are not deleted
- Dependency failures (PostgreSQL, Firebase, OpenAI, Turbopuffer 429/5xx) stop the run without pausing; a Turbopuffer 429/5xx reopens the dispatch fence so the next run resends the same idempotent replacement

## Recovery

Use `ingestion-admin` for:

- Target status and expired-owner pause
- Reviewed resume with expected epoch and evidence
- Explicit publication reconciliation
- `requeue-blocked [--code CODE]`: requeue threads blocked for their source data (needs `--expected-epoch`, `--evidence-ref`, `--execute`, `--acknowledge-review`; the target need not be paused)

Mutations require expected epoch, evidence, and confirmation. Active workers cannot be interrupted. Resume refuses:

- Unresolved target-owned publications
- Rejected inputs

Recovery does not resend writes.

## GitHub publication

The Rust GitHub operator publishes through the shared PostgreSQL/OpenAI Batch/Turbopuffer session. It opens only a pre-approved PostgreSQL target with schema `normalized_documents_v1`.

See [GitHub publication](../../docs/GITHUB_TRENDING.md).

## State library

`crates/ingestion-state` owns all durable contracts. See [ingestion state](../../crates/ingestion-state/README.md).
