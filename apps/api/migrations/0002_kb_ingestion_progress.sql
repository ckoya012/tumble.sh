-- Observed source date bounds are not a claim of continuous ingestion coverage.
-- Scope progress to a namespace/model/schema generation, not only a display KB ID.
CREATE TABLE kb_ingestion_progress (
    kb_id text NOT NULL CHECK (kb_id ~ '^[a-z0-9_]{1,64}$' AND kb_id <> 'general'),
    target_id text NOT NULL CHECK (length(target_id) BETWEEN 1 AND 256 AND target_id !~ '[[:cntrl:]]'),
    source_from timestamptz,
    source_to timestamptz,
    timestamp_basis text NOT NULL CHECK (timestamp_basis IN ('source_created_at', 'published_at', 'collected_at')),
    resume_cursor jsonb NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(resume_cursor) = 'object' AND octet_length(resume_cursor::text) <= 65536),
    coverage_verified boolean NOT NULL DEFAULT false,
    last_success_at timestamptz,
    observed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kb_id, target_id),
    CHECK ((source_from IS NULL) = (source_to IS NULL)),
    CHECK (source_from IS NULL OR (isfinite(source_from) AND isfinite(source_to) AND source_from <= source_to)),
    CHECK (isfinite(observed_at)),
    CHECK (last_success_at IS NULL OR isfinite(last_success_at)),
    CHECK (NOT coverage_verified OR source_from IS NOT NULL)
);

COMMENT ON TABLE kb_ingestion_progress IS
    'Per-target source bounds and native resume cursors; ingestion queues and financial reservations live separately.';
COMMENT ON COLUMN kb_ingestion_progress.source_from IS
    'Earliest observed source timestamp in this target, not necessarily the start of gap-free coverage.';
COMMENT ON COLUMN kb_ingestion_progress.resume_cursor IS
    'Adapter-owned next-to-fetch IDs or completed time-window checkpoints; never infer this solely from source_to.';
