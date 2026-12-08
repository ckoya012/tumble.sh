-- OpenAI Batch API embedding requests. A batch row exists while OpenAI processes the batch, and
-- each requested embedding key has one row, so no input is submitted twice. Both are deleted once
-- the batch's results are stored; inputs the batch did not return become unrequested again.
CREATE TABLE kb_ingestion_embedding_batches (
    kb_id text NOT NULL,
    target_id text NOT NULL,
    batch_id text NOT NULL CHECK (batch_id ~ '^[A-Za-z0-9_-]{1,128}$'),
    input_count integer NOT NULL CHECK (input_count BETWEEN 1 AND 50000),
    submitted_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (kb_id, target_id, batch_id),
    FOREIGN KEY (kb_id, target_id) REFERENCES kb_ingestion_targets(kb_id, target_id)
);
CREATE TABLE kb_ingestion_embedding_requests (
    kb_id text NOT NULL,
    target_id text NOT NULL,
    embedding_key text NOT NULL CHECK (embedding_key ~ '^[a-f0-9]{64}$'),
    batch_id text NOT NULL,
    PRIMARY KEY (kb_id, target_id, embedding_key),
    FOREIGN KEY (kb_id, target_id, batch_id)
        REFERENCES kb_ingestion_embedding_batches(kb_id, target_id, batch_id) ON DELETE CASCADE
);
CREATE INDEX kb_ingestion_embedding_requests_batch
    ON kb_ingestion_embedding_requests(kb_id, target_id, batch_id);
-- Documents waiting for vectors or publication are found without scanning published ones.
CREATE INDEX kb_ingestion_documents_staged
    ON kb_ingestion_documents(kb_id, target_id, observed_at) WHERE state = 'staged';
