# GitHub Trending README publication

The Rust `github-collection trending` command collects public daily/all-language Trending READMEs and publishes through **PostgreSQL, the OpenAI Batch API and Turbopuffer**.

Only README API content is ingested—no code trees, linked documentation, badges or repository HTML. README claims are source-provided, not verification of project behavior.

## Prerequisites

Before running (no live activation performed by default):

1. **Private runtime KB config** selected by `--kb-config` or `KB_CONFIG_PATH`
   - Selected KB (default `github_trending`, overridable with `--kb`) must be enabled
   - Must use acquisition adapter `github_trending`
   - Must declare `collected_at` timestamps
   - `config/knowledge-platform.example.json` deliberately keeps GitHub disabled; `config/knowledge-platform.production.json` enables it

2. **Existing approved PostgreSQL target**, created with `tumble-ops provision-target --kb github_trending --target-id ID --execute`
   - Target identity must match namespace, region, model/provider/precision/dimensions
   - Must use `normalized_documents_v1` schema
   - Source: `{"entrypoint":"supplied_chunks_v1","acquisition":{"adapter":"github_trending","options":{"max_repositories":100}}}`
   - The command does not create targets

3. **Credentials**
   - `DATABASE_URL` plus credentials named in config's OpenAI/Turbopuffer `api_key_env` fields, and the embedding model variable (`OPENAI_EMBEDDING_MODEL`)
   - Allowlisted inherited environment values override `.env` entries

4. **Explicit execution**
   - `--execute` flag for publication

## Commands

```sh
cargo build --release -p github-collection

# GitHub requests/private local checkpoints only; no PostgreSQL/provider calls
./target/release/github-collection trending --kb-config APPROVED_CONFIG \
  --target-id github-te3small-256-v1 --discover-only

# Pending-file publication only; no GitHub requests
./target/release/github-collection trending --kb-config APPROVED_CONFIG \
  --target-id github-te3small-256-v1 --publish-only --execute

# Discovery followed by publication (the daily production run)
./target/release/github-collection trending --kb-config APPROVED_CONFIG \
  --target-id github-te3small-256-v1 --max-repos 100 --execute
```

Via Bun: `bun run github:daily -- --kb-config APPROVED_CONFIG --target-id TARGET` (adds `--execute`).

Set spending limits on the OpenAI project or key; the command has none.

### Star backfill

`github-collection backfill` indexes public repositories above a star threshold (default 600) through the GitHub Search API and publishes their READMEs into an **existing** target. Pass the trending target so backfilled READMEs are searched together with trending ones:

```sh
./target/release/github-collection backfill --kb-config APPROVED_CONFIG \
  --target-id github-te3small-256-v1 --max-repos 100 [--from-date 2024] [--to-date 2024-06] [--min-stars 600] [--dry-run]
```

- Each search is `stars:>=N created:START..END is:public` over a creation-date window, starting with one window for the whole date range. GitHub returns at most 1,000 results per search, so a window that matches more is split in half by date (its first page is kept) until each window fits, then paged through. Quiet years stay one search and busy weeks are split; all repositories with 1,000+ stars (about 67,000) take roughly 750 searches, about 30 minutes at GitHub's search limit. A single day with more than 1,000 matches cannot be split further; the first 1,000 are read and a warning is logged. Rate limits come from GitHub's `X-RateLimit-*` and `Retry-After` headers.
- `tmp/github-backfill/checkpoint.json` stores the date windows still to search and the page within the current one, the set of repositories already seen, and the `pending` repositories discovered but not yet published. Pending repositories are processed first on the next run, so a failed fetch or an interrupted run loses nothing. Missing READMEs and private repositories are dropped; rate limits and 401/403 stop the run with the rest still pending, and so do 25 other failed fetches in a row (a shared cause such as an outage or a bug), so a broken run cannot spend the API quota retrying every repository. Backfilled READMEs record no Trending rank (`trending_rank: null`); the rank is a source observation, so a repository found by both gets the same document and revision.
- Changing dates or `--min-stars` restarts the search but keeps the seen and pending sets. A checkpoint from the earlier day-by-day search (version 1) is upgraded the same way.
- `--dry-run` only searches and prints the repositories it would process. It writes no checkpoint and needs only `GITHUB_TOKEN`.
- Fetching makes one API call per repository (the README), about 75 a minute, which keeps a run near 4,500 of the token's 5,000 calls an hour. Privacy rests on the `is:public` search and on `GITHUB_TOKEN` being a fine-grained token limited to public repositories, so a private README answers 404 and is dropped; the backfill makes no separate repository-details call (the Trending collector still does, because its names come from a scraped page). Missing, empty and over-1 MiB READMEs are dropped for good. Progress is saved every 25 repositories and before the batch wait, so a crash re-fetches at most 25, which are recognized as unchanged.
- It uses its own `github_backfill` cursor, so it can share the trending target; the target lease keeps it from running at the same time as `trending`. A repository published by both gets one document (lowercase owner/repository); the later run's revision replaces the earlier one.

