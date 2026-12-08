-- Explicit handoff/recovery only. No imported rows, approvals or refunds are seeded.
CREATE TABLE kb_ingestion_imports (
    import_id uuid PRIMARY KEY,
    kb_id text NOT NULL,
    target_id text NOT NULL,
    snapshot_sha text NOT NULL CHECK (snapshot_sha ~ '^[a-f0-9]{64}$'),
    manifest jsonb NOT NULL,
    completed_at timestamptz,
    UNIQUE(kb_id,target_id),
    FOREIGN KEY(kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE TABLE kb_ingestion_import_rows (
    import_id uuid NOT NULL REFERENCES kb_ingestion_imports(import_id),
    table_name text NOT NULL,
    row_key text NOT NULL,
    payload bytea NOT NULL,
    vector_blob bytea,
    PRIMARY KEY(import_id,table_name,row_key)
);
CREATE TABLE kb_ingestion_recovery_audit (
    event_id uuid PRIMARY KEY,
    kb_id text NOT NULL,
    target_id text NOT NULL,
    epoch bigint NOT NULL,
    action text NOT NULL,
    evidence_ref text NOT NULL CHECK (length(evidence_ref) BETWEEN 1 AND 512),
    detail jsonb NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY(kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE TABLE kb_ingestion_embedding_blocks (
    kb_id text NOT NULL,
    target_id text NOT NULL,
    embedding_key text NOT NULL CHECK (embedding_key ~ '^[a-f0-9]{64}$'),
    reason text NOT NULL,
    PRIMARY KEY(kb_id,target_id,embedding_key),
    FOREIGN KEY(kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
