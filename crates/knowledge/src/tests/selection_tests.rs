use super::*;

#[tokio::test]
async fn selected_sources_return_distinct_provider_snapshots() {
    use super::search_fixture::SearchFixture;
    use std::sync::Arc;
    let fixture = |provider: &str, id: &str| {
        Arc::new(SearchFixture {
            points: vec![serde_json::json!({"id":id,"score":0.8,"payload":{
                "document_id":id,"source":provider,
                "hn_id":if provider=="hacker_news" {Some(42)} else {None},
                "title":format!("Article {id}"),"article_url":format!("https://example.org/{id}"),
                "linked_article_fetched":true,"chunk_text":"An extracted passage explaining the background of international trade."
            }})],
            ..Default::default()
        }) as Arc<dyn KnowledgeSearch>
    };
    let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
    let foreign = SearchFixture {
        // A point that names another knowledge base is not this source's evidence.
        points: vec![
            serde_json::json!({"id":"x","score":0.9,"payload":{"source":"hacker_news","hn_id":7,"title":"Foreign","article_url":"https://example.org/foreign","chunk_text":"international trade"}}),
        ],
        queries: queries.clone(),
        ..Default::default()
    };
    let client = KnowledgeClient::from_sources([
        ("hacker_news".into(), fixture("hacker_news", "hn")),
        ("archive".into(), fixture("archive", "archive")),
        (
            "other".into(),
            Arc::new(foreign) as Arc<dyn KnowledgeSearch>,
        ),
    ])
    .unwrap();
    let selection: KnowledgeBase =
        serde_json::from_value(serde_json::json!(["archive", "hacker_news", "other"])).unwrap();
    let llm = LlmClient::new(None, "http://127.0.0.1:1".into(), "unused".into());
    let sources = client
        .retrieve_selected(&selection, &llm, "international trade", None)
        .await
        .unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].provider, "archive");
    assert_eq!(sources[1].provider, "hacker_news");
    assert_eq!(sources[1].number, 2);
    assert!(sources[0].metadata.get("hn_id").is_none());
    assert!(serde_json::to_vec(&sources).unwrap().len() <= EVIDENCE_TOKEN_BUDGET);
    assert_eq!(queries.lock().unwrap().as_slice(), ["international trade"]);
}

#[test]
fn multiple_sources_are_canonical_and_reject_malformed_or_duplicate_ids() {
    let selection: KnowledgeBase =
        serde_json::from_value(serde_json::json!(["hacker_news", "archive"])).unwrap();
    assert_eq!(selection.ids(), vec!["archive", "hacker_news"]);
    assert_eq!(
        serde_json::to_value(&selection).unwrap(),
        serde_json::json!(["archive", "hacker_news"])
    );
    assert_eq!(selection.storage_value(), "[\"archive\",\"hacker_news\"]");
    assert_eq!(
        serde_json::from_str::<KnowledgeBase>("[]").unwrap(),
        KnowledgeBase::General
    );
    for json in [
        "[\"invalid-id\"]",
        "[\"archive\",\"archive\"]",
        "[\"general\"]",
    ] {
        assert!(serde_json::from_str::<KnowledgeBase>(json).is_err());
    }
    assert!(!KnowledgeClient::disabled().supports(&selection));
    assert!(KnowledgeClient::disabled().supports(&KnowledgeBase::General));
}

#[test]
fn readme_citations_keep_repository_revision_and_saved_snapshot_without_fake_publication() {
    let point = serde_json::json!({"score":0.8,"payload":{
        "source":"github_trending", "source_id":"123", "title":"example/project",
        "linked_article_fetched":true, "article_url":"https://github.com/example/project",
        "chunk_text":"# README\n\nAn explanation from the repository README, not the code tree.",
        "source_metadata":{"repository":"example/project","readme_sha":"a".repeat(40),"readme_path":"README.md","content_kind":"github_readme"},
        "source_observation":{"snapshot_at":"2026-01-01T00:00:00Z","trending_rank":1}
    }});
    let sources = sources_for(&[point], "repository");
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].metadata["repository"], "example/project");
    assert_eq!(sources[0].metadata["snapshot"]["trending_rank"], 1);
    assert_eq!(sources[0].metadata["readme_sha"], "a".repeat(40));
    assert!(sources[0].metadata["published_at"].is_null());
    assert!(sources[0].metadata.get("hn_id").is_none());
    assert!(serde_json::to_vec(&sources).unwrap().len() <= EVIDENCE_TOKEN_BUDGET);
}

#[test]
fn archive_evidence_has_provider_dates_categories_and_no_hn_identity() {
    let point = serde_json::json!({"score":0.8,"payload":{
        "source":"archive", "source_id":"stable-key", "categories":["World"],
        "article_published_at":"2026-11-14T10:00:00Z", "linked_article_fetched":true,
        "title":"World story", "article_url":"https://example.org/archive/story",
        "chunk_text":"A saved article passage about international trade."
    }});
    let result = sources_for(&[point], "trade");
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].provider, "archive");
    assert_eq!(
        result[0].metadata["categories"],
        serde_json::json!(["World"])
    );
    assert_eq!(result[0].discussion_url(), "");
    assert!(result[0].metadata.get("hn_id").is_none());
}

#[test]
fn selection_round_trips() {
    let policy: KnowledgeBase = serde_json::from_str("\"hacker_news\"").unwrap();
    assert_eq!(policy, KnowledgeBase::HackerNews);
    assert_eq!(serde_json::to_value(policy).unwrap(), "hacker_news");
    assert!(serde_json::from_str::<KnowledgeBase>("\"unknown\"").is_err());
}

#[test]
fn comments_of_one_thread_share_one_discussion_source() {
    let comment = |id: u64, text: &str| {
        serde_json::json!({"id":id,"score":0.7,"payload":{
            "source":"hacker_news","hn_id":42,"kind":"comment","title":"HN discussion: SQLite WAL",
            "resolved_article_url":"https://news.ycombinator.com/item?id=42","chunk_text":text
        }})
    };
    let points = select_candidates(vec![
        comment(1, "WAL mode fixed our lock contention."),
        comment(2, "Checkpoint starvation is the catch with WAL."),
    ]);
    let result = sources_for(&points, "sqlite wal lock checkpoint");
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].title, "HN discussion: SQLite WAL");
    assert_eq!(
        result[0].article_url,
        "https://news.ycombinator.com/item?id=42"
    );
    assert!(result[0].excerpt.contains("lock contention"));
    assert!(result[0].excerpt.contains("Checkpoint starvation"));
}
