use super::*;
use crate::KnowledgeCatalog;
use serde_json::{Value, json};
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../config/knowledge-platform.example.json"
    ))
    .unwrap()
}
#[test]
fn file_configuration_accepts_new_kb_ids_and_projects_only_public_fields() {
    let mut config = fixture();
    config["knowledge_bases"] = json!([{
        "id":"research_archive","name":"Research archive","description":"Custom supplied documents.","enabled":true,
        "namespace":"private-research-v1","embedding":{"model":"custom/model","dimensions":256},
        "ingestion":{"adapter":"jsonl","options":{"path":"/private/source.jsonl"}},
        "discovery":{"timestamp":"published_at","rank":"published_at"},"policy":{"budget_id":"written_before_removal","max_documents":100}
    }]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("catalog.json");
    std::fs::write(&path, config.to_string()).unwrap();
    let catalog = KnowledgeCatalog::load_catalog(Some(&path)).unwrap();
    let public = serde_json::to_value(catalog.public_sources()).unwrap();
    assert_eq!(
        public,
        json!([{"id":"research_archive","name":"Research archive","description":"Custom supplied documents.","enabled":true}])
    );
    assert_eq!(
        catalog.platform_config().unwrap().knowledge_bases[0].namespace,
        "private-research-v1"
    );
}
#[test]
fn invalid_private_configuration_fails_closed_without_echoing_values() {
    let baseline = fixture();
    let mutations = [
        ("/version", json!(2)),
        ("/services/openai/api_key_env", json!("secret-token-value")),
        ("/knowledge_bases/0/embedding/dimensions", json!(0)),
        ("/knowledge_bases/0/policy/max_documents", json!(0)),
        (
            "/knowledge_bases/0/ingestion/adapter",
            json!("unsupported_feed"),
        ),
        ("/knowledge_bases/0/ingestion/options/min_score", json!(-1)),
        (
            "/knowledge_bases/0/namespace",
            json!("https://private.example/secret"),
        ),
        ("/knowledge_bases/1/id", json!("hacker_news")),
        ("/knowledge_bases/1/namespace", json!("hn-example-v1")),
        ("/knowledge_bases/0/embedding/dimensions", json!(4096)),
    ];
    for (pointer, value) in mutations {
        let mut changed = baseline.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        let error = KnowledgePlatformConfig::parse_config(changed.to_string().as_bytes())
            .err()
            .unwrap();
        assert!(!error.to_string().contains("secret"));
    }
    let mut unknown = baseline;
    unknown["literal_api_key"] = json!("must-not-appear");
    assert_eq!(
        KnowledgePlatformConfig::parse_config(unknown.to_string().as_bytes())
            .err()
            .unwrap(),
        PlatformConfigError::InvalidJson
    );
    let error = KnowledgeCatalog::load_catalog(Some(Path::new("/nonexistent/private/config")))
        .err()
        .unwrap();
    assert_eq!(error, PlatformConfigError::Unreadable);
}
#[test]
fn empty_runtime_allowlist_explicitly_disables_all_sources() {
    let mut config = fixture();
    config["knowledge_bases"] = json!([]);
    assert!(
        KnowledgePlatformConfig::parse_config(config.to_string().as_bytes())
            .unwrap()
            .knowledge_bases
            .is_empty()
    );
}
#[test]
fn omitted_document_limit_admits_without_a_limit() {
    let mut config = fixture();
    config["knowledge_bases"][0]
        .as_object_mut()
        .unwrap()
        .remove("policy");
    config["knowledge_bases"][1]["policy"] = json!({});
    let parsed = KnowledgePlatformConfig::parse_config(config.to_string().as_bytes()).unwrap();
    for kb in &parsed.knowledge_bases {
        assert_eq!(kb.policy.max_documents, None);
        assert_eq!(kb.policy.admission_limit(), i64::MAX);
    }
    config["knowledge_bases"][0]["policy"] = json!({"max_documents": 10});
    let parsed = KnowledgePlatformConfig::parse_config(config.to_string().as_bytes()).unwrap();
    assert_eq!(parsed.knowledge_bases[0].policy.admission_limit(), 10);
}
#[test]
fn production_configuration_is_valid_and_unlimited() {
    let env =
        |name: &str| (name == "OPENAI_EMBEDDING_MODEL").then(|| "text-embedding-3-small".into());
    let parsed = KnowledgePlatformConfig::parse_config_with_env(
        include_bytes!("../../../../config/knowledge-platform.production.json"),
        &env,
    )
    .unwrap();
    let namespaces: Vec<_> = parsed
        .knowledge_bases
        .iter()
        .map(|kb| {
            (
                kb.id.as_str(),
                kb.namespace.as_str(),
                kb.policy.max_documents,
                kb.embedding.model.as_str(),
                kb.embedding.dimensions,
            )
        })
        .collect();
    assert_eq!(
        namespaces,
        [
            (
                "hacker_news",
                "hn-te3small-256-v1",
                None,
                "text-embedding-3-small",
                256
            ),
            (
                "github_trending",
                "github-te3small-256-v1",
                None,
                "text-embedding-3-small",
                256
            )
        ]
    );
    assert_eq!(parsed.services.openai.api_key_env, "OPENAI_API_KEY");
}
#[test]
fn embedding_model_comes_from_the_config_or_the_named_variable() {
    let mut config = fixture();
    let embedding = &mut config["knowledge_bases"][0]["embedding"];
    assert_eq!(embedding["model"], "text-embedding-3-small");
    let parse = |config: &Value, env: EnvLookup| {
        KnowledgePlatformConfig::parse_config_with_env(config.to_string().as_bytes(), env)
    };
    let parsed = parse(&config, &|_| None).unwrap();
    let kb = &parsed.knowledge_bases[0];
    assert_eq!(
        (
            kb.embedding.provider.as_str(),
            kb.embedding.precision.as_str()
        ),
        (EMBEDDING_PROVIDER, EMBEDDING_PRECISION)
    );

    config["knowledge_bases"][0]["embedding"] = json!({"model_env":"EMBED_MODEL","dimensions":256});
    let env = |name: &str| (name == "EMBED_MODEL").then(|| " text-embedding-3-small ".into());
    let parsed = parse(&config, &env).unwrap();
    assert_eq!(
        parsed.knowledge_bases[0].embedding.model,
        "text-embedding-3-small"
    );
    assert_eq!(
        parsed.knowledge_bases[0].embedding.model_env(),
        Some("EMBED_MODEL")
    );
    assert_eq!(
        parse(&config, &|_| None).err(),
        Some(PlatformConfigError::MissingEmbeddingModel)
    );
    assert_eq!(
        parse(&config, &|_| Some("  ".into())).err(),
        Some(PlatformConfigError::MissingEmbeddingModel)
    );
    // Exactly one of `model` and `model_env`; provider and precision are no longer settings.
    for embedding in [
        json!({"dimensions":256}),
        json!({"model":"m","model_env":"EMBED_MODEL","dimensions":256}),
        json!({"model_env":"not a variable","dimensions":256}),
    ] {
        config["knowledge_bases"][0]["embedding"] = embedding;
        assert_eq!(
            parse(&config, &env).err(),
            Some(PlatformConfigError::InvalidEmbedding)
        );
    }
    config["knowledge_bases"][0]["embedding"] =
        json!({"model":"m","provider":"Nebius","precision":"bf16","dimensions":256});
    assert_eq!(
        parse(&config, &env).err(),
        Some(PlatformConfigError::InvalidJson)
    );
}
