//! Real offline summary CLI: percentiles, no private log fields, and input/report preservation.
use std::{fs, process::Command};

fn summarize(root: &std::path::Path, output: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tumble-ops"))
        .args([
            "--root",
            root.to_str().unwrap(),
            "latency-summary",
            "--log",
            "timings.log",
            "--output",
            output,
        ])
        .env("KB_CONFIG_PATH", "missing-operational-config")
        .env("DATABASE_URL", "not-a-database")
        .output()
        .unwrap()
}

#[test]
fn numeric_report_has_nearest_rank_percentiles_no_private_fields_and_private_output() {
    let root = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let log: String = (1..=10).map(|n| format!("\x1b[32mstage=\"context_reads\"\x1b[0m elapsed_ms={n} request_id=private-id prompt=private-prompt\n")).collect();
    fs::write(root.path().join("timings.log"), log).unwrap();
    let result = summarize(root.path(), "summary.json");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let raw = fs::read_to_string(root.path().join("summary.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        value,
        serde_json::json!([{"stage":"context_reads","samples":10,"p50_ms":5.0,"p95_ms":10.0}])
    );
    assert!(!raw.contains("private"));
    assert!(!String::from_utf8_lossy(&result.stdout).contains("private"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.path()).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(root.path().join("summary.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn invalid_timings_are_ignored_and_stages_are_sorted_without_cross_stage_samples() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("timings.log"), "no timing\nstage=\"x\" elapsed_ms=-1\nstage=\"x\" elapsed_ms=1e999\nstage=\"x\" elapsed_ms=.\nstage=\"x\" elapsed_ms=NaN\nstage=\"x\" elapsed_ms=1garbage\nstage=\"z\" elapsed_ms=3\nstage=\"a\" elapsed_ms=0\n").unwrap();
    assert!(summarize(root.path(), "summary.json").status.success());
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join("summary.json")).unwrap()).unwrap();
    assert_eq!(
        value,
        serde_json::json!([
            {"stage":"a","samples":1,"p50_ms":0.0,"p95_ms":0.0},
            {"stage":"z","samples":1,"p50_ms":3.0,"p95_ms":3.0}
        ])
    );
}

#[test]
fn input_aliases_are_rejected_and_failed_reads_preserve_the_previous_report() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("timings.log");
    let original = "stage=\"safe\" elapsed_ms=1\n";
    fs::write(&source, original).unwrap();
    assert!(!summarize(root.path(), "timings.log").status.success());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&source, root.path().join("alias.json")).unwrap();
        assert!(!summarize(root.path(), "alias.json").status.success());
        fs::hard_link(&source, root.path().join("hard-link.json")).unwrap();
        assert!(!summarize(root.path(), "hard-link.json").status.success());
    }
    assert_eq!(fs::read_to_string(&source).unwrap(), original);
    fs::write(root.path().join("summary.json"), "previous report").unwrap();
    fs::write(source, [0xff]).unwrap();
    assert!(!summarize(root.path(), "summary.json").status.success());
    assert_eq!(
        fs::read_to_string(root.path().join("summary.json")).unwrap(),
        "previous report"
    );
}
