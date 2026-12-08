-- Durable single-dispatch fence. Unknown remote writes require reconciliation,
-- not automatic replay by a replacement process. No provider I/O is performed.
ALTER TABLE kb_ingestion_publications ADD COLUMN dispatched_at timestamptz;
-- Earlier intents had no dispatch marker. Conservatively fence unresolved legacy
-- intents: NULL must never be interpreted as proof that an old write was unsent.
UPDATE kb_ingestion_publications
SET dispatched_at = clock_timestamp(), state = 'uncertain'
WHERE state <> 'acknowledged';
