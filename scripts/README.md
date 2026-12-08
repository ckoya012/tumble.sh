# Repository scripts

HN ingestion and monitoring use Rust. Run from repository root.

## HN commands

```sh
bun run hn:incremental -- --kb-config CONFIG --target-id TARGET  # new stories and updates (paid)
bun run hn:backfill -- --kb-config CONFIG --target-id TARGET     # history, newest to oldest (paid)
bun run hn:report -- --kb-config CONFIG --target-id TARGET       # read-only progress
bun run github:daily -- --kb-config CONFIG --target-id TARGET    # GitHub Trending READMEs (paid)
bun run ops:monitor                                              # API monitoring
```

Nothing here installs a schedule. Production runs these from the VM's crontab through `deploy/Justfile` (`just print-crontab`).

## Development

| Script                | Purpose                                |
| --------------------- | -------------------------------------- |
| `wait-for-api.mjs`    | Dev API readiness before Vite          |
| `e2e-server.mjs`      | Disposable-database API for Playwright |
| `export-roadmaps.mjs` | Generate roadmap catalog JSON          |

## Source exports

| Script                                 | Purpose                  |
| -------------------------------------- | ------------------------ |
| `hn-source-export/bigquery-export.sh`  | Raw BigQuery acquisition |
| `hn-source-export/bigquery-export.sql` | BigQuery query           |

These are acquisition-only. Raw exports are not valid `ingest` input.

## Security

Native Gitleaks scans via pre-commit. Install hooks:

```sh
brew install pre-commit gitleaks
bun run hooks:install
bun run secrets:staged    # Staged files
bun run secrets:history   # Git history
```

## Latency

```sh
bun run latency:summary --log INPUT --output OUTPUT
```

Rust offline stage/sample/p50/p95 JSON.
