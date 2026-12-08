use super::*;
#[test]
fn ships_hn_and_an_opt_in_readme_source() {
    let catalog = KnowledgeCatalog::load_catalog(None).unwrap();
    let definitions = catalog.definitions();
    let enabled = |id| {
        definitions
            .iter()
            .find(|d| d.id == id)
            .unwrap()
            .enabled_by_default
    };
    assert!(enabled("hacker_news"));
    assert!(!enabled("github_trending"));
    assert_eq!(definitions[0].id, "hacker_news");
}
#[test]
fn validates_multiple_definitions_without_shipping_sample_sources() {
    let catalog = KnowledgeCatalog::load_catalog(None).unwrap();
    let mut rows = serde_json::json!([catalog.definitions()[0]]);
    let mut other = rows[0].clone();
    other["id"] = "archive".into();
    rows.as_array_mut().unwrap().push(other);
    assert_eq!(parse(&rows.to_string()).unwrap().len(), 2);
    rows[1]["id"] = rows[0]["id"].clone();
    assert!(parse(&rows.to_string()).is_err());
    assert!(parse("[]").is_err());
    rows.as_array_mut().unwrap().pop();
    rows[0]["unexpected"] = true.into();
    assert!(parse(&rows.to_string()).is_err());
}
