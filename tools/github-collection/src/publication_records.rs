//! Normalize complete, hash-verified README records; never crawl links or invent publication dates.
use crate::{
    OpsResult,
    records::{github_readme_record, github_repository_name},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};
use tumble_ingestion_state::StagedChunk;

pub(crate) struct GithubPublicationDocument {
    pub key: String,
    pub revision: String,
    pub first_seen: DateTime<Utc>,
    pub fetched_at: DateTime<Utc>,
    pub record: Value,
    pub chunks: Vec<StagedChunk>,
}

/// Revalidate private cached inputs before admitting them to a paid publication session.
pub(crate) fn normalize_github_publication(record: Value) -> OpsResult<GithubPublicationDocument> {
    if record["source"] != "github_trending" || !record["published_at"].is_null() {
        return Err("invalid_github_publication_source".into());
    }
    let metadata = &record["source_metadata"];
    let repository = github_repository_name(
        metadata["repository"]
            .as_str()
            .ok_or("missing_readme_repository")?,
    )?;
    let document = &record["document"];
    let text = document["text"].as_str().ok_or("missing_readme_text")?;
    if text.contains('\0') || text.len() > 1_048_576 {
        return Err("invalid_readme_text_size_or_nul".into());
    }
    let first_seen = record["created_at_i"]
        .as_u64()
        .ok_or("invalid_first_seen")?;
    let fetched = document["fetched_at"]
        .as_u64()
        .ok_or("invalid_readme_checked_at")?;
    if first_seen == 0 || first_seen > fetched || fetched > tumble_operator_io::operator_now()? {
        return Err("invalid_readme_observation_order".into());
    }
    let snapshot = record["source_observation"]["snapshot_at"]
        .as_str()
        .ok_or("missing_readme_snapshot")?;
    DateTime::parse_from_rfc3339(snapshot).map_err(|_| "invalid_readme_snapshot")?;
    // Trending READMEs carry their page position (1-100); backfilled READMEs carry none.
    let rank = match &record["source_observation"]["trending_rank"] {
        Value::Null => None,
        value => Some(
            value
                .as_u64()
                .filter(|n| (1..=100).contains(n))
                .ok_or("invalid_readme_rank")? as u32,
        ),
    };
    let canonical = github_readme_record(
        &repository,
        &json!({
            "encoding":"base64","type":"file","size":text.len(),"content":STANDARD.encode(text),
            "sha":document["revision"],"path":metadata["readme_path"],"html_url":metadata["readme_url"],
        }),
        first_seen,
        snapshot,
        rank,
        fetched,
    )?;
    for field in ["objectID", "title", "url", "created_at", "source_metadata"] {
        if record[field] != canonical[field] {
            return Err("github_readme_identity_mismatch".into());
        }
    }
    let first_seen =
        DateTime::from_timestamp(i64::try_from(first_seen)?, 0).ok_or("invalid_first_seen")?;
    let fetched_at =
        DateTime::from_timestamp(i64::try_from(fetched)?, 0).ok_or("invalid_readme_checked_at")?;
    // Every chunk starts with the repository name so it is retrievable on its own;
    // `body_offset` lets retrieval show the README text without repeating it.
    let header = format!("{repository}\n\n");
    let parts =
        tumble_ingestion_session::markdown_chunks(text, &format!("GitHub README {repository}"));
    let chunk_count = parts.len();
    let chunks: Vec<StagedChunk> = parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| StagedChunk {
            chunk_key: format!("readme_{index}"),
            text: format!("{header}{part}"),
            attributes: json!({"source":"github_trending","title":repository,"url":canonical["url"],"collected_at":first_seen,"source_metadata":canonical["source_metadata"],"content_kind":"github_readme","chunk_index":index,"chunk_count":chunk_count,"body_offset":header.len()}),
        })
        .collect();
    // Rank/check times belong to source observations, never immutable revision attributes.
    let identity: Vec<_> = chunks
        .iter()
        .map(|c| json!([c.chunk_key, c.text, c.attributes]))
        .collect();
    let revision = hex::encode(Sha256::digest(serde_json::to_vec(&json!([
        "github_readme_chunks_v1",
        identity
    ]))?));
    Ok(GithubPublicationDocument {
        key: format!("github_readme:{}", repository.to_ascii_lowercase()),
        revision,
        first_seen,
        fetched_at,
        record: canonical,
        chunks,
    })
}

