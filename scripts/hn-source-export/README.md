# HN source export utilities

Standalone acquisition utilities—not integrated with the ingestion pipeline.

## BigQuery export

For historical bulk data:

```sh
bash scripts/hn-source-export/bigquery-export.sh \
  YOUR_PROJECT US 'gs://YOUR_BUCKET/hn/snapshot/*.jsonl.gz' \
  MAX_ITEM MAX_BYTES --execute
```

- Exports from `bigquery-public-data.hacker_news.full`
- Outputs gzip-compressed JSONL to GCS
- Requires reviewed project, location, item bound and byte limit
- BigQuery/GCS charges apply

## Firebase export

For incremental discovery:

```sh
cargo run -p hn-collection --example hn_firebase_export -- \
  --from-id FIRST --through-id LAST --output tmp/hn-firebase-snapshot
```

- Uses official Firebase API only
- Traverses nested comment frontiers
- Writes `items.jsonl`, `discovery.jsonl`, `manifest.json`
- Sequential with 500ms default pacing

## Not included

- Integration with ingestion worker
- Embedding or vector publication
- Cursor/checkpoint advancement

Raw exports need normalization before ingestion. See [HN ingestion](../../tools/hn-collection/README.md).
