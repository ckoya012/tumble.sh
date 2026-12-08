# Knowledge platform configuration

Runtime configuration for knowledge base ingestion and retrieval.

## Configuration file

Use `config/knowledge-platform.example.json` as a format reference—not authorization to start ingestion. Copy it to a private operational file and set via `KB_CONFIG_PATH`. `config/knowledge-platform.production.json` is the production template: namespaces `hn-te3small-256-v1` and `github-te3small-256-v1`, HN `min_score` 50, all 100 Trending repositories, and no document limit. On the VM it is copied to `/opt/tumble/ingestion/config/knowledge-platform.json`.

The file is loaded once at API startup; changes require restart (no hot reload). Invalid files stop startup before PostgreSQL connections, with redacted errors and no fallback.

Validate offline without connecting to any provider/database:

```sh
cargo run -p tumble-ops -- --kb-config config/knowledge-platform.example.json validate-config
```

The operator also reads `KB_CONFIG_PATH` from `.env` and inherited environment (environment overrides `.env`); explicit `--kb-config` takes precedence.

## File structure (version 1)

```json
{
  "version": 1,
  "services": {
    "turbopuffer": { "region": "gcp-us-central1", "api_key_env": "TURBOPUFFER_API_KEY" },
    "openai": { "api_key_env": "OPENAI_API_KEY" }
  },
  "knowledge_bases": [
    {
      "id": "hacker_news",
      "name": "Hacker News",
      "description": "Stories and discussions from Hacker News",
      "enabled": true,
      "namespace": "hn-te3small-256-v1",
      "embedding": {
        "model_env": "OPENAI_EMBEDDING_MODEL",
        "dimensions": 256
      },
      "ingestion": {
        "adapter": "hn_firebase",
        "options": { "min_score": 2 }
      },
      "discovery": {
        "timestamp": "source_created_at",
        "rank": "source_score"
      },
      "policy": {
        "max_documents": 10000
      }
    }
  ]
}
```

### Field details

| Field                                     | Constraints                                                                                                                                                                                                                       |
| ----------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `id`                                      | Stable identifier, unique across KBs                                                                                                                                                                                              |
| `namespace`                               | Unique per region                                                                                                                                                                                                                 |
| `embedding.model` / `embedding.model_env` | Exactly one: the OpenAI model name, or the name of the variable that holds it (for example `OPENAI_EMBEDDING_MODEL=text-embedding-3-small`). An unset variable fails loading. Provider and precision are fixed (`openai`, `fp32`) |
| `embedding.dimensions`                    | 1–3,072; sent as OpenAI's `dimensions` parameter (256 in production)                                                                                                                                                              |
| `services.openai.api_key_env`             | Variable holding the OpenAI key, for ingestion batches and question embeddings                                                                                                                                                    |
| `discovery.timestamp`                     | `source_created_at`, `published_at`, or `collected_at`                                                                                                                                                                            |
| `discovery.rank`                          | Above plus `source_score`                                                                                                                                                                                                         |
| `policy.max_documents`                    | Optional lifetime admission limit (≥ 1); omit `policy` or the field for no limit. It is part of the stored target identity, so changing it needs a new target                                                                     |

Unknown fields/adapters, duplicate IDs/namespaces, invalid identifiers, malformed values, and files >1MiB are rejected—including in disabled entries.

Credential settings contain environment-variable **names**, not secret values. Operational types are not serializable/debug-printable.

### Adapters

| Adapter           | Purpose             | Options                    |
| ----------------- | ------------------- | -------------------------- |
| `hn_firebase`     | HN stories/comments | `min_score`                |
| `github_trending` | Daily READMEs       | `max_repositories` (1–100) |
| `jsonl`           | Supplied documents  | `path`                     |

IDs are independent of adapter names—another KB can use `jsonl` without changing source lookup.

## Search backend

Separate from ingestion configuration:

| Backend          | Required settings                                          |
| ---------------- | ---------------------------------------------------------- |
| `local_snapshot` | `LOCAL_KB_DATABASE_URL`, OpenAI key and embedding model    |
| `turbopuffer`    | `TURBOPUFFER_READ_API_KEY`, OpenAI key and embedding model |
| `disabled`       | None—no retrieval clients created                          |

`KB_SEARCH_BACKEND=disabled` explicitly selects no retrieval. Missing/unknown modes fail closed without backend fallback.

## Browser catalog

`GET /api/knowledge-bases` returns only:

- ID, display name, description
- Availability and safe unavailable reason

Namespaces, models, adapters, credential references and policies remain private. Availability is not a remote health/quality probe.

## PostgreSQL schema

Additive migrations in `apps/api/migrations/`:

| Migration                                  | Purpose                                                                                               |
| ------------------------------------------ | ----------------------------------------------------------------------------------------------------- |
| `0002_kb_ingestion_progress.sql`           | Per-KB/target observed source bounds, timestamp basis, resume cursor                                  |
| `0003_kb_ingestion_state.sql`              | Generic target/lease, queue/checkpoint, revision/cache/publication tables (and retired budget tables) |
| `0004_kb_publication_dispatch.sql`         | Durable single-dispatch fence                                                                         |
| `0005_kb_discovery_candidates.sql`         | Unadmitted source candidate storage                                                                   |
| `0006_kb_handoff_recovery.sql`             | Handoff imports, recovery audit, embedding blocks                                                     |
| `0007_remove_budgets.sql`                  | Targets no longer need a budget                                                                       |
| `0008_kb_embedding_batches.sql`            | OpenAI Batch API batches, their requests and refused inputs                                           |
| `0009_kb_article_cache_without_expiry.sql` | Fetched articles no longer expire, so a failed refetch keeps the last good copy                       |

Applied automatically on API startup. No rows are seeded—writers must first be stopped and state reconciled.

## Ingestion state library

`crates/ingestion-state` (`PgIngestionStore`) provides:

- Expiring owner/generation leases with post-lock checks
- Atomic discovery admission with native cursor advancement
- Generic stage queues with retry timing and claim tokens
- Private source/article caches with fetched-time ordering
- Immutable chunk revisions and embedding caches
- Publication intents with pending/uncertain/acknowledged states

Spending limits are set at the model provider. A `policy.budget_id` in an older config is accepted and ignored.

See [ingestion state contracts](../crates/ingestion-state/README.md).
