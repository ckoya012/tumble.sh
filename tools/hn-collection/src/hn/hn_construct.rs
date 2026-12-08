//! Construct complete HN revisions only after the PostgreSQL frontier has finished.
use super::{
    FORMAT, HnThreadError, Item,
    hn_tasks::{HnConstructTask, comment_work_key, node_key, root_key},
};
use crate::{
    Error,
    article::{Article, Crawler},
    ingestion_session::IngestionSession,
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tumble_ingestion_state::*;

/// The generation's visible comments in ID order with their reply depth (1 = a direct reply to
/// the story), and every node ID it stored (root, comments and null nodes), which name the
/// cache rows and fetch jobs to prune afterwards.
async fn source_comments(
    session: &IngestionSession,
    root: &Item,
    generation: &str,
) -> Result<(Vec<(Item, u32)>, BTreeSet<u64>), Error> {
    let mut pending: Vec<_> = root.kids.iter().map(|id| (*id, root.id, 1u32)).collect();
    let mut seen = BTreeSet::from([root.id]);
    let mut comments = Vec::new();
    let mut bytes = 0usize;
    while !pending.is_empty() {
        let count = pending.len().min(100);
        let batch: Vec<_> = pending.drain(..count).collect();
        let keys: Vec<_> = batch
            .iter()
            .map(|(id, _, _)| node_key(root.id, generation, *id))
            .collect();
        let mut values: BTreeMap<_, _> = session
            .context
            .store
            .read_cached_records(&session.context.target, CacheKind::Source, &keys)
            .await?
            .into_iter()
            .collect();
        for (id, parent, depth) in batch {
            if !seen.insert(id) || seen.len() > 100000 {
                return Err(HnThreadError::skip(
                    HnThreadError::INVALID_SOURCE_GRAPH,
                    "HN graph cycle/duplicate or node bound exceeded",
                ));
            }
            let raw = values
                .remove(&node_key(root.id, generation, id))
                .ok_or("HN frontier cache incomplete; no partial revision")?;
            bytes += raw.to_string().len();
            if bytes > 64 * 1024 * 1024 {
                return Err(HnThreadError::skip(
                    HnThreadError::THREAD_TOO_LARGE,
                    "HN source graph exceeds bounded construction size",
                ));
            }
            if raw["generation"].as_str() != Some(generation) {
                return Err("HN cached node generation mismatch".into());
            }
            if raw["raw"].is_null() {
                continue;
            }
            let item = Item::deserialize(&raw["raw"]).map_err(|_| "Invalid cached HN node")?;
            if item.id != id || item.parent != Some(parent) {
                return Err("HN cached graph identity mismatch".into());
            }
            pending.extend(item.kids.iter().map(|child| (*child, id, depth + 1)));
            if pending.len() > 100000 {
                return Err(HnThreadError::skip(
                    HnThreadError::THREAD_TOO_LARGE,
                    "HN pending graph exceeds safety bound",
                ));
            }
            comments.push((item, depth));
        }
    }
    comments.sort_by_key(|(item, _)| item.id);
    Ok((comments, seen))
}

/// Node IDs of a generation that a newer root fetch superseded, read from its stored graph.
/// `None` when that graph cannot be walked; its rows then stay in place.
async fn superseded_node_ids(
    session: &IngestionSession,
    thread_id: u64,
    generation: &str,
) -> Result<Option<BTreeSet<u64>>, Error> {
    let Some(raw) = session
        .context
        .store
        .read_cached_record(
            &session.context.target,
            CacheKind::Source,
            &node_key(thread_id, generation, thread_id),
        )
        .await?
    else {
        return Ok(None);
    };
    if raw["raw"].is_null() {
        return Ok(Some(BTreeSet::from([thread_id])));
    }
    let Ok(root) = Item::deserialize(&raw["raw"]) else {
        return Ok(None);
    };
    match source_comments(session, &root, generation).await {
        Ok((_, ids)) => Ok(Some(ids)),
        Err(error) if error.downcast_ref::<IngestionStateError>().is_some() => Err(error),
        Err(error) => {
            eprintln!("HN thread {thread_id}: superseded generation kept, {error}");
            Ok(None)
        }
    }
}
/// The story's linked article. A cached copy is reused while it is under 7 days old and was
/// made by the current extractor; otherwise the page is fetched again. When that fetch fails,
/// the last good copy is kept: a dead link or a bot wall on a refresh must not remove article
/// rows that are already published.
async fn linked_article(
    session: &IngestionSession,
    crawler: &Crawler,
    root: &Item,
    max_bytes: u64,
) -> Result<Option<Article>, Error> {
    let Some(url) = root.url.as_deref().filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    let cached: Option<Article> = session
        .context
        .store
        .read_cached_record(&session.context.target, CacheKind::Article, url)
        .await?
        .map(|value| serde_json::from_value(value).map_err(|_| "Invalid cached HN article"))
        .transpose()?;
    let fresh_after = u64::try_from((Utc::now() - Duration::days(7)).timestamp()).unwrap_or(0);
    if let Some(article) = &cached
        && article.extractor_version == crate::article::EXTRACTOR_VERSION
        && article.fetched_at >= fresh_after
    {
        return Ok(cached);
    }
    let mut crawler = crawler.clone();
    match crawler.fetch(url, 2, max_bytes).await {
        Ok(article) => {
            session
                .context
                .store
                .save_cached_records(
                    &session.lease,
                    &[CachedRecord {
                        kind: CacheKind::Article,
                        key: url.into(),
                        payload: serde_json::to_value(&article)?,
                        fetched_at: Utc::now(),
                        expires_at: None,
                    }],
                )
                .await?;
            Ok(Some(article))
        }
        Err(_) => {
            eprintln!(
                "HN thread {}: linked article unavailable; {}",
                root.id,
                if cached.is_some() {
                    "keeping the last fetched copy"
                } else {
                    "submission/comments retained"
                }
            );
            Ok(cached)
        }
    }
}
/// Story types that HN marks with a title prefix; any other story is `story`.
const STORY_TYPES: [(&str, &str); 4] = [
    ("Show HN", "show_hn"),
    ("Ask HN", "ask_hn"),
    ("Launch HN", "launch_hn"),
    ("Tell HN", "tell_hn"),
];

/// Filterable attributes that every row of a thread shares, taken from the story.
fn thread_attributes(root: &Item, title: &str, article_status: &str) -> Map<String, Value> {
    let source_url = root.url.as_deref().unwrap_or_default();
    // Host of the linked page, lowercase and without `www.`, so `domain Eq github.com` matches.
    let domain = reqwest::Url::parse(source_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .map(|host| host.strip_prefix("www.").map(str::to_owned).unwrap_or(host))
        .unwrap_or_default();
    let story_type = STORY_TYPES
        .iter()
        .find(|(prefix, _)| title.starts_with(prefix))
        .map_or("story", |(_, kind)| kind);
    let Value::Object(attributes) = json!({
        "thread_id": root.id,
        "title": root.title.as_deref().unwrap_or_default(),
        "score": root.score.unwrap_or(0),
        "submitter": root.by.as_deref().unwrap_or_default(),
        "thread_created_at": root.time.unwrap_or(0),
        "descendants": root.descendants.unwrap_or(0),
        "story_type": story_type,
        "source_url": source_url,
        "domain": domain,
        "article_status": article_status,
    }) else {
        unreachable!("an object literal is an object")
    };
    attributes
}

fn thread_chunks(
    embedding: &tumble_catalog::EmbeddingSettings,
    root: &Item,
    comments: &[(Item, u32)],
    article: Option<Article>,
) -> Result<Vec<StagedChunk>, Error> {
    let title = crate::article::clean_html(root.title.as_deref().unwrap_or_default());
    let thread_url = format!("https://news.ycombinator.com/item?id={}", root.id);
    let article_status = if root.url.as_ref().is_none_or(|s| s.is_empty()) {
        "not_linked"
    } else if article.is_some() {
        "fetched"
    } else {
        "unavailable"
    };
    let shared = thread_attributes(root, &title, article_status);
    // (kind, item, author, depth, header, body, url). An article's writer is unknown, so its
    // `author` is empty; `submitter` names who posted it. Each item is chunked on its own, so
    // one comment never shares a chunk with another. Every chunk starts with `header`, which
    // names the thread so a chunk is retrievable without its neighbours; `body_offset` lets
    // retrieval show the body without repeating the header as evidence.
    let mut documents = Vec::new();
    let submitter = root.by.as_deref().unwrap_or_default();
    // A link story's submission is only its title, which every other row already carries.
    let post = root.visible_text();
    if !post.is_empty() {
        documents.push((
            "submission",
            root,
            submitter,
            0,
            format!("{title}\n\n"),
            post,
            thread_url.clone(),
        ));
    }
    if let Some(article) = article {
        let header = format!("{}\n\n", article.article_title.as_deref().unwrap_or(&title));
        documents.push((
            "article",
            root,
            "",
            0,
            header,
            article.text,
            article.resolved_url,
        ));
    }
    for (comment, depth) in comments {
        let text = comment.visible_text();
        if !text.is_empty() {
            documents.push((
                "comment",
                comment,
                comment.by.as_deref().unwrap_or_default(),
                *depth,
                format!("Comment on \"{title}\" (Hacker News)\n\n"),
                text,
                format!("https://news.ycombinator.com/item?id={}", comment.id),
            ));
        }
    }
    let mut chunks = Vec::new();
    let mut bytes = 0;
    for (kind, item, author, depth, header, body, url) in documents {
        let parts =
            tumble_ingestion_session::markdown_chunks(&body, &format!("HN item {}", item.id));
        let count = parts.len();
        for (index, part) in parts.into_iter().enumerate() {
            let text = format!("{header}{part}");
            // Keep existing flat-namespace row IDs; changing storage must not append duplicates.
            let row_id = hex::encode(Sha256::digest(
                format!("{FORMAT}:{kind}:{}:{index}", item.id).as_bytes(),
            ));
            let mut attributes = shared.clone();
            let Value::Object(row) = json!({"source_row_id":row_id,"item_id":item.id,
                "parent_id":item.parent.unwrap_or(root.id),"kind":kind,"author":author,"depth":depth,
                "created_at":item.time.unwrap_or(0),"url":url,"chunk_index":index,"chunk_count":count,"body_offset":header.len(),
                "schema_version":FORMAT,"embedding_model":embedding.model,"embedding_provider":embedding.provider,
                "provider_precision":embedding.precision})
            else {
                unreachable!("an object literal is an object")
            };
            attributes.extend(row);
            let attributes = Value::Object(attributes);
            bytes += text.len() + attributes.to_string().len();
            if chunks.len() >= 10000 || bytes > 16 * 1024 * 1024 {
                return Err(HnThreadError::skip(
                    HnThreadError::THREAD_TOO_LARGE,
                    "HN revision exceeds the staging bound (10,000 chunks or 16 MiB)",
                ));
            }
            chunks.push(StagedChunk {
                chunk_key: row_id,
                text,
                attributes,
            });
        }
    }
    if chunks.is_empty() {
        return Err(HnThreadError::skip(
            HnThreadError::NO_VISIBLE_CONTENT,
            "HN thread has no visible content",
        ));
    }
    chunks.sort_by(|left, right| left.chunk_key.cmp(&right.chunk_key));
    Ok(chunks)
}
fn revision_hash(chunks: &[StagedChunk]) -> String {
    let mut hash = Sha256::new();
    for chunk in chunks {
        // Attributes are scalar; stable lexical ordering avoids serde map-feature drift.
        let attributes: BTreeMap<_, _> = chunk
            .attributes
            .as_object()
            .expect("constructed object")
            .iter()
            .collect();
        hash.update(
            serde_json::to_vec(&json!([chunk.chunk_key, chunk.text, attributes]))
                .expect("JSON values serialize"),
        );
    }
    hex::encode(hash.finalize())
}

/// Build and publish one claimed thread. A thread-data failure blocks only that thread.
/// True when a construct job was claimed, even if its source was not complete yet.
pub async fn construct_next(
    session: &IngestionSession,
    crawler: &Crawler,
    max_bytes: u64,
    min_score: u64,
) -> Result<bool, Error> {
    let claims = session
        .context
        .store
        .claim_jobs(&session.lease, JobKind::Construct, 1)
        .await?;
    let Some(claim) = claims.first() else {
        return Ok(false);
    };
    match construct_claim(session, crawler, max_bytes, min_score, claim).await {
        Err(error) => {
            let Some(skipped) = error.downcast_ref::<HnThreadError>() else {
                return Err(error);
            };
            eprintln!("HN thread {}: skipped, {skipped}", claim.document_key);
            session
                .context
                .store
                .block_document_work(&session.lease, &claim.document_key, skipped.code)
                .await?;
            Ok(true)
        }
        result => result.map(|_| true),
    }
}

async fn construct_claim(
    session: &IngestionSession,
    crawler: &Crawler,
    max_bytes: u64,
    min_score: u64,
    claim: &JobClaim,
) -> Result<bool, Error> {
    let task =
        HnConstructTask::deserialize(&claim.payload).map_err(|_| "Invalid HN construction task")?;
    if task.thread_id.to_string() != claim.document_key {
        return Err("HN construct/document identity mismatch".into());
    }
    if !session
        .context
        .store
        .source_ready(&session.context.target, &claim.document_key)
        .await?
    {
        session
            .context
            .store
            .complete_jobs(
                &session.lease,
                &[JobCompletion {
                    claim,
                    // Comment fetches are still running or waiting to retry: check again after
                    // 2 s, doubling up to 1 minute, instead of every second.
                    outcome: JobOutcome::Retry {
                        after_seconds: 1u32 << claim.attempts.clamp(1, 6),
                        error_code: "source_incomplete".into(),
                    },
                }],
                &[],
            )
            .await?;
        return Ok(false);
    }
    let snapshot = session
        .context
        .store
        .read_cached_record(
            &session.context.target,
            CacheKind::Source,
            &root_key(task.thread_id),
        )
        .await?
        .ok_or("HN root snapshot missing")?;
    let root = Item::deserialize(&snapshot["raw"]).map_err(|_| {
        HnThreadError::skip(HnThreadError::NOT_ELIGIBLE, "HN root item unavailable")
    })?;
    if root.id != task.thread_id || snapshot["generation"].as_str().is_none() {
        return Err("HN root snapshot identity/generation invalid".into());
    }
    if !root.qualifies(min_score) {
        return Err(HnThreadError::skip(
            HnThreadError::NOT_ELIGIBLE,
            "HN story deleted, dead or below min_score; published rows are kept",
        ));
    }
    // Publish an earlier staged revision first when its vectors are ready, including after a
    // lost response; one still waiting for a batch is superseded by the revision built below.
    session.publish_if_embedded(&claim.document_key).await?;
    let node_ids = if snapshot["generation"].as_str() == Some(task.generation.as_str()) {
        let (comments, node_ids) = source_comments(session, &root, &task.generation).await?;
        let article = linked_article(session, crawler, &root, max_bytes).await?;
        let chunks = thread_chunks(&session.context.kb.embedding, &root, &comments, article)?;
        // The chunks hold every text now; free the source items before staging.
        drop(comments);
        let revision = revision_hash(&chunks);
        let expected = session
            .context
            .store
            .desired_revision(&session.context.target, &claim.document_key)
            .await?;
        // Published now only if every vector is cached; otherwise after its batch is collected.
        session
            .stage(&claim.document_key, &revision, expected.as_deref(), &chunks)
            .await?;
        Some(node_ids)
    } else {
        superseded_node_ids(session, task.thread_id, &task.generation).await?
    };
    session
        .context
        .store
        .complete_jobs(
            &session.lease,
            &[JobCompletion {
                claim,
                outcome: JobOutcome::Succeeded(json!({"complete":true})),
            }],
            &[],
        )
        .await?;
    // This generation is built (or superseded); its comment nodes and comment fetch jobs are
    // no longer needed. Without this, every refresh would add a full copy of the thread.
    if let Some(node_ids) = node_ids {
        let cache_keys: Vec<_> = node_ids
            .iter()
            .map(|id| node_key(task.thread_id, &task.generation, *id))
            .collect();
        let work_keys: Vec<_> = node_ids
            .iter()
            .filter(|id| **id != task.thread_id)
            .map(|id| comment_work_key(&task.generation, *id))
            .collect();
        session
            .context
            .store
            .prune_source_generation(&session.lease, &claim.document_key, &cache_keys, &work_keys)
            .await?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_attributes_name_the_submitter_site_type_and_time_of_the_story() {
        let root = Item {
            id: 42,
            kind: "story".into(),
            by: Some("dang".into()),
            time: Some(1_700_000_000),
            score: Some(120),
            descendants: Some(85),
            title: Some("Show HN: A tiny database".into()),
            url: Some("https://www.GitHub.com/example/tiny".into()),
            ..Item::default()
        };
        let attributes = thread_attributes(&root, "Show HN: A tiny database", "fetched");
        assert_eq!(attributes["submitter"], "dang");
        assert_eq!(attributes["thread_created_at"], 1_700_000_000);
        assert_eq!(attributes["domain"], "github.com");
        assert_eq!(attributes["story_type"], "show_hn");
        assert_eq!(attributes["descendants"], 85);
        assert_eq!(attributes["article_status"], "fetched");

        let text_post = Item {
            title: Some("What are you working on?".into()),
            url: None,
            descendants: None,
            ..root
        };
        let attributes = thread_attributes(&text_post, "What are you working on?", "not_linked");
        assert_eq!(attributes["domain"], "");
        assert_eq!(attributes["story_type"], "story");
        assert_eq!(attributes["descendants"], 0);
    }

    #[test]
    fn each_comment_is_chunked_alone_and_every_chunk_names_its_thread() {
        let embedding =
            serde_json::from_value(json!({"model":"text-embedding-3-small","dimensions":256}))
                .unwrap();
        let root = Item {
            id: 1,
            kind: "story".into(),
            title: Some("SQLite WAL mode".into()),
            url: Some("https://example.org/wal".into()),
            ..Item::default()
        };
        let comment = |id: u64, text: String| Item {
            id,
            kind: "comment".into(),
            parent: Some(1),
            text: Some(text),
            ..Item::default()
        };
        let long = (0..400)
            .map(|n| format!("Sentence {n} about checkpoints."))
            .collect::<Vec<_>>()
            .join("<p>");
        let comments = [
            (comment(2, "Alpha reply.".into()), 1),
            (comment(3, long), 1),
            (comment(4, "Omega reply.".into()), 2),
        ];
        let chunks = thread_chunks(&embedding, &root, &comments, None).unwrap();
        // A link story without post text has no submission row; comment 3 needs several chunks.
        assert!(chunks.len() > 3);
        assert!(chunks.iter().all(|c| c.attributes["kind"] == "comment"));
        let header = "Comment on \"SQLite WAL mode\" (Hacker News)\n\n";
        for chunk in &chunks {
            let offset = chunk.attributes["body_offset"].as_u64().unwrap() as usize;
            assert_eq!(&chunk.text[..offset], header);
            let body = &chunk.text[offset..];
            match chunk.attributes["item_id"].as_u64().unwrap() {
                2 => assert_eq!(body, "Alpha reply."),
                4 => assert_eq!(body, "Omega reply."),
                3 => assert!(!body.contains("Alpha") && !body.contains("Omega")),
                other => panic!("unexpected item {other}"),
            }
        }
    }
}
