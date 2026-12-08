//! GitHub collection CLI validation uses the real executable without network access.
use std::process::Command;

#[test]
fn github_collection_enforces_operator_prerequisites() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("platform.json");
    std::fs::write(
        &path,
        include_str!("../../../config/knowledge-platform.example.json"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_github-collection"))
            .env_clear()
            .arg("--root")
            .arg(root.path())
            .args(args)
            .output()
            .unwrap()
    };
    // Trending subcommand requires --execute or --discover-only
    let unapproved = run(&[
        "trending",
        "--kb-config",
        path.to_str().unwrap(),
        "--target-id",
        "approved-generation",
    ]);
    assert!(!unapproved.status.success());
    assert!(
        String::from_utf8_lossy(&unapproved.stderr)
            .contains("github_publication_requires_execute_no_work_started")
    );
    // Discover-only still validates the KB config
    let disabled = run(&[
        "trending",
        "--kb-config",
        path.to_str().unwrap(),
        "--target-id",
        "approved-generation",
        "--discover-only",
    ]);
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("Configured KB missing/disabled"));
    // A public GitHub discovery flag must not activate a disabled acquisition policy.
    assert!(!root.path().join("tmp/github-postgres").exists());
}

#[test]
fn backfill_needs_an_explicit_target_and_a_github_token() {
    let root = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_github-collection"))
            .env_clear()
            .arg("--root")
            .arg(root.path())
            .args(args)
            .output()
            .unwrap()
    };
    let untargeted = run(&["backfill", "--dry-run"]);
    assert!(!untargeted.status.success());
    assert!(String::from_utf8_lossy(&untargeted.stderr).contains("--target-id"));
    // A dry run needs only GITHUB_TOKEN; it never asks for database or provider keys.
    let tokenless = run(&[
        "backfill",
        "--dry-run",
        "--kb-config",
        "platform.json",
        "--target-id",
        "github-te3small-256-v1",
    ]);
    assert!(!tokenless.status.success());
    let stderr = String::from_utf8_lossy(&tokenless.stderr);
    assert!(stderr.contains("GITHUB_TOKEN required"), "{stderr}");
    assert!(!stderr.contains("DATABASE_URL"));
}
