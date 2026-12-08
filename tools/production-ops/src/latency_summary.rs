//! Summarize numeric timing stages only; never copy arbitrary log fields into reports.
use crate::{OpsResult, operator_io::operator_path};
use clap::Args;
use regex::Regex;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};

static ANSI_ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
static STAGE_FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bstage="([a-z0-9_]+)""#).unwrap());
static ELAPSED_FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\belapsed_ms=([0-9.eE+-]+)(?:\s|$)").unwrap());

#[derive(Args)]
pub struct LatencySummaryArgs {
    #[arg(long, default_value = "tmp/conversation-latency/api-stages.log")]
    log: PathBuf,
    #[arg(long, default_value = "tmp/conversation-latency/api-summary.json")]
    output: PathBuf,
}

#[derive(Debug, Serialize, PartialEq)]
struct StageSummary {
    stage: String,
    samples: usize,
    p50_ms: f64,
    p95_ms: f64,
}

fn summarize_timings(reader: impl BufRead) -> OpsResult<Vec<StageSummary>> {
    let mut samples = BTreeMap::<String, Vec<f64>>::new();
    for line in reader.lines() {
        let line = line.map_err(|_| "latency_summary_log_unreadable")?;
        let clean = ANSI_ESCAPE.replace_all(&line, "");
        let (Some(stage), Some(elapsed)) =
            (STAGE_FIELD.captures(&clean), ELAPSED_FIELD.captures(&clean))
        else {
            continue;
        };
        let Ok(value) = elapsed[1].parse::<f64>() else {
            continue;
        };
        if value.is_finite() && value >= 0.0 {
            samples.entry(stage[1].to_owned()).or_default().push(value);
        }
    }
    Ok(samples
        .into_iter()
        .map(|(stage, mut values)| {
            values.sort_by(f64::total_cmp);
            let rank =
                |percent: u128| ((values.len() as u128 * percent).div_ceil(100) - 1) as usize;
            StageSummary {
                stage,
                samples: values.len(),
                p50_ms: values[rank(50)],
                p95_ms: values[rank(95)],
            }
        })
        .collect())
}

/// Publish nearest-rank p50/p95 JSON offline; never overwrite the input or change parent permissions.
pub fn summarize_latency(root: &Path, args: LatencySummaryArgs) -> OpsResult<()> {
    let input = operator_path(root, &args.log);
    let output = operator_path(root, &args.output);
    let file = File::open(&input).map_err(|_| "latency_summary_log_unreadable")?;
    if input == output || same_file(&file, &output)? {
        return Err("latency_summary_output_cannot_overwrite_log".into());
    }
    let summary = summarize_timings(BufReader::new(file))?;
    let parent = output
        .parent()
        .ok_or("latency_summary_output_missing_parent")?;
    fs::create_dir_all(parent).map_err(|_| "latency_summary_output_unavailable")?;
    // The operator checkpoint helper tightens existing directories; a report must not chmod its parent.
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| "latency_summary_output_unavailable")?;
    serde_json::to_writer_pretty(&mut temporary, &summary)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(&output)
        .map_err(|_| "latency_summary_output_replace_failed")?;
    File::open(parent)?.sync_all()?;
    println!("Summarized {} timing stages", summary.len());
    Ok(())
}

fn same_file(input: &File, output: &Path) -> OpsResult<bool> {
    let metadata = match fs::metadata(output) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("latency_summary_output_unavailable".into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let source = input.metadata()?;
        Ok(source.dev() == metadata.dev() && source.ino() == metadata.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (input, metadata);
        Ok(false)
    }
}
