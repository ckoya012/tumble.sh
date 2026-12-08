use super::*;

#[test]
fn legacy_hn_snapshots_upgrade_without_losing_citations() {
    let source: Source = serde_json::from_value(serde_json::json!({
            "number": 1, "hn_id": 42, "title": "Article",
            "article_url": "https://example.org", "discussion_url": "https://news.ycombinator.com/item?id=42",
            "excerpt": "Saved evidence", "score": 0.8
        })).unwrap();
    assert_eq!(source.provider, "hacker_news");
    assert_eq!(source.metadata["hn_id"], 42);
    let wire = serde_json::to_value(&source).unwrap();
    assert!(wire.get("hn_id").is_none());
    assert!(wire.get("discussion_url").is_none());
    assert_eq!(wire["excerpt"], "Saved evidence");
    assert_eq!(wire["metadata"]["discussion_url"], source.discussion_url());
}

#[test]
fn arbitrary_provider_metadata_round_trips_without_hn_fields() {
    let wire = serde_json::json!({
        "number": 2, "provider": "pubmed", "metadata": {"pmid": "123", "study_type": "review"},
        "title": "Study", "article_url": "https://pubmed.ncbi.nlm.nih.gov/123/",
        "excerpt": "Abstract", "score": 0.7
    });
    let source: Source = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(source.discussion_url(), "");
    assert_eq!(serde_json::to_value(source).unwrap(), wire);
}
