-- Unadmitted source IDs survive cursor advancement without consuming document slots.
CREATE TABLE kb_ingestion_candidates (
    kb_id text NOT NULL,
    target_id text NOT NULL,
    candidate_key text NOT NULL CHECK (length(candidate_key) BETWEEN 1 AND 512),
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    retry_at timestamptz NOT NULL,
    PRIMARY KEY (kb_id, target_id, candidate_key),
    FOREIGN KEY (kb_id,target_id) REFERENCES kb_ingestion_targets(kb_id,target_id)
);
CREATE INDEX kb_ingestion_candidates_due ON kb_ingestion_candidates(kb_id,target_id,retry_at);
