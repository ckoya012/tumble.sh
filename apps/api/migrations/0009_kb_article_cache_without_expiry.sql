-- Fetched articles no longer expire. hn-collection decides freshness from the article's own
-- fetched_at and keeps the last good copy when a refetch fails, so a dead link or a bot wall on
-- a refresh cannot remove article rows that are already published. Rows written before this
-- change still carry a 7-day expiry, which would hide them from that fallback.
UPDATE kb_ingestion_cache SET expires_at = NULL WHERE kind = 'article' AND expires_at IS NOT NULL;
