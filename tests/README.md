# Tests

Run from repository root. Test execution requires explicit authorization per `.agent/PLANS.md`.

## Directories

| Directory                               | Contents                               |
| --------------------------------------- | -------------------------------------- |
| `web/app`, `web/features`, `web/shared` | Vitest/jsdom frontend tests            |
| `web/support`                           | Browser shims and fixture helpers      |
| `browser`                               | Playwright E2E tests                   |
| `python/fixtures`                       | HTML fixture for Rust extraction tests |

Rust tests live in each package's `src/tests/`.

## Commands

```sh
bun run test                                    # Rust + frontend
bun run --cwd apps/web test                     # Frontend only
bun run --cwd apps/web test tests/web/features/landing/Landing.test.tsx  # Specific file
cargo test --workspace                          # Rust only
bun run test:e2e                               # Playwright
```

## Disposable database

```sh
docker run --name tumble-test-db -e POSTGRES_PASSWORD=test \
  -e POSTGRES_DB=tumble_test -p 127.0.0.1:55432:5432 -d postgres:17-alpine
export DATABASE_URL=postgres://postgres:test@127.0.0.1:55432/tumble_test
REQUIRE_DATABASE_TESTS=1 cargo test --workspace
docker rm -f tumble-test-db
```

**Never use production data for tests.**

## Paused features

Vitest excludes `web/features/learning/sketchboard/` and `web/features/learning/summary/` suites. Browser sketchboard workflows are explicitly skipped.

## Knowledge retrieval

Application tests compose `KnowledgeSearch` sources through `KnowledgeClient::from_sources`. Browser fixtures use explicit local-snapshot configuration that isn't installed, testing failure handling.

## CI

CI provisions disposable PostgreSQL and runs database, browser, and security checks. Gitleaks scans Git history.
