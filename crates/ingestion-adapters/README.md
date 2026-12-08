# Ingestion provider adapters

`OpenAiBatches`, `OpenAiEmbeddings` and `TurbopufferClient` are shared source-neutral boundaries for embedding and publication. They do not acquire sources, load configuration/credentials, create database pools, initialize targets, or run workers.

## OpenAI embedding clients

### `OpenAiBatches` (ingestion)

- `submit` uploads one JSONL file to `/v1/files` (`purpose=batch`) with one `/v1/embeddings` request per input (`custom_id` = the caller's key, the configured `model` and `dimensions`, `encoding_format: float`), then creates a 24-hour batch. At most 50,000 inputs and 200 MB per file
- `state` maps the batch status: validating, in progress, finalizing or cancelling → `Pending`; completed, expired or cancelled → `Finished` with the output and error file IDs; failed → `Failed` with OpenAI's error code
- `results` streams a result file line by line (at most 4 MiB per line). Each line becomes a vector (model and dimensions checked, finite and nonzero), `Refused` (HTTP 4xx other than 408/429) or `Retry`
- Upload, status and download retry transport failures, 408, 429 and 5xx with backoff; creation is not retried after a transport failure, because the batch may already exist

### `OpenAiEmbeddings` (questions)

- One synchronous `/v1/embeddings` call with the same model and dimensions, used by the app to embed a question
- Validates response indices, dimensions, model and finite nonzero vectors

### Both

- Fixed authenticated HTTPS client with no redirects/inherited proxy; HTTP errors keep their status, and 401/403/429 messages say what to check
- No spending checks: set limits on the OpenAI project or key
- Errors redact raw provider bodies, source text, credentials and endpoint details

## Turbopuffer publication client

### Write operations

- Fixed-region v2 client
- Complete normalized revisions use flat `upsert_rows` and atomic `delete_by_filter` for obsolete revisions of same source/target/document
- Structured private metadata stored as `metadata_json` string

### Layout support

- Default: `normalized_documents_v1`
- Explicit `PublicationLayout::Flat`: Registered schema, numeric document identity field, stable source row-ID field
- HN uses `hn_threads_v1`/`thread_id`/`source_row_id`
- Codec preserves existing row IDs/top-level attributes, rejects conflicting/nested attributes
- Complete flat documents replace atomically; no namespace adoption/verification automatic

### Publication safety

- Validates local lease/destination/current revision
- Durably fences one HTTP dispatch with migration 0004 before sending
- No automatic write retry
- Acknowledgement rejects incomplete writes, undersized affected counts, mismatched upsert counts
- Unknown writes remain unresolved including across takeover—operator must reconcile before resend/new revision

### Read operations

- Read-only `query`/`verify_namespace` APIs available to explicit callers
- Neither invoked during integration changes

### Removed

- Old untracked raw-delete method removed
- Takedown workflows require separately designed durable deletion/reconciliation contract

## Usage

Connected to `hn-collection ingest` (alias `postgres-ingest`) and the PostgreSQL-only HN `incremental`/`backfill` commands. `github-collection` calls the shared session library directly. A Turbopuffer HTTP 429/5xx returns `PublicationError::Rejected` and reopens the dispatch fence so the same idempotent replacement can be sent again; any other failure marks the publication uncertain.

See [POSTGRES_INGESTION.md](../../tools/hn-collection/POSTGRES_INGESTION.md) for input/operation contracts.
