-- Storage only: no existing corpus, checkpoint or spending data is imported/seeded.
CREATE TABLE kb_ingestion_budgets (
    budget_id text PRIMARY KEY CHECK (budget_id ~ '^[A-Za-z0-9_-]{1,128}$'),
    ledger_identity text NOT NULL UNIQUE CHECK (length(ledger_identity) BETWEEN 1 AND 256),
    limit_nanos bigint NOT NULL CHECK (limit_nanos > 0),
    reported_nanos numeric(38,0) NOT NULL DEFAULT 0 CHECK (reported_nanos >= 0 AND reported_nanos <> 'NaN'::numeric),
    held_nanos numeric(38,0) NOT NULL DEFAULT 0 CHECK (held_nanos >= 0 AND held_nanos <> 'NaN'::numeric),
    unsettled_requests bigint NOT NULL DEFAULT 0 CHECK (unsettled_requests >= 0),
    halted boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE kb_ingestion_targets (
    kb_id text NOT NULL CHECK (kb_id ~ '^[a-z0-9_]{1,64}$' AND kb_id <> 'general'),
    target_id text NOT NULL CHECK (length(target_id) BETWEEN 1 AND 256),
    identity jsonb NOT NULL CHECK (jsonb_typeof(identity) = 'object'),
    region text NOT NULL, namespace text NOT NULL,
    budget_id text NOT NULL REFERENCES kb_ingestion_budgets(budget_id),
    max_documents bigint NOT NULL CHECK (max_documents > 0),
    admitted_documents bigint NOT NULL DEFAULT 0 CHECK (admitted_documents BETWEEN 0 AND max_documents),
    paused boolean NOT NULL DEFAULT false,
    pause_code text CHECK (pause_code ~ '^[a-z0-9_]{1,80}$'),
    lease_owner uuid,
    lease_epoch bigint NOT NULL DEFAULT 0 CHECK (lease_epoch >= 0),
    lease_until timestamptz,
    PRIMARY KEY (kb_id,target_id),
    UNIQUE (region,namespace),
    CHECK (paused = (pause_code IS NOT NULL)),
    CHECK ((lease_owner IS NULL) = (lease_until IS NULL))
);
CREATE TABLE kb_ingestion_documents (
    kb_id text NOT NULL, target_id text NOT NULL,
    document_key text NOT NULL CHECK (length(document_key) BETWEEN 1 AND 512),
    source_payload jsonb NOT NULL CHECK (jsonb_typeof(source_payload) = 'object'),
    source_timestamp timestamptz,
    state text NOT NULL DEFAULT 'observed' CHECK (state IN ('observed','staged','published','blocked')),
    desired_revision text, published_revision text,
    blocked boolean NOT NULL DEFAULT false,
    observed_at timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz,
    PRIMARY KEY (kb_id,target_id,document_key),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE TABLE kb_ingestion_checkpoints (
    kb_id text NOT NULL, target_id text NOT NULL,
    checkpoint_name text NOT NULL CHECK (checkpoint_name ~ '^[a-z0-9_]{1,80}$'),
    cursor_value jsonb NOT NULL CHECK (octet_length(cursor_value::text) <= 65536),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kb_id,target_id,checkpoint_name),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE TABLE kb_ingestion_jobs (
    job_id uuid PRIMARY KEY,
    kb_id text NOT NULL, target_id text NOT NULL, document_key text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('fetch','construct','embed','publish','reconcile')),
    work_key text NOT NULL CHECK (length(work_key) BETWEEN 1 AND 512),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    result jsonb,
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','succeeded','blocked')),
    attempts bigint NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    run_after timestamptz NOT NULL DEFAULT now(),
    claim_token uuid, claim_epoch bigint,
    error_code text CHECK (error_code ~ '^[a-z0-9_]{1,80}$'),
    UNIQUE (kb_id,target_id,kind,work_key),
    FOREIGN KEY (kb_id,target_id,document_key) REFERENCES kb_ingestion_documents(kb_id,target_id,document_key),
    CHECK ((claim_token IS NULL) = (claim_epoch IS NULL)),
    CHECK ((state = 'running') = (claim_token IS NOT NULL AND claim_epoch IS NOT NULL))
);
CREATE INDEX kb_ingestion_jobs_due ON kb_ingestion_jobs(kb_id,target_id,kind,state,run_after);
CREATE INDEX kb_ingestion_jobs_unfinished_source ON kb_ingestion_jobs(kb_id,target_id,document_key) WHERE kind='fetch' AND state<>'succeeded';
CREATE TABLE kb_ingestion_cache (
    kb_id text NOT NULL, target_id text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('source','article','adapter')),
    cache_key text NOT NULL CHECK (length(cache_key) BETWEEN 1 AND 2048),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    fetched_at timestamptz NOT NULL, expires_at timestamptz,
    PRIMARY KEY (kb_id,target_id,kind,cache_key),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id),
    CHECK (expires_at IS NULL OR expires_at >= fetched_at)
);
CREATE TABLE kb_ingestion_embeddings (
    kb_id text NOT NULL, target_id text NOT NULL,
    embedding_key text NOT NULL CHECK (embedding_key ~ '^[a-f0-9]{64}$'),
    dimensions integer NOT NULL CHECK (dimensions BETWEEN 1 AND 65536),
    vector bytea NOT NULL CHECK (octet_length(vector) = dimensions * 4),
    PRIMARY KEY (kb_id,target_id,embedding_key),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE TABLE kb_ingestion_chunks (
    kb_id text NOT NULL, target_id text NOT NULL, document_key text NOT NULL,
    revision text NOT NULL CHECK (length(revision) BETWEEN 1 AND 256),
    chunk_key text NOT NULL CHECK (length(chunk_key) BETWEEN 1 AND 512),
    text_content text NOT NULL CHECK (length(btrim(text_content)) > 0),
    attributes jsonb NOT NULL CHECK (jsonb_typeof(attributes) = 'object'),
    embedding_key text NOT NULL CHECK (embedding_key ~ '^[a-f0-9]{64}$'),
    PRIMARY KEY (kb_id,target_id,document_key,revision,chunk_key),
    FOREIGN KEY (kb_id,target_id,document_key) REFERENCES kb_ingestion_documents(kb_id,target_id,document_key)
);
CREATE INDEX kb_ingestion_chunks_embedding ON kb_ingestion_chunks(kb_id,target_id,embedding_key);
CREATE TABLE kb_ingestion_publications (
    publication_id uuid PRIMARY KEY,
    kb_id text NOT NULL, target_id text NOT NULL, document_key text NOT NULL,
    revision text NOT NULL,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','uncertain','acknowledged')),
    created_at timestamptz NOT NULL DEFAULT now(), acknowledged_at timestamptz,
    UNIQUE (kb_id,target_id,document_key,revision),
    FOREIGN KEY (kb_id,target_id,document_key) REFERENCES kb_ingestion_documents(kb_id,target_id,document_key),
    CHECK ((state = 'acknowledged') = (acknowledged_at IS NOT NULL))
);
CREATE UNIQUE INDEX kb_ingestion_publications_unresolved
    ON kb_ingestion_publications(kb_id,target_id,document_key) WHERE state <> 'acknowledged';
CREATE TABLE kb_ingestion_paid_requests (
    request_id uuid PRIMARY KEY,
    budget_id text NOT NULL REFERENCES kb_ingestion_budgets(budget_id),
    operation_key text NOT NULL CHECK (length(operation_key) BETWEEN 1 AND 512),
    kb_id text, target_id text,
    reserved_nanos bigint NOT NULL CHECK (reserved_nanos > 0),
    actual_nanos bigint CHECK (actual_nanos >= 0),
    state text NOT NULL DEFAULT 'reserved' CHECK (state IN ('reserved','dispatched','uncertain','settled')),
    created_at timestamptz NOT NULL DEFAULT now(), dispatched_at timestamptz, settled_at timestamptz,
    origin_request_id text,
    UNIQUE (budget_id,operation_key), UNIQUE (budget_id,origin_request_id),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id),
    CHECK ((kb_id IS NULL) = (target_id IS NULL)),
    CHECK ((actual_nanos IS NULL) = (settled_at IS NULL)),
    CHECK ((state = 'settled') = (actual_nanos IS NOT NULL AND settled_at IS NOT NULL))
);
-- No cascading deletes: removing targets or application content cannot refund paid work.
COMMENT ON TABLE kb_ingestion_paid_requests IS
    'Durable request bounds/charges; uncertain outcomes retain reservations. Historical imports may have no target.';
