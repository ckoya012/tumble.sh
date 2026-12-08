//! Explicit finite supplied-document integration; NOT a source scheduler or generic worker.
use crate::Error;
use crate::ingestion_session::IngestionContext;
use chrono::{DateTime, Utc};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    time::Duration,
};
use tumble_ingestion_adapters::PublicationLayout;
use tumble_ingestion_state::*;

/// Target identity (entrypoint, normalized layout); recovery must open the target with it.
pub fn profile() -> (&'static str, PublicationLayout) {
    ("supplied_chunks_v1", PublicationLayout::Normalized)
}

#[derive(Args, Debug)]
pub struct PostgresIngestOptions {
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    kb: String,
    #[arg(long)]
    target_id: String,
    #[arg(long)]
    input: PathBuf,
    #[arg(long, default_value_t=100, value_parser=clap::value_parser!(u32).range(1..=1000))]
    limit: u32,
    /// Required: running this command may incur embedding charges and write remote vectors.
    #[arg(long)]
    execute: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SuppliedChunk {
    chunk_key: String,
    text: String,
    attributes: Value,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SuppliedDocument {
    document_key: String,
    revision: String,
    expected_revision: Option<String>,
    source_timestamp: Option<DateTime<Utc>>,
    /// Producer certification of complete content; raw export records are not accepted.
    source_complete: bool,
    chunks: Vec<SuppliedChunk>,
}
fn supplied_documents(path: &PathBuf, limit: u32) -> Result<Vec<SuppliedDocument>, Error> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut documents = Vec::new();
    let mut keys = HashSet::new();
    let mut total = 0;
    for _ in 0..limit {
        let mut bytes = Vec::new();
        let count = reader
            .by_ref()
            .take(1024 * 1024 + 1)
            .read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        total += count;
        if count > 1024 * 1024 || total > 64 * 1024 * 1024 {
            return Err("Supplied input exceeds bounded record/batch size".into());
        }
        let doc: SuppliedDocument = serde_json::from_slice(&bytes)
            .map_err(|_| "Invalid normalized document; source text redacted")?;
        validate_supplied_document(&doc)?;
        if !keys.insert(doc.document_key.clone()) {
            return Err("Duplicate document identity in supplied batch".into());
        }
        documents.push(doc);
    }
    if documents.is_empty() {
        return Err("Supplied input is empty".into());
    }
    Ok(documents)
}
fn validate_supplied_document(doc: &SuppliedDocument) -> Result<(), Error> {
    let id = |s: &str, max: usize| {
        !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
    };
    if !doc.source_complete
        || !id(&doc.document_key, 512)
        || !id(&doc.revision, 256)
        || doc
            .expected_revision
            .as_deref()
            .is_some_and(|v| !id(v, 256))
        || doc.chunks.is_empty()
        || doc.chunks.len() > 1000
    {
        return Err("Supplied document identity/completeness/chunk count invalid".into());
    }
    let mut keys = HashSet::new();
    for chunk in &doc.chunks {
        let attributes = chunk.attributes.to_string();
        if !id(&chunk.chunk_key, 512)
            || !keys.insert(&chunk.chunk_key)
            || chunk.text.trim().is_empty()
            || chunk.text.contains('\0')
            || chunk.text.len() > 1024 * 1024
            || !chunk.attributes.is_object()
            || attributes.len() > 65536
            || attributes.contains("\\u0000")
        {
            return Err("Invalid supplied chunk; content redacted".into());
        }
    }
    Ok(())
}
pub async fn run(options: PostgresIngestOptions) -> Result<(), Error> {
    if !options.execute {
        return Err("PostgreSQL ingestion requires explicit --execute; no work started".into());
    }
    // Validate the full bounded batch before opening PostgreSQL or constructing providers.
    let documents = supplied_documents(&options.input, options.limit)?;
    let (entrypoint, layout) = profile();
    let context = IngestionContext::open(
        &options.config,
        &options.kb,
        &options.target_id,
        entrypoint,
        layout,
    )
    .await?;
    let session = context.start().await?;
    let store = &session.context.store;
    let target = &session.context.target;
    let result = async {
        for doc in &documents {
            let progress = store.read_progress(target.key()).await?;
            session
                .complete_supplied_source(
                    SourceObservation {
                        document_key: doc.document_key.clone(),
                        payload: serde_json::to_value(doc)?,
                        source_timestamp: doc.source_timestamp,
                    },
                    CursorAdvance {
                        name: "supplied_documents".into(),
                        expected: progress.resume_cursor.get("supplied_documents").cloned(),
                        next: json!({"document_key":doc.document_key,"revision":doc.revision}),
                    },
                )
                .await?;
            let chunks: Vec<_> = doc
                .chunks
                .iter()
                .map(|chunk| StagedChunk {
                    chunk_key: chunk.chunk_key.clone(),
                    text: chunk.text.clone(),
                    attributes: chunk.attributes.clone(),
                })
                .collect();
            session
                .stage(
                    &doc.document_key,
                    &doc.revision,
                    doc.expected_revision.as_deref(),
                    &chunks,
                )
                .await?;
        }
        // Wait up to an hour for the batches; rerun the command to publish what is still open.
        let progress = session
            .pump_embeddings_until_idle(Duration::from_secs(3600), Duration::from_secs(30))
            .await?;
        println!(
            "Supplied documents staged; {} published, {} OpenAI batches still open",
            progress.published_documents, progress.open_batches
        );
        Ok::<(), Error>(())
    }
    .await;
    session.finish(result).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supplied_document_requires_producer_completeness() {
        let mut doc:SuppliedDocument=serde_json::from_value(json!({"document_key":"doc","revision":"one","source_complete":false,"chunks":[{"chunk_key":"c","text":"text","attributes":{}}]})).unwrap();
        assert!(validate_supplied_document(&doc).is_err());
        doc.source_complete = true;
        assert!(validate_supplied_document(&doc).is_ok());
    }
}
