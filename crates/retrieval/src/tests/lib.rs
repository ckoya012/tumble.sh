use super::*;
#[test]
fn canonical_source_urls_preserve_document_ids() {
    assert_eq!(
        normalize_url("https://example.org/a/?utm_source=hn#part"),
        "https://example.org/a"
    );
    assert_eq!(
        normalize_url("https://example.org/a/?id=1&utm_source=hn"),
        normalize_url("https://example.org/a?id=1")
    );
    assert_ne!(
        normalize_url("https://example.org/?id=1"),
        normalize_url("https://example.org/?id=2")
    );
}
