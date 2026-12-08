# Tumble

[![CI](https://github.com/distributedlock/tumble.sh/actions/workflows/ci.yml/badge.svg)](https://github.com/distributedlock/tumble.sh/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](Cargo.toml)
[![Secrets: Gitleaks](https://img.shields.io/badge/secrets-gitleaks-blue.svg)](.gitleaks.toml)

[![Rust 2024](https://img.shields.io/badge/Rust-2024_edition-000000?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![100% safe Rust](https://img.shields.io/badge/unsafe-0_blocks-success?logo=rust&logoColor=white)](https://doc.rust-lang.org/nomicon/meet-safe-and-unsafe.html)
[![Clippy: deny warnings](https://img.shields.io/badge/clippy-deny_warnings-success?logo=rust&logoColor=white)](https://github.com/rust-lang/rust-clippy)
[![rustfmt](https://img.shields.io/badge/format-rustfmt-success?logo=rust&logoColor=white)](https://github.com/rust-lang/rustfmt)
[![Lint: oxlint](https://img.shields.io/badge/lint-oxlint-00c2a8)](https://oxc.rs/docs/guide/usage/linter)
[![Format: oxfmt](https://img.shields.io/badge/format-oxfmt-00c2a8)](https://oxc.rs/docs/guide/usage/formatter)

[![Axum](https://img.shields.io/badge/Axum-API-orange)](https://github.com/tokio-rs/axum)
[![Tokio](https://img.shields.io/badge/Tokio-async-orange)](https://tokio.rs)
[![SQLx](https://img.shields.io/badge/SQLx-queries-orange)](https://github.com/launchbadge/sqlx)
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-16%2B-4169E1?logo=postgresql&logoColor=white)](https://www.postgresql.org)
[![React 19](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev)
[![TypeScript](https://img.shields.io/badge/TypeScript-5.7-3178C6?logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![Vite](https://img.shields.io/badge/Vite-6-646CFF?logo=vite&logoColor=white)](https://vite.dev)
[![Bun](https://img.shields.io/badge/Bun-1.4.3%2B-000000?logo=bun&logoColor=white)](https://bun.sh)
[![Vitest](https://img.shields.io/badge/tested_with-Vitest-6E9F18?logo=vitest&logoColor=white)](https://vitest.dev)
[![Playwright](https://img.shields.io/badge/E2E-Playwright-2EAD33)](https://playwright.dev)
[![OpenRouter](https://img.shields.io/badge/LLM-OpenRouter-6566F1)](https://openrouter.ai)
[![Turbopuffer](https://img.shields.io/badge/search-Turbopuffer-111111)](https://turbopuffer.com)

Fall into something interesting.

Tumble is an AI-powered learning workspace for the curious. Ask a question, explore an answer, and branch into any concept that catches your attention. Every answer is a starting point.

## What it does

- Streams answers through OpenRouter Chat Completions
- Streams Markdown, math, code and Mermaid diagrams with Words (WebAssembly) and Pele
- Turns `[[marked concepts]]` into branch controls that work during streaming
- Keeps conversation paths visible as horizontal panels
- Saves explorations in PostgreSQL with anonymous capability-based access
- Supports optional knowledge bases (Hacker News, GitHub Trending READMEs)
- Serves the React frontend and API from one Rust executable

For architecture details see [How it works](docs/HOW_IT_WORKS.md).

## Stack

- **API:** Rust, Axum, Tokio, SQLx, PostgreSQL
- **Generation:** OpenRouter Chat Completions over SSE (`openai/gpt-oss-120b` on Cerebras by default)
- **Web:** React 19, TypeScript, Vite, `@pierre/words`, `@pierre/highlights`, Pele

## Run locally

Requirements: current Rust, Bun 1.4.3+, PostgreSQL 16+ (or Docker).

```sh
cp .env.example .env
# Add OPENROUTER_API_KEY to .env
docker compose up -d db
bun install
bun run dev
```

Open [http://localhost:5173](http://localhost:5173). Vite proxies `/api` to the Rust API.

```sh
bun run dev:api       # API only
bun run dev:web       # Vite only
bun run db:up         # start PostgreSQL
bun run db:down       # stop PostgreSQL
```

## Check and build

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
bun run typecheck
bun run test
bun run build
```

For E2E tests with Playwright, see the testing section in [How it works](docs/HOW_IT_WORKS.md#10-code-map-and-checks).

## Configuration

See [.env.example](.env.example) for all settings. Key variables:

| Variable              | Purpose                                                                          |
| --------------------- | -------------------------------------------------------------------------------- |
| `DATABASE_URL`        | PostgreSQL connection (required)                                                 |
| `OPENROUTER_API_KEY`  | OpenRouter key for answers and learning calls                                    |
| `OPENAI_API_KEY`, `OPENAI_EMBEDDING_MODEL` | Knowledge-base embeddings (ingestion through the OpenAI Batch API, questions synchronously) |
| `OPENROUTER_MODEL`    | Answer model (default `openai/gpt-oss-120b`)                                     |
| `OPENROUTER_PROVIDER` | Only provider allowed to answer (default `cerebras/fp16`; empty removes the pin) |
| `KB_CONFIG_PATH`      | Knowledge base configuration file                                                |
| `KB_SEARCH_BACKEND`   | `local_snapshot`, `turbopuffer`, or `disabled`                                   |

## API endpoints

- `POST /api/explorations` — Create exploration
- `GET /api/explorations/:id` — Get exploration
- `DELETE /api/explorations/:id` — Delete exploration
- `POST /api/explorations/:id/nodes` — Create branch
- `POST /api/explorations/:id/nodes/:node_id/turns` — Generate answer (SSE)
- `GET /api/health` / `GET /api/ready` — Health checks

Authorization uses `Bearer <write-token>`. Share tokens use `X-Share-Token` header.

## Repository structure

```
apps/api/           Rust API server
apps/web/           React frontend
crates/             Rust libraries (knowledge, retrieval, provider, etc.)
tools/hn-collection/ HN ingestion CLI
tools/github-collection/ GitHub Trending and star backfill ingestion CLI
tools/production-ops/ Target provisioning, monitoring and local snapshots
config/             Knowledge base definitions
tests/              Frontend and browser tests
```

## Knowledge bases

Optional sources supplement model knowledge. See:

- [How retrieval works](docs/HOW_IT_WORKS.md#4-retrieval)
- [Knowledge base configuration](docs/KNOWLEDGE_PLATFORM.md)
- [Local snapshot setup](docs/LOCAL_KB_SNAPSHOT.md)
- [HN ingestion](tools/hn-collection/README.md)
- [GitHub Trending](docs/GITHUB_TRENDING.md)

## Scheduled ingestion (production)

Ingestion runs from root's crontab on the Hetzner VM, never from a deploy. Each job runs one recipe from `deploy/Justfile` in the `tumble-ingestion` image at the deployed tag (`/opt/tumble/.deploy-tag`). Every recipe takes a host lock, so a run that starts while the previous one is still going skips instead of colliding. The commands below run from your laptop with `TUMBLE_HOST` set (for example `export TUMBLE_HOST=root@<server-ip>`); `just remote <recipe>` runs a server recipe over SSH.

| Job | Schedule (UTC) | Recipe | What it does | Log on the VM |
| --- | --- | --- | --- | --- |
| GitHub Trending | `20 6 * * *` (daily, 06:20) | `just github-trending` | Fetches the Trending page and new or changed READMEs, embeds them synchronously (`TRENDING_EMBEDDINGS`, default `sync`) and publishes them in the same run | `/var/log/tumble/github-trending.log` |
| GitHub star backfill | hourly at :15 except 05:15 and 06:15, while history is incomplete | `just github-backfill --max-repos N --min-stars N` | Searches repositories by creation-date window, fetches READMEs, submits one OpenAI batch, waits up to 30 minutes and publishes; the next run collects anything still open | `/var/log/tumble/github-backfill.log` |
| Hacker News | `5 * * * *` (hourly at :05) | `just hn-incremental` | `hn-collection incremental` until caught up: new stories and updated threads are embedded synchronously (`HN_EMBEDDINGS`, default `sync`) and published in the same run, and finished batches from earlier runs are collected | `/var/log/tumble/hn-hourly.log` |
| Hacker News with history | `HN_CRON` (default `5 * * * *`), instead of the line above | `just hn-hourly` | The incremental step above, then a `backfill` slice (OpenAI batches) that stops `HN_SLOT_MINUTES` (default 50) after the run started | `/var/log/tumble/hn-hourly.log` |

### Install

```sh
# Print the exact lines (PATH plus both jobs) and install the ones you want
just remote print-crontab
ssh "$TUMBLE_HOST" crontab -e          # paste, save
ssh "$TUMBLE_HOST" crontab -l          # confirm

# Or append a single job without an editor, for example GitHub only:
ssh "$TUMBLE_HOST" '( crontab -l 2>/dev/null; echo "PATH=/usr/local/bin:/usr/bin:/bin"; echo "20 6 * * * cd /opt/tumble && just github-trending >> /var/log/tumble/github-trending.log 2>&1" ) | crontab -'

# Weekly log rotation, keeping 4 weeks
scp deploy/logrotate-tumble "$TUMBLE_HOST":/etc/logrotate.d/tumble
```

Keep the `PATH=/usr/local/bin:/usr/bin:/bin` line: cron's default `PATH` does not include `/usr/local/bin`, where `aws` lives, and every run logs in to ECR. To test a job in cron's bare environment without paid work:

```sh
ssh "$TUMBLE_HOST" 'env -i HOME=/root PATH=/usr/local/bin:/usr/bin:/bin sh -c "cd /opt/tumble && just github-trending --discover-only"'
ssh "$TUMBLE_HOST" 'env -i HOME=/root PATH=/usr/local/bin:/usr/bin:/bin sh -c "cd /opt/tumble && just hn-incremental --dry-run"'
```

### Check that runs are working

```sh
ssh "$TUMBLE_HOST" crontab -l                                   # which jobs are installed
ssh "$TUMBLE_HOST" tail -30 /var/log/tumble/github-trending.log  # last GitHub run
ssh "$TUMBLE_HOST" tail -30 /var/log/tumble/hn-hourly.log        # last HN runs
just remote hn-report                                            # HN target state (read-only)
just remote github-report                                        # GitHub target state (read-only)
just status                                                      # deployed tag and containers
ssh "$TUMBLE_HOST" df -h /                                       # disk; the HN backfill grows PostgreSQL
```

A healthy report shows:

| Field | Healthy |
| --- | --- |
| `paused` | `false` |
| `lease_active` | `false` between runs (`true` only while a run is going) |
| `threads.searchable` | grows over time (threads with any version in Turbopuffer) |
| `threads.ready` | built threads waiting for vectors; falls after the next run once their batch finishes |
| `embedding_batches.open` | batches at OpenAI; each finishes within 24 hours (usually minutes) and is collected by the next run. Status: platform.openai.com/batches |
| `embedding_batches.refused_inputs`, `blocked_jobs` | `0` / `{}`; anything else needs a look (see below) |
| `incremental_next` (HN) | increases every run |
| `backfill_next` (HN) | decreases while the backfill runs; `0` when history is complete |

`report` only reads PostgreSQL. Vectors are collected and threads published only by an ingestion run, so after a batch finishes the numbers change at the next scheduled run.

### When something is wrong

| Symptom | Meaning and fix |
| --- | --- |
| `"paused": true` | An integrity problem stopped the target for review. Check `pause_code` and the log, then resume with `hn-collection ingestion-admin … resume` (see `tools/hn-collection/POSTGRES_INGESTION.md`) |
| Log says `previous run still active, skipping` | The last run took longer than the interval. Harmless once in a while; if constant, lengthen `HN_CRON`/`HN_SLOT_MINUTES` |
| `LeaseBusy` | Another run holds the target. A run that was killed (for example out of memory) holds it for up to an hour |
| `Http(401)` / `Http(429)` from OpenAI | Bad key, or no credit / quota. The run stops without pausing; fix the key or add credit and the next run continues |
| `embedding_batches.open` stays above 0 for a day | Check the batch at platform.openai.com/batches; a failed batch is resubmitted automatically |
| `blocked_jobs` not empty | Threads skipped for bad source data. Retry with `hn-collection ingestion-admin … requeue-blocked` |
| Disk above about 70% | Resize the VM or attach a Hetzner volume, or pause the HN backfill |

To pause a job, comment out its line with `crontab -e`. A run in progress can be stopped with `docker stop -t 900 <container>` (find it with `docker ps`); it finishes its current step and releases the target. More detail: [Production deployment in HOW_IT_WORKS](docs/HOW_IT_WORKS.md#production-deployment).