/// Bound bytes before parsing; every record in a pending file must be processed before archival.
pub(crate) fn read_github_publication_batch(
    path: &Path,
) -> OpsResult<Vec<GithubPublicationDocument>> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut documents = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0;
    loop {
        let mut bytes = Vec::new();
        let count = reader
            .by_ref()
            .take(8 * 1024 * 1024 + 1)
            .read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        total += count;
        if count > 8 * 1024 * 1024 || total > 64 * 1024 * 1024 || documents.len() >= 1000 {
            return Err("github_publication_batch_too_large_split_before_retry".into());
        }
        let record = serde_json::from_slice(&bytes)
            .map_err(|_| "invalid_github_pending_record_content_redacted")?;
        let document = normalize_github_publication(record)?;
        if !seen.insert(document.key.clone()) {
            return Err("duplicate_github_pending_repository".into());
        }
        documents.push(document);
    }
    if documents.is_empty() {
        return Err("empty_github_pending_batch".into());
    }
    Ok(documents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::{Digest as Sha1Digest, Sha1};

    fn record(text: &str) -> Value {
        let mut git_blob = format!("blob {}\0", text.len()).into_bytes();
        git_blob.extend_from_slice(text.as_bytes());
        let sha = hex::encode(Sha1::digest(git_blob));
        github_readme_record(
            "Example/Project",
            &json!({"type":"file","encoding":"base64","sha":sha,
            "path":"README.md","html_url":"https://github.com/Example/Project/blob/main/README.md",
            "size":text.len(),"content":STANDARD.encode(text)}),
            1,
            "2026-01-01T00:00:00Z",
            Some(1),
            2,
        )
        .unwrap()
    }
    #[test]
    fn publication_preserves_unicode_markdown_and_ignores_volatile_observations() {
        let text = format!(
            "{}\n[Do not crawl](https://example.org)\n",
            "界🙂".repeat(5000)
        );
        let original = record(&text);
        let normalized = normalize_github_publication(original.clone()).unwrap();
        assert_eq!(normalized.key, "github_readme:example/project");
        assert!(normalized.chunks.len() > 1);
        let count = normalized.chunks.len();
        for (index, chunk) in normalized.chunks.iter().enumerate() {
            let offset = chunk.attributes["body_offset"].as_u64().unwrap() as usize;
            assert_eq!(&chunk.text[..offset], "Example/Project\n\n");
            // Chunks are whole slices of the README, in order, ending with its tail.
            assert!(text.contains(&chunk.text[offset..]));
            assert_eq!(chunk.attributes["chunk_index"], index);
            assert_eq!(chunk.attributes["chunk_count"], count);
        }
        assert!(
            text.trim_end()
                .ends_with(&normalized.chunks[count - 1].text["Example/Project\n\n".len()..])
        );
        assert_eq!(
            normalized.first_seen,
            DateTime::from_timestamp(1, 0).unwrap()
        );
        assert!(
            normalized
                .chunks
                .iter()
                .all(|c| c.attributes.get("published_at").is_none())
        );
        let mut observed = original;
        observed["source_observation"] =
            json!({"snapshot_at":"2026-01-02T00:00:00Z","trending_rank":2});
        observed["document"]["fetched_at"] = json!(3);
        let repeated = normalize_github_publication(observed).unwrap();
        assert_eq!(normalized.revision, repeated.revision);
        assert_eq!(
            normalized.chunks[0].attributes,
            repeated.chunks[0].attributes
        );
        assert_ne!(
            normalized.revision,
            normalize_github_publication(record("changed README\n"))
                .unwrap()
                .revision
        );
    }
    #[test]
    fn publication_revalidates_cached_content_identity_and_observation_dates() {
        let original = record("hello\n");
        for (pointer, value) in [
            ("/document/text", json!("tampered\n")),
            ("/source_metadata/readme_sha", json!("a".repeat(40))),
            (
                "/source_metadata/readme_url",
                json!("https://evil.example/readme"),
            ),
            ("/url", json!("https://github.com/another/repository")),
            ("/created_at_i", json!(3)),
            ("/published_at", json!("2026-01-01T00:00:00Z")),
            ("/document/text", json!("bad\0text")),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(normalize_github_publication(changed).is_err(), "{pointer}");
        }
    }
    #[test]
    fn pending_batch_reader_never_accepts_a_valid_prefix_of_invalid_or_duplicate_input() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("pending.jsonl");
        let valid = serde_json::to_string(&record("hello\n")).unwrap();
        std::fs::write(&path, format!("{valid}\n")).unwrap();
        assert_eq!(read_github_publication_batch(&path).unwrap().len(), 1);
        for input in [
            format!("{valid}\n{{}}\n"),
            format!("{valid}\n{valid}\n"),
            String::new(),
            "x".repeat(8 * 1024 * 1024 + 1),
        ] {
            std::fs::write(&path, input).unwrap();
            assert!(read_github_publication_batch(&path).is_err());
        }
    }
    #[test]
    fn backfilled_readmes_without_a_trending_rank_publish_and_invalid_ranks_do_not() {
        let ranked = record("hello\n");
        let mut unranked = ranked.clone();
        unranked["source_observation"]["trending_rank"] = Value::Null;
        // The rank is an observation, not content: both give the same document and revision.
        let backfilled = normalize_github_publication(unranked.clone()).unwrap();
        let trending = normalize_github_publication(ranked).unwrap();
        assert_eq!(backfilled.key, trending.key);
        assert_eq!(backfilled.revision, trending.revision);
        for invalid in [json!(0), json!(101), json!("1")] {
            let mut bad = unranked.clone();
            bad["source_observation"]["trending_rank"] = invalid.clone();
            assert_eq!(
                normalize_github_publication(bad).err().unwrap().to_string(),
                "invalid_readme_rank",
                "{invalid}"
            );
        }
    }
}
