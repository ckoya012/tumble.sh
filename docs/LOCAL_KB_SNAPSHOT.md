# Local knowledge base snapshots

`--db-update` exports actual **Turbopuffer namespace rows, attributes and vectors** into an isolated local PostgreSQL/pgvector snapshot. It never reads ingestion caches or SQLite, never generates embeddings, and never writes to Turbopuffer. Turbopuffer metadata/export reads can incur query charges.

## Prerequisites

1. **Existing private KB runtime config**: Each enabled KB selects one namespace/region and configured embedding dimensions. Disabled KBs are not exported.

2. **Dedicated `TURBOPUFFER_READ_API_KEY`** with read access to those namespaces. The updater deliberately does not fall back to ingestion/write credentials.

3. **Existing local PostgreSQL** with pgvector extension available. The updater creates the extension and its own `local_kb` schema transactionally. It never applies app migrations, restores chat dumps, or modifies ingestion state.

4. **`LOCAL_KB_DATABASE_URL`** pointing explicitly at localhost/127.0.0.1/IPv6 loopback. Remote hosts and URL query/fragment options are refused.

## Optional local service

```sh
docker compose -f compose.local-kb.yaml up -d local-kb
```

Uses PostgreSQL 17 with pgvector, port 5433, separate named volume. Development defaults: user/password/database `local_kb`.

Store configuration in root `.env` or inherited environment:

```dotenv
LOCAL_KB_DATABASE_URL=postgres://local_kb:local_kb@127.0.0.1:5433/local_kb
TURBOPUFFER_READ_API_KEY=YOUR_READ_ONLY_KEY
KB_CONFIG_PATH=/absolute/private/knowledge-platform.json
```

## Update command

```sh
cargo run -p tumble-ops -- --db-update \
  --kb-config /absolute/private/knowledge-platform.json --confirm-local-db

# Or via Bun:
bun run db:update --kb-config /path/config.json --confirm-local-db
```

Without `--confirm-local-db`, refuses before database/network work. No other operator subcommand can be combined with `--db-update`. Operations are serialized with a local advisory transaction lock.

## What happens

1. **Read metadata** through Turbopuffer v1 API. Require schema and namespace creation/data-write/schema-update timestamps.

2. **Export rows** using v2 query API: 256 rows/page, ID-ascending `id > last_id`, strong consistency, all attributes and float vectors. Responses bounded to 64 MiB. Invalid/repeated/out-of-order IDs and invalid vector geometry fail the update.

3. **Preserve data**: Original typed IDs and all raw source attributes. Computed query `$dist` is not source data. Vectors stored separately in pgvector. Non-vector metadata records retained.

4. **Build indexes**: Cosine HNSW per staging table, then analyze. Current support bounded to 2,000 dimensions; existing vectors are 256-dimensional.

5. **Verify continuity**: Recheck source metadata after export and after all indexes built. Any detected source write/schema change aborts.

6. **Commit atomically**: All enabled source local active-generation pointers in one PostgreSQL transaction. Errors/cancellation before commit roll back staging, leaving previous snapshot intact.

Old successful generations remain stored. The command does not drop tables or prune data.

## Local schema

| Table                  | Purpose                                                                            |
| ---------------------- | ---------------------------------------------------------------------------------- |
| `local_kb.snapshots`   | Manifest records with source identity and capture time                             |
| `local_kb.active`      | Active per-KB generation pointer                                                   |
| `local_kb.<generated>` | Per-namespace/generation tables: `row_key`, `attributes` JSONB, `embedding` vector |

Generated table names are internal, not source-controlled SQL.

## Application search (local mode)

```dotenv
KB_SEARCH_BACKEND=local_snapshot
KB_CONFIG_PATH=/absolute/private/knowledge-platform.json
LOCAL_KB_DATABASE_URL=postgres://local_kb:local_kb@127.0.0.1:5433/local_kb
```

Config selects the OpenAI credential, embedding model (literally or through `model_env`) and dimensions. No registration or budget is needed; set spending limits on the OpenAI project or key.

- Each query validates snapshot identity before it calls OpenAI.
- Question vectors are cached in memory; a failed or cancelled call is not cached.
- Each failure maps to one `RetrievalFailure` kind with its own browser message; the API log line `Knowledge-base retrieval failed` keeps the detail.

## Production Turbopuffer search

Same application and runtime config; select index by environment:

| Setting                    | Local development | Production    |
| -------------------------- | ----------------- | ------------- |
| `KB_SEARCH_BACKEND`        | `local_snapshot`  | `turbopuffer` |
| `LOCAL_KB_DATABASE_URL`    | Required          | Not read      |
| `TURBOPUFFER_READ_API_KEY` | Only for updater  | Required      |

The hosted client uses:

- Fixed regional HTTPS only
- v1 namespace metadata for cosine dimension/layout validation
- v2 strong-consistency ANN queries
- 45-second metadata check coalescing/caching
- HN flat rows filtered by schema/model/provider/precision/kind
- Normalized rows scoped to configured source ID
- Vector-excluding projections
- HTTP/body bounds and redirect rejection

Search/metadata reads can incur Turbopuffer fees; no namespace writes occur during retrieval.

## Not implemented

- Hybrid keyword ranking
- Neighboring-chunk expansion
- Reranking (removed)

Passive `knowledge_search` monitoring checks only the selected index, never generates embeddings.