## How it works

### Discovery

1. Keep private snapshot rankings, conditional ETag caches and source JSONL batches under lifetime workflow lock
2. GitHub tokens attached only to fixed API endpoints, never embedded in README data
3. Requests disable redirects/proxies; authenticated reads verify repository visibility
4. `--max-repos` defaults to 25, cannot exceed adapter's configured limit
5. At most 100 pending fetch attempts per invocation; backlog bounded to 1,000 repositories

### Validation

1. Revalidate cached README provenance and actual Git blob hashes
2. Decode only bounded UTF-8 content (1 MiB), reject NUL/invalid identity/date data
3. Split Markdown into chunks of at most 1,024 `cl100k_base` tokens with a 128-token overlap, on heading, paragraph, sentence and word boundaries
4. Every chunk starts with the repository name (its length is the `body_offset` attribute); no text silently dropped

### Identity

- Stable document keys use lowercase owner/repository
- Revision hashes include exact chunk text and stable metadata, not current rank/check times
- First-seen collection dates remain stable; no publication date is invented
- Latest rank/time observations stay in source caches, not rewriting immutable vectors

### Publication

1. Open only the approved PostgreSQL target and acquire fenced lease
2. Persist validated source cache, completion and native `github_readmes` checkpoint
3. Stage immutable chunks before provider dispatch; a README whose vectors are all cached is published at once
4. Reuse full-model-identity PostgreSQL embeddings
5. Missing text is embedded according to `--embeddings`: `batch` (the default, and the star backfill's mode) submits OpenAI batches, waits up to 30 minutes for them and publishes what is complete, leaving the rest to the next run; `sync` (used by the `github-trending` recipe, `TRENDING_EMBEDDINGS`) embeds through the synchronous endpoint, paced to `OPENAI_SYNC_TOKENS_PER_MINUTE`, and publishes in the same run
6. Publish through shared Turbopuffer single-dispatch client
7. Archive a pending file once every record in it is staged

**Two-hour deadline** retains the current batch and releases the lease without pausing the target; the next run continues.

## State directory

Default: `tmp/github-postgres/` (overridable with `--directory` or `GITHUB_TRENDING_DIR`)

| Path                 | Purpose                                        |
| -------------------- | ---------------------------------------------- |
| `identity.json`      | Backend/target/namespace/model/policy identity |
| `workflow.lock`      | Lifetime workflow lock                         |
| `snapshots/`         | Private snapshot rankings                      |
| `readmes/`           | Conditional ETag caches                        |
| `fetch-pending.json` | Pending fetch attempts                         |
| `cache-pending.json` | Pending cache updates                          |
| `pending/`           | Source JSONL batches awaiting publication      |
| `published/`         | Successfully published batches                 |

Directory identity pins backend, target, namespace/model, document cap and acquisition policy. **Existing Qdrant directory identities fail closed**—do not delete `identity.json` to force adoption.

Files/directories use private permissions (600/700).

## Recovery

Use `hn-collection ingestion-admin --profile supplied` with same config/KB/target:

- Target status and expired-owner pause
- Reviewed resume with expected epoch
- Explicit charge/publication reconciliation

Known charges with lost vectors need separately approved data recovery. Unknown publication dispatches cannot simply be retried.

## Application retrieval

Application search independently selects `KB_SEARCH_BACKEND=local_snapshot` or `turbopuffer`. Merely publishing/enabling ingestion does not activate retrieval.

The checked-in `config/knowledge-bases.json` keeps `github_trending` disabled until explicitly enabled after ingestion.
