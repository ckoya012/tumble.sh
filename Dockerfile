# One Rust build, two images:
#   docker build --target ingestion .   → tumble-ingestion (hn-collection, github-collection, tumble-ops)
#   docker build --target app .         → tumble (tumble-api + the web app); also the default target
# apps/web/dist must be built before `docker build` (CI does this with Bun).

# ── Build stage: the whole Rust workspace ──
FROM rust:1.100.0-bookworm AS builder

WORKDIR /app
COPY . .

RUN cargo build --release --workspace

# ── Shared runtime base ──
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*

WORKDIR /app

# ── Ingestion image: run one command per container, e.g. `hn-collection --help` ──
FROM runtime AS ingestion

COPY --from=builder /app/target/release/hn-collection /usr/local/bin/hn-collection
COPY --from=builder /app/target/release/github-collection /usr/local/bin/github-collection
COPY --from=builder /app/target/release/tumble-ops /usr/local/bin/tumble-ops

# ── App image (default target, last so a plain `docker build .` builds it) ──
FROM runtime AS app

COPY --from=builder /app/target/release/tumble-api ./tumble-api
COPY apps/web/dist ./apps/web/dist

ENV STATIC_DIR=apps/web/dist
ENV API_ADDR=0.0.0.0:3001

EXPOSE 3001
CMD ["./tumble-api"]
