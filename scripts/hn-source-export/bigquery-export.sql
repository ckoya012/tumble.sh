-- Historical acquisition only. Run through bigquery-export.sh after cost review.
-- Export both stories AND comments, including deleted/dead placeholders. Do not
-- filter comments by score/date: that would silently break historical threads.
-- MAX_ITEM is an upper ID bound, NOT proof this public dataset is up to date.
-- Preserve original BigQuery fields; Firebase normalization is a later step.
EXPORT DATA OPTIONS (
  uri = @export_uri,
  format = 'JSON',
  compression = 'GZIP',
  overwrite = false
) AS
SELECT *
FROM `bigquery-public-data.hacker_news.full`
WHERE id <= @max_item AND type IN ('story', 'comment');
