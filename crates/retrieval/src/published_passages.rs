//! Decode published Turbopuffer wire layouts into bounded, source-checked citation passages.
use serde_json::{Value, json};
use tumble_catalog::EmbeddingSettings;

/// The passage body of a stored chunk: the text after its context header. `body_offset` is
/// untrusted, so an offset that is missing, out of range or inside a character keeps the whole
/// text (rows written before headers existed have none).
fn chunk_body<'a>(text: &'a str, body_offset: &Value) -> &'a str {
    body_offset
        .as_u64()
        .and_then(|offset| usize::try_from(offset).ok())
        .and_then(|offset| text.get(offset..))
        .filter(|body| !body.trim().is_empty())
        .unwrap_or(text)
}

/// Missing/unsupported rows are not evidence; source identity never comes from untrusted metadata alone.
pub(crate) fn published_passage(
    row: &Value,
    source_id: &str,
    embedding: &EmbeddingSettings,
    score: f64,
) -> Option<Value> {
    if !score.is_finite() || row["id"].as_str() == Some("pipeline-config") {
        return None;
    }
    let text = row["text"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 1024 * 1024 && !s.contains('\0'))?;
    let payload = if row["schema_version"] == "hn_threads_v1" {
        if !row["embedding_model"]
            .as_str()?
            .eq_ignore_ascii_case(&embedding.model)
            || row["embedding_provider"].as_str()? != embedding.provider
            || row["provider_precision"].as_str()? != embedding.precision
        {
            return None;
        }
        let id = row["thread_id"].as_u64().filter(|n| *n > 0)?;
        let discussion_url = format!("https://news.ycombinator.com/item?id={id}");
        // Comments and post text form one "discussion" document per thread, cited by the thread
        // link, so a thread's comments share one source instead of each taking a document slot.
        let (title, url) = match row["kind"].as_str()? {
            "article" => (
                row["title"].as_str()?.to_owned(),
                row["url"].as_str()?.to_owned(),
            ),
            // Rows written before context headers include a title-only `submission` for every
            // link story; it matches questions well and carries no evidence. Only post text
            // written with a header (`body_offset`) is evidence.
            "submission" if row["body_offset"].as_u64().is_none() => return None,
            "comment" | "submission" => (
                format!("HN discussion: {}", row["title"].as_str()?),
                discussion_url.clone(),
            ),
            _ => return None,
        };
        json!({"source":source_id,"hn_id":id,"source_id":id.to_string(),"title":title,"kind":row["kind"],
            "article_url":url,"resolved_article_url":url,"discussion_url":discussion_url,
            "chunk_text":chunk_body(text, &row["body_offset"]),"chunk_index":row["chunk_index"],"chunk_count":row["chunk_count"],
            "embedding_model":embedding.model,"document_id":format!("thread:{id}"),
            "hn_created_at_unix":row["created_at"],"source_created_at_unix":row["created_at"],"points":row["score"]})
    } else {
        if row["source_id"].as_str()? != source_id {
            return None;
        }
        let raw = row["metadata_json"].as_str().filter(|s| s.len() <= 65536)?;
        let metadata: Value = serde_json::from_str(raw).ok()?;
        if !metadata.is_object()
            || metadata
                .get("source")
                .is_some_and(|s| s.as_str() != Some(source_id))
        {
            return None;
        }
        let url = metadata["resolved_article_url"]
            .as_str()
            .or(metadata["article_url"].as_str())
            .or(metadata["url"].as_str())?;
        let collected = metadata["collected_at"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp())
            .filter(|n| *n >= 0);
        json!({"source":source_id,"source_id":row["document_key"],"document_id":row["document_key"],"document_revision":row["revision"],
            "title":metadata["title"],"article_title":metadata["title"],"article_url":url,"resolved_article_url":url,
            "chunk_text":chunk_body(text, &metadata["body_offset"]),"chunk_index":metadata["chunk_index"],"chunk_count":metadata["chunk_count"],
            "source_metadata":metadata["source_metadata"],"source_observation":metadata["source_observation"],
            "source_created_at_unix":metadata["source_created_at_unix"].as_i64().or(collected),
            "article_published_at":metadata["article_published_at"].as_str().or(metadata["published_at"].as_str()),"categories":metadata["categories"]})
    };
    let title = payload["title"].as_str().filter(|s| {
        !s.trim().is_empty() && s.chars().count() <= 300 && !s.chars().any(char::is_control)
    })?;
    if title.is_empty() || !safe_passage_url(payload["resolved_article_url"].as_str()?) {
        return None;
    }
    let id = row["id"].clone();
    if !id.is_string() && id.as_u64().is_none() {
        return None;
    }
    Some(json!({"id":id,"score":score,"payload":payload}))
}
fn safe_passage_url(value: &str) -> bool {
    if value.len() > 2048 {
        return false;
    }
    reqwest::Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn embedding() -> EmbeddingSettings {
        EmbeddingSettings::new("text-embedding-3-small", 256)
    }
    #[test]
    fn flat_article_rows_keep_hn_citations_and_reject_foreign_models_or_metadata_markers() {
        let row = json!({"id":"chunk","schema_version":"hn_threads_v1","embedding_model":"Text-Embedding-3-Small","embedding_provider":"openai","provider_precision":"fp32","thread_id":42,"kind":"article","title":"Article","text":"Article passage","url":"https://example.org/article","article_status":"fetched","chunk_index":0,"created_at":100});
        let point = published_passage(&row, "custom_hn", &embedding(), 0.8).unwrap();
        assert_eq!(point["payload"]["source"], "custom_hn");
        assert_eq!(point["payload"]["hn_id"], 42);
        assert_eq!(
            point["payload"]["discussion_url"],
            "https://news.ycombinator.com/item?id=42"
        );
        assert_eq!(point["payload"]["chunk_text"], "Article passage");
        for (key, value) in [
            ("embedding_model", json!("another-model")),
            ("id", json!("pipeline-config")),
            ("kind", json!("pollopt")),
            ("url", json!("https://user:password@example.org/article")),
        ] {
            let mut changed = row.clone();
            changed[key] = value;
            assert!(published_passage(&changed, "custom_hn", &embedding(), 0.8).is_none());
        }
    }
    #[test]
    fn hn_comments_form_one_thread_discussion_source_without_their_context_header() {
        let header = "Comment on \"SQLite WAL\" (Hacker News)\n\n";
        let row = json!({"id":"c","schema_version":"hn_threads_v1","embedding_model":"text-embedding-3-small","embedding_provider":"openai","provider_precision":"fp32","thread_id":42,"kind":"comment","title":"SQLite WAL","text":format!("{header}WAL fixed our locks."),"url":"https://news.ycombinator.com/item?id=77","body_offset":header.len(),"created_at":100});
        let payload = &published_passage(&row, "hn", &embedding(), 0.8).unwrap()["payload"];
        assert_eq!(payload["title"], "HN discussion: SQLite WAL");
        assert_eq!(
            payload["resolved_article_url"],
            "https://news.ycombinator.com/item?id=42"
        );
        assert_eq!(payload["kind"], "comment");
        assert_eq!(payload["chunk_text"], "WAL fixed our locks.");
        // An untrusted offset that is out of range or inside a character keeps the whole text.
        for offset in [json!(10_000), json!(header.len() + 100), json!("x")] {
            let mut changed = row.clone();
            changed["body_offset"] = offset;
            let point = published_passage(&changed, "hn", &embedding(), 0.8).unwrap();
            assert!(
                point["payload"]["chunk_text"]
                    .as_str()
                    .unwrap()
                    .starts_with("Comment on")
            );
        }
        let mut unicode = row.clone();
        unicode["text"] = json!("猫猫 body");
        unicode["body_offset"] = json!(1);
        let point = published_passage(&unicode, "hn", &embedding(), 0.8).unwrap();
        assert_eq!(point["payload"]["chunk_text"], "猫猫 body");
    }
    #[test]
    fn legacy_title_only_submissions_are_not_evidence() {
        let mut row = json!({"id":"s","schema_version":"hn_threads_v1","embedding_model":"text-embedding-3-small","embedding_provider":"openai","provider_precision":"fp32","thread_id":42,"kind":"submission","title":"SQLite WAL","text":"SQLite WAL","created_at":100});
        assert!(published_passage(&row, "hn", &embedding(), 0.9).is_none());
        row["text"] = json!("SQLite WAL\n\nAsk HN: how do you tune checkpoints?");
        row["body_offset"] = json!("SQLite WAL\n\n".len());
        let point = published_passage(&row, "hn", &embedding(), 0.9).unwrap();
        assert_eq!(
            point["payload"]["chunk_text"],
            "Ask HN: how do you tune checkpoints?"
        );
    }
    #[test]
    fn normalized_rows_validate_source_and_preserve_collected_not_invented_publication_dates() {
        let mut row = json!({"id":"chunk","source_id":"custom_archive","document_key":"owner/repo","revision":"r1","text":"README passage","metadata_json":json!({"source":"custom_archive","title":"Owner/Repo","url":"https://github.com/owner/repo","collected_at":"2026-01-01T00:00:00Z","source_metadata":{"repository":"owner/repo"}}).to_string()});
        let point = published_passage(&row, "custom_archive", &embedding(), 0.9).unwrap();
        assert_eq!(point["payload"]["source_created_at_unix"], 1767225600i64);
        assert!(point["payload"]["article_published_at"].is_null());
        assert_eq!(
            point["payload"]["source_metadata"]["repository"],
            "owner/repo"
        );
        assert!(published_passage(&row, "another_archive", &embedding(), 0.9).is_none());
        row["metadata_json"] = json!("not-json");
        assert!(published_passage(&row, "custom_archive", &embedding(), 0.9).is_none());
    }
}
