use super::*;

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from([&["hn-collection"], args].concat())
}

#[test]
fn ingestion_commands_follow_the_github_collection_format() {
    let cli = parse(&[
        "--root",
        "/srv",
        "incremental",
        "--kb-config",
        "platform.json",
        "--target-id",
        "hn-te3small-256-v1",
    ])
    .unwrap();
    assert_eq!(cli.root, PathBuf::from("/srv"));
    let Command::Incremental {
        target,
        batch_size,
        dry_run,
        ..
    } = cli.command
    else {
        panic!("incremental expected");
    };
    assert_eq!(batch_size, 1000);
    assert_eq!(target.kb, "hacker_news");
    assert_eq!(target.target_id, "hn-te3small-256-v1");
    assert_eq!(target.kb_config, Some(PathBuf::from("platform.json")));
    assert!(!dry_run);

    // --kb-config may come from KB_CONFIG_PATH; --target-id is always explicit.
    assert!(parse(&["report", "--target-id", "hn-te3small-256-v1"]).is_ok());
    assert!(parse(&["report"]).is_err());
    assert!(parse(&["incremental", "--target-id", "t", "--dry-run"]).is_ok());
}

#[test]
fn backfill_stop_time_is_an_rfc3339_deadline() {
    let cli = parse(&[
        "backfill",
        "--target-id",
        "hn-te3small-256-v1",
        "--stop-at",
        "2026-01-01T10:55:00Z",
    ])
    .unwrap();
    let Command::Backfill { stop_at, .. } = cli.command else {
        panic!("backfill expected");
    };
    assert_eq!(stop_at.unwrap().to_rfc3339(), "2026-01-01T10:55:00+00:00");
    // Offsets are normalized to UTC.
    let cli = parse(&[
        "backfill",
        "--target-id",
        "t",
        "--stop-at",
        "2026-01-01T12:55:00+02:00",
    ])
    .unwrap();
    let Command::Backfill { stop_at, .. } = cli.command else {
        panic!("backfill expected");
    };
    assert_eq!(stop_at.unwrap().to_rfc3339(), "2026-01-01T10:55:00+00:00");
    for bad in ["10:55", "2026-01-01", "tomorrow"] {
        assert!(
            parse(&["backfill", "--target-id", "t", "--stop-at", bad]).is_err(),
            "{bad}"
        );
    }
    // Incremental always runs until caught up.
    assert!(
        parse(&[
            "incremental",
            "--target-id",
            "t",
            "--stop-at",
            "2026-01-01T10:55:00Z"
        ])
        .is_err()
    );
}

#[test]
fn batch_size_is_bounded_on_both_ingestion_commands() {
    for command in ["incremental", "backfill"] {
        let cli = parse(&[command, "--target-id", "t", "--batch-size", "250"]).unwrap();
        let (Command::Incremental { batch_size, .. } | Command::Backfill { batch_size, .. }) =
            cli.command
        else {
            panic!("{command} expected");
        };
        assert_eq!(batch_size, 250);
        for bad in ["0", "100001", "-1", "many"] {
            assert!(
                parse(&[command, "--target-id", "t", "--batch-size", bad]).is_err(),
                "{command} --batch-size {bad}"
            );
        }
    }
}

#[test]
fn no_ingestion_command_accepts_a_limit() {
    for command in ["incremental", "backfill"] {
        for flag in [
            "--limit",
            "--max-runtime",
            "--config",
            "--env-file",
            "--hn-concurrency",
        ] {
            let error = parse(&[command, "--target-id", "t", flag, "1"]).unwrap_err();
            assert_eq!(
                error.kind(),
                clap::error::ErrorKind::UnknownArgument,
                "{command} {flag}"
            );
        }
    }
}

#[test]
fn primary_ingest_is_postgres_and_old_sqlite_flags_cannot_silently_fall_back() {
    let command = parse(&[
        "ingest",
        "--config",
        "config.json",
        "--kb",
        "custom",
        "--target-id",
        "one",
        "--input",
        "input.jsonl",
    ])
    .unwrap()
    .command;
    assert!(matches!(command, Command::PostgresIngest { .. }));
    assert!(
        parse(&[
            "ingest",
            "--input",
            "input.jsonl",
            "--state",
            "archive.sqlite3"
        ])
        .is_err()
    );
}

#[test]
fn retired_commands_are_rejected() {
    for name in [
        "turbo",
        "exhaustive",
        "pilot",
        "handoff-import",
        "legacy-ingest",
        "legacy-report",
        "legacy-search",
    ] {
        // Match an unknown command, not an unrelated missing-required-argument error.
        let error = parse(&[name]).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::InvalidSubcommand,
            "{name}"
        );
    }
}

#[test]
fn hn_profile_matches_the_provisioning_profile() {
    let (entrypoint, layout) = hn::profile();
    assert_eq!(entrypoint, "hn_firebase_v1");
    assert_eq!(layout.schema(), "hn_threads_v1");
}

#[test]
fn embeddings_default_to_batch_and_sync_is_opt_in() {
    let embeddings = |args: &[&str]| match parse(args).unwrap().command {
        Command::Incremental { embeddings, .. } | Command::Backfill { embeddings, .. } => {
            embeddings
        }
        _ => panic!("ingestion command expected"),
    };
    assert_eq!(
        embeddings(&["incremental", "--target-id", "t"]),
        hn::Embeddings::Batch
    );
    assert_eq!(
        embeddings(&["backfill", "--target-id", "t"]),
        hn::Embeddings::Batch
    );
    assert_eq!(
        embeddings(&["incremental", "--target-id", "t", "--embeddings", "sync"]),
        hn::Embeddings::Sync
    );
    assert!(parse(&["incremental", "--target-id", "t", "--embeddings", "now"]).is_err());
}
