use super::search_fixture::SearchFixture;
use super::*;
use std::sync::Arc;

#[test]
fn source_composition_rejects_invalid_and_duplicate_identities() {
    let source = || Arc::new(SearchFixture::default()) as Arc<dyn KnowledgeSearch>;
    for id in ["general", "../other", "", "invalid-id"] {
        assert!(KnowledgeClient::from_sources([(id.into(), source())]).is_err());
    }
    assert!(
        KnowledgeClient::from_sources(
            [("archive".into(), source()), ("archive".into(), source()),]
        )
        .is_err()
    );
}

#[test]
fn display_catalog_without_operational_configuration_cannot_activate_search() {
    let catalog = tumble_catalog::KnowledgeCatalog::load_catalog(None).unwrap();
    let client = KnowledgeClient::from_catalog(&catalog);
    assert!(!client.is_configured());
    assert!(client.supports(&KnowledgeBase::General));
    assert!(!client.supports(&KnowledgeBase::HackerNews));
}

#[tokio::test]
async fn suggestions_report_disabled_or_unavailable_without_fabricating_items() {
    assert_eq!(
        KnowledgeClient::disabled().suggestions().await.status,
        "disabled"
    );
    let fixture = Arc::new(SearchFixture::default());
    let client = KnowledgeClient::from_sources([(
        "hacker_news".into(),
        fixture.clone() as Arc<dyn KnowledgeSearch>,
    )])
    .unwrap();
    // The fixture has no article discovery, so the feed reports unavailable with no items.
    let report = client.suggestions().await;
    assert_eq!(report.status, "unavailable");
    assert!(report.items.is_empty());
    assert!(fixture.queries.lock().unwrap().is_empty());
}
