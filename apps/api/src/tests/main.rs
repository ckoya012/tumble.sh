//! Checks startup command parsing and cancellation without database or provider calls.

use super::*;

#[test]
fn commands_accept_server_and_bounded_usage_reports() {
    for (args, expected) in [
        (vec![], Command::Serve),
        (vec!["--usage-report"], Command::UsageReport { hours: 24 }),
        (
            vec!["--usage-report", "--hours", "1"],
            Command::UsageReport { hours: 1 },
        ),
        (
            vec!["--usage-report", "--hours", "87600"],
            Command::UsageReport { hours: 87600 },
        ),
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(parse_command(&args), Ok(expected));
    }
}

#[test]
fn unsupported_commands_and_invalid_usage_windows_are_rejected() {
    for args in [
        vec!["--unknown"],
        vec!["--usage-report", "--hours"],
        vec!["--usage-report", "--hours", "0"],
        vec!["--usage-report", "--hours", "87601"],
        vec!["--usage-report", "--hours", "not-a-number"],
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert!(parse_command(&args).is_err());
    }
}

#[tokio::test]
async fn maintenance_exits_without_database_work_when_already_shutting_down() {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    pool.close().await;
    let state = AppState::new(
        pool.clone(),
        LlmClient::new(None, "http://localhost:1".into(), "unused".into()),
        Limits::default(),
        tumble_catalog::KnowledgeCatalog::load_catalog(None).unwrap(),
    );
    state.begin_shutdown();
    tokio::time::timeout(Duration::from_secs(1), maintain_database(pool, 0, state))
        .await
        .expect("maintenance should observe cancellation without waiting for its first tick");
}
