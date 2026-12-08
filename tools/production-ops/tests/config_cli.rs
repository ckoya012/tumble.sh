//! Configuration validation uses the real executable and never invokes model services.
use std::process::Command;

#[test]
fn configuration_cli_projects_public_metadata_and_enforces_operator_prerequisites() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("platform.json");
    std::fs::write(
        &path,
        include_str!("../../../config/knowledge-platform.example.json"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tumble-ops"))
            .env_clear()
            .arg("--root")
            .arg(root.path())
            .arg("--kb-config")
            .arg(&path)
            .args(args)
            .output()
            .unwrap()
    };
    let valid = run(&["validate-config"]);
    assert!(valid.status.success());
    let public: serde_json::Value = serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(public[0]["id"], "hacker_news");
    assert_eq!(public[0].as_object().unwrap().len(), 4);
    assert!(!String::from_utf8_lossy(&valid.stdout).contains("hn-example-v1"));
    // A configured catalog must not prevent Rust monitoring. Without a token it
    // records an actionable local alert and does not contact the API or providers.
    let monitored = run(&["monitor"]);
    assert!(!monitored.status.success());
    let status: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.path().join("tmp/monitoring/status.json")).unwrap(),
    )
    .unwrap();
    assert!(
        status["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|alert| alert["code"] == "monitor_token_unconfigured")
    );
    std::fs::write(&path, r#"{"secret":"must-not-be-printed"}"#).unwrap();
    let invalid = run(&["validate-config"]);
    assert!(!invalid.status.success());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("must-not-be-printed"));
}

#[test]
fn db_update_requires_confirmation_and_refuses_nonlocal_database_before_network_access() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("platform.json");
    std::fs::write(
        &path,
        include_str!("../../../config/knowledge-platform.example.json"),
    )
    .unwrap();
    let run = |confirm: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tumble-ops"));
        command
            .env_clear()
            .env(
                "LOCAL_KB_DATABASE_URL",
                "postgres://user:password@production.example/database",
            )
            .arg("--root")
            .arg(root.path())
            .arg("--kb-config")
            .arg(&path)
            .arg("--db-update");
        if confirm {
            command.arg("--confirm-local-db");
        }
        command.output().unwrap()
    };
    let unconfirmed = run(false);
    assert!(!unconfirmed.status.success());
    assert!(
        String::from_utf8_lossy(&unconfirmed.stderr)
            .contains("db_update_requires_confirm_local_db_no_work_started")
    );
    let remote = run(true);
    assert!(!remote.status.success());
    assert!(
        String::from_utf8_lossy(&remote.stderr)
            .contains("requires_explicit_loopback_postgres_database")
    );
    assert!(!String::from_utf8_lossy(&remote.stderr).contains("password"));
}

#[test]
fn provision_target_dry_run_prints_the_identity_without_a_database() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("platform.json");
    std::fs::write(
        &path,
        include_str!("../../../config/knowledge-platform.production.json"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tumble-ops"))
            .env_clear()
            .env("OPENAI_EMBEDDING_MODEL", "text-embedding-3-small")
            .arg("--root")
            .arg(root.path())
            .arg("--kb-config")
            .arg(&path)
            .arg("provision-target")
            .args(args)
            .output()
            .unwrap()
    };
    let hn = run(&["--kb", "hacker_news", "--target-id", "hn-te3small-256-v1"]);
    assert!(hn.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&hn.stdout).unwrap();
    assert_eq!(plan["namespace"], "hn-te3small-256-v1");
    assert_eq!(plan["entrypoint"], "hn_firebase_v1");
    assert_eq!(plan["max_documents"], serde_json::Value::Null);
    assert_eq!(plan["embedding"]["model"], "text-embedding-3-small");
    assert_eq!(plan["embedding"]["provider"], "openai");
    assert_eq!(plan["embedding"]["dimensions"], 256);
    assert_eq!(plan["handoff_marker"]["target_id"], "hn-te3small-256-v1");
    assert_eq!(plan["handoff_marker"]["namespace"], "hn-te3small-256-v1");

    let github = run(&[
        "--kb",
        "github_trending",
        "--target-id",
        "github-te3small-256-v1",
    ]);
    assert!(github.status.success());
    let plan: serde_json::Value = serde_json::from_slice(&github.stdout).unwrap();
    assert_eq!(plan["schema"], "normalized_documents_v1");
    assert_eq!(plan["handoff_marker"], serde_json::Value::Null);

    // --execute needs DATABASE_URL; env_clear and no .env means it stops before connecting.
    let executed = run(&[
        "--kb",
        "hacker_news",
        "--target-id",
        "hn-te3small-256-v1",
        "--execute",
    ]);
    assert!(!executed.status.success());
    assert!(
        String::from_utf8_lossy(&executed.stderr)
            .contains("provision_target_requires_database_url")
    );
    assert!(
        !run(&["--kb", "unknown", "--target-id", "x"])
            .status
            .success()
    );
}
