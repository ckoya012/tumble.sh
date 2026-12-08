# Production operators (Rust)

`tumble-ops` is a standalone Rust executable for ingestion target provisioning, local snapshot updates, configuration validation and sanitized API monitoring. It does not serve application requests or install schedules.

```sh
cargo build --release -p tumble-ops
./target/release/tumble-ops --help
```

## Configuration

- `--root /path/to/repository`: Configuration/catalog/state root (default: current directory)
- `--kb-config` or `KB_CONFIG_PATH`: Runtime platform configuration file

Deploy configuration/catalog files alongside the executable. No build-machine paths are compiled into defaults.

## Commands

### Provision an ingestion target

```sh
# Dry run: print the identity (KB, target, region, namespace, schema, embedding, handoff marker)
./target/release/tumble-ops --kb-config CONFIG provision-target --kb hacker_news --target-id hn-te3small-256-v1

# Register it in PostgreSQL (DATABASE_URL from the environment or <root>/.env)
./target/release/tumble-ops --kb-config CONFIG provision-target --kb hacker_news --target-id hn-te3small-256-v1 --execute
```

- The identity comes from the configuration and the adapter's profile (`hn_firebase_v1` with the flat `hn_threads_v1` layout, or `supplied_chunks_v1` with `normalized_documents_v1`), so it matches what `hn-collection` and `github-collection` open.
- HN targets also get the `hn_postgres_handoff` marker that `hn-collection` requires.
- Repeating `--execute` is a no-op. It fails if the target ID exists with a different identity or another target owns the namespace, and refuses an HN target that already has admitted work but no marker.
- No cursor is created; the first `incremental` or `backfill` run sets both.

### GitHub collection

GitHub Trending collection and the star backfill are in the separate `github-collection` executable. See [GitHub publication](../../docs/GITHUB_TRENDING.md).

### Monitoring

```sh
./target/release/tumble-ops monitor \
  --directory tmp/monitoring \
  --watchdog-directory tmp/hn-qwen-nebius/watchdog
```

Required: `MONITORING_TOKEN` (32–512 non-whitespace characters) for `MONITORING_API_URL` (default `http://127.0.0.1:3001/api/monitoring`).

Optional: `MONITORING_ALERT_WEBHOOK`, `MONITORING_DIR`, `HN_WATCHDOG_DIR` (a legacy status directory; the watchdog that wrote it has been removed, so leave it unset).

Behavior:

- Accepts HTTP 200/503 and copies only validated status/dependency codes/timings
- Does not copy source text, arbitrary fields, paths, or raw errors
- Two matching observations confirm an alert
- Delivered alerts repeat after 6 hours or changed signature
- Recovery emitted once after successful delivery
- Failed webhook delivery remains retryable
- Webhooks require HTTPS except for loopback; no redirects/proxy/embedded credentials

Pilot checks (with `--watchdog-directory`):

- Missing/invalid state
- Stale active supervision (default 300 seconds)
- Halted/stopped supervision
- Completion with failures

Without watchdog selection, ingestion is explicitly `not_configured`.

### Local snapshot update

```sh
./target/release/tumble-ops --db-update \
  --kb-config PRIVATE_CONFIG --confirm-local-db
```

Exports enabled Turbopuffer namespaces to atomic local PostgreSQL/pgvector generations. Requires:

- `LOCAL_KB_DATABASE_URL` (loopback only)
- Dedicated `TURBOPUFFER_READ_API_KEY`

No ingestion/SQLite cache, embedding call, remote write, application migration, or service launch. Reads may incur Turbopuffer charges.

See [local snapshot workflow](../../docs/LOCAL_KB_SNAPSHOT.md).

### Latency summary

```sh
cargo run -p tumble-ops -- latency-summary --log INPUT --output OUTPUT
```

Offline stage/sample/p50/p95 JSON using nearest-rank percentiles:

- Strips ANSI colors
- Ignores malformed/negative/nonfinite timings
- Rejects input/output aliases
- Atomic publish with mode-0600
- No database/provider/key needed

Defaults: `--log tmp/conversation-latency/api-stages.log`, `--output tmp/conversation-latency/api-summary.json`.

### Config validation

```sh
./target/release/tumble-ops --kb-config config/knowledge-platform.example.json validate-config
```

Offline validation; prints only source ID, name, description, enabled state. No provider/database connection.

## Shortcuts

```sh
bun run ops:monitor
bun run db:update --kb-config CONFIG --confirm-local-db
bun run latency:summary --log INPUT --output OUTPUT
```

## Deployment notes

Before deployment:

- Obtain approval for tests and live operation
- Rebuild the `hn-collection`, `github-collection` and `tumble-ops` binaries (the `tumble-ingestion` image)
- Inspect existing processes and `crontab -l`
- Coordinate stopping old writers/managed `TUMBLE_OPERATIONS` entries

Code removal does not stop running processes or update copied binaries. Do not run old SQLite writers alongside PostgreSQL ingestion. Rollback requires publication reconciliation.
