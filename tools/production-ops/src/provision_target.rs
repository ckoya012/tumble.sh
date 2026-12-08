//! Tracked creation of ingestion targets. A dry run prints the identity; `--execute` writes it.
use crate::{OpsResult, operator_io::operator_environment};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tumble_catalog::{IngestionAdapter, KnowledgePlatformConfig};
use tumble_ingestion_session::{HN_HANDOFF_KEY, PreparedIngestion, adapter_profile};
use tumble_ingestion_state::{CacheKind, CachedRecord, PgIngestionStore};

#[derive(clap::Args)]
pub struct ProvisionTargetArgs {
    /// Knowledge base ID in the platform configuration.
    #[arg(long)]
    kb: String,
    /// New target ID, e.g. hn-te3small-256-v1. It is stored with the namespace and embedding identity.
    #[arg(long)]
    target_id: String,
    /// Register the target in PostgreSQL (DATABASE_URL). Without it, only print the identity.
    #[arg(long)]
    execute: bool,
}

/// The identity printed for review before `--execute`; values are names, never credentials.
fn planned_identity(
    prepared: &PreparedIngestion,
    entrypoint: &str,
    handoff: Option<&Value>,
) -> Value {
    let kb = &prepared.kb;
    json!({
        "kb": kb.id,
        "target_id": prepared.definition.key.target_id(),
        "region": prepared.definition.region,
        "namespace": prepared.definition.namespace,
        "schema": prepared.definition.schema_version,
        "entrypoint": entrypoint,
        "embedding": {
            "model": kb.embedding.model,
            "provider": kb.embedding.provider,
            "precision": kb.embedding.precision,
            "dimensions": kb.embedding.dimensions,
        },
        "max_documents": kb.policy.max_documents,
        "timestamp_basis": prepared.definition.timestamp_basis.as_str(),
        "acquisition": serde_json::to_value(&kb.ingestion).unwrap_or(Value::Null),
        "handoff_marker": handoff,
    })
}

/// HN targets need a marker naming the target and namespace before `hn-collection` runs.
fn handoff_marker(prepared: &PreparedIngestion) -> Option<Value> {
    matches!(prepared.kb.ingestion, IngestionAdapter::HnFirebase(_)).then(|| {
        json!({
            "state_reconciled": true,
            "target_id": prepared.definition.key.target_id(),
            "namespace": prepared.definition.namespace,
            "approval_kind": "tumble-ops provision-target",
            "legacy_state_adopted": false,
        })
    })
}

pub async fn provision_target(
    root: &Path,
    config: Option<&Path>,
    args: ProvisionTargetArgs,
) -> OpsResult<()> {
    let path = config.ok_or("provision_target_requires_kb_config")?;
    let lookup = tumble_operator_io::operator_lookup(root);
    let platform = KnowledgePlatformConfig::from_file_with_env(path, &lookup)?;
    let kb = platform
        .knowledge_bases
        .iter()
        .find(|kb| kb.id == args.kb && kb.enabled)
        .ok_or("provision_target_kb_missing_or_disabled")?;
    let (entrypoint, layout) = adapter_profile(&kb.ingestion);
    let prepared = PreparedIngestion::from_file_with_env(
        path,
        &args.kb,
        &args.target_id,
        entrypoint,
        layout,
        &lookup,
    )?;
    let handoff = handoff_marker(&prepared);
    println!(
        "{}",
        serde_json::to_string_pretty(&planned_identity(&prepared, entrypoint, handoff.as_ref()))?
    );
    if !args.execute {
        eprintln!("Dry run: nothing written. Review the identity, then rerun with --execute.");
        return Ok(());
    }

    let environment = operator_environment(root, &["DATABASE_URL"])?;
    let database_url = environment
        .get("DATABASE_URL")
        .filter(|value| !value.is_empty())
        .ok_or("provision_target_requires_database_url")?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(10))
        .connect(database_url)
        .await
        .map_err(|_| "provision_target_database_connection_failed")?;
    let result = register(&PgIngestionStore::new(pool.clone()), prepared, handoff).await;
    pool.close().await;
    result
}

async fn register(
    store: &PgIngestionStore,
    prepared: PreparedIngestion,
    handoff: Option<Value>,
) -> OpsResult<()> {
    let target = store
        .register_target(prepared.definition)
        .await
        .map_err(|_| {
            "provision_target_identity_conflict: the target ID exists with a different identity, \
         or another target owns this namespace"
        })?;
    let admitted = store.admitted_documents(&target).await?;
    let Some(handoff) = handoff else {
        println!(
            "Target {} is registered ({admitted} admitted documents)",
            target.key().target_id()
        );
        return Ok(());
    };
    match store
        .read_cached_record(&target, CacheKind::Adapter, HN_HANDOFF_KEY)
        .await?
    {
        Some(saved) if saved == handoff => {
            println!(
                "Target {} is already provisioned; nothing changed",
                target.key().target_id()
            );
            return Ok(());
        }
        Some(_) => return Err("provision_target_existing_handoff_marker_differs".into()),
        None if admitted > 0 => {
            return Err("provision_target_refused_target_already_has_admitted_work".into());
        }
        None => {}
    }
    let lease = store.acquire_worker_lease(&target, 600).await?;
    let saved = store
        .save_cached_records(
            &lease,
            &[CachedRecord {
                kind: CacheKind::Adapter,
                key: HN_HANDOFF_KEY.into(),
                payload: handoff,
                fetched_at: chrono::Utc::now(),
                expires_at: None,
            }],
        )
        .await;
    store.release_worker_lease(lease).await?;
    saved?;
    println!(
        "Provisioned target {} with an empty cursor state",
        target.key().target_id()
    );
    Ok(())
}
