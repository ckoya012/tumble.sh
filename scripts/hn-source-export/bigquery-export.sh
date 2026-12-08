#!/usr/bin/env bash
# Explicit, bounded BigQuery export. No embeddings, PostgreSQL or Turbopuffer I/O.
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: bash bigquery-export.sh PROJECT LOCATION EXPORT_URI MAX_ITEM MAX_BYTES --execute

EXPORT_URI: a NEW dedicated GCS prefix ending in /*.jsonl.gz
MAX_ITEM: reviewed upper HN item ID (includes stories and comments)
MAX_BYTES: explicit BigQuery maximum_bytes_billed; not a dollar guarantee

This submits a potentially billable query and writes GCS objects. Review cost,
bucket permissions/location, dataset freshness and storage charges first.
Uses existing bq authentication; never loads application .env or API keys.
USAGE
}
if [[ $# -ne 6 || ${6:-} != --execute ]]; then
  usage >&2
  exit 2
fi
project=$1 location=$2 export_uri=$3 max_item=$4 max_bytes=$5
[[ $project =~ ^[a-z][a-z0-9-]{4,61}[a-z0-9]$ ]] || { echo 'Invalid project ID' >&2; exit 2; }
[[ $location =~ ^[A-Za-z0-9-]+$ ]] || { echo 'Invalid location' >&2; exit 2; }
[[ $export_uri == gs://*'/*.jsonl.gz' ]] || { echo 'Use a dedicated gs:// prefix ending in /*.jsonl.gz' >&2; exit 2; }
[[ $max_item =~ ^[1-9][0-9]{0,15}$ && $max_bytes =~ ^[1-9][0-9]{0,18}$ ]] || { echo 'Positive integer bounds required' >&2; exit 2; }
command -v bq >/dev/null || { echo 'Install/authenticate Google Cloud bq first' >&2; exit 2; }
script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# Parameters are passed as arguments, never interpolated into executable SQL.
bq --project_id="$project" --location="$location" query \
  --use_legacy_sql=false \
  --maximum_bytes_billed="$max_bytes" \
  --parameter="export_uri:STRING:$export_uri" \
  --parameter="max_item:INT64:$max_item" \
  < "$script_dir/bigquery-export.sql"
# Do not automatically seed/advance a live ingestion checkpoint after export.
