//! Sanitized API/pilot health polling and durable alert transitions, without legacy HN SQL.
use crate::{OpsResult, operator_io::*};
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Args)]
pub struct MonitorArgs {
    #[arg(long)]
    directory: Option<PathBuf>,
    /// Optional current pilot status directory; no retired scheduler checks are performed.
    #[arg(long)]
    watchdog_directory: Option<PathBuf>,
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..))]
    watchdog_stale_seconds: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct MonitorAlert {
    component: String,
    code: String,
    severity: String,
}
fn alert(component: &str, code: &str, severity: &str) -> MonitorAlert {
    MonitorAlert {
        component: component.into(),
        code: code.into(),
        severity: severity.into(),
    }
}
fn safe_label(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 80
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}
fn finite_nonnegative(value: &Value) -> bool {
    value.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0)
}
fn sanitize_api_monitor(value: &Value) -> OpsResult<(Value, Vec<MonitorAlert>)> {
    if !matches!(
        value["status"].as_str(),
        Some("ok" | "partial" | "degraded")
    ) {
        return Err("api_monitor_shape_invalid".into());
    }
    let dependencies = value["dependencies"]
        .as_object()
        .ok_or("api_monitor_shape_invalid")?;
    if dependencies.len() > 128 {
        return Err("api_monitor_shape_invalid".into());
    }
    let signals = value["signals"]
        .as_object()
        .ok_or("api_monitor_shape_invalid")?;
    let mut clean_dependencies = serde_json::Map::new();
    for (name, probe) in dependencies {
        if !safe_label(&json!(name))
            || !safe_label(&probe["code"])
            || !matches!(
                probe["state"].as_str(),
                Some("ok" | "error" | "warning" | "unknown" | "disabled")
            )
        {
            return Err("api_monitor_shape_invalid".into());
        }
        let elapsed = probe.get("elapsed_ms").cloned().unwrap_or(json!(0));
        let status = &probe["http_status"];
        if !finite_nonnegative(&elapsed)
            || !status.is_null() && !status.as_u64().is_some_and(|n| (100..=599).contains(&n))
        {
            return Err("api_monitor_shape_invalid".into());
        }
        clean_dependencies.insert(name.clone(),json!({"state":probe["state"],"code":probe["code"],"elapsed_ms":elapsed,"http_status":status}));
    }
    let mut clean_signals =
        json!({"per_process":true,"samples_bounded":true,"stages":[],"outcomes":[]});
    for (group, labels, numbers) in [
        (
            "stages",
            &["stage"][..],
            &["samples", "p50_ms", "p95_ms"][..],
        ),
        (
            "outcomes",
            &["component", "outcome"][..],
            &["recent_samples", "since_process_start"][..],
        ),
    ] {
        let empty = Vec::new();
        let rows = match signals.get(group) {
            Some(value) => value.as_array().ok_or("api_monitor_shape_invalid")?,
            None => &empty,
        };
        for row in rows.iter().take(64) {
            let mut clean = serde_json::Map::new();
            for key in labels {
                if !safe_label(&row[key]) {
                    return Err("api_monitor_shape_invalid".into());
                }
                clean.insert((*key).into(), row[key].clone());
            }
            for key in numbers {
                if !finite_nonnegative(&row[key])
                    || group == "outcomes" && row[key].as_u64().is_none()
                {
                    return Err("api_monitor_shape_invalid".into());
                }
                clean.insert((*key).into(), row[key].clone());
            }
            clean_signals[group]
                .as_array_mut()
                .unwrap()
                .push(Value::Object(clean));
        }
    }
    let mut alerts = Vec::new();
    if let Some(raw) = value.get("alerts") {
        for row in raw
            .as_array()
            .ok_or("api_monitor_shape_invalid")?
            .iter()
            .take(128)
        {
            if !safe_label(&row["component"])
                || !safe_label(&row["code"])
                || !matches!(row["severity"].as_str(), Some("warning" | "error"))
            {
                return Err("api_monitor_shape_invalid".into());
            }
            alerts.push(
                serde_json::from_value(row.clone()).map_err(|_| "api_monitor_shape_invalid")?,
            );
        }
    }
    let mut usage = json!({"state":"unavailable"});
    if value["usage_last_24h"]["state"] == "ok"
        && let Some(totals) = value["usage_last_24h"]["totals"].as_object()
    {
        let allowed = [
            "calls",
            "pending_calls",
            "failed_calls",
            "interrupted_calls",
            "unknown_outcome_calls",
            "reported_usage_calls",
            "missing_usage_calls",
            "invalid_usage_calls",
            "known_input_tokens",
            "known_output_tokens",
            "known_cached_input_tokens",
            "known_reasoning_tokens",
            "priced_calls",
            "unpriced_calls",
            "known_estimated_cost_microusd",
        ];
        let totals: serde_json::Map<String, Value> = totals
            .iter()
            .filter(|(key, v)| allowed.contains(&key.as_str()) && v.as_u64().is_some())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        usage = json!({"state":"ok","totals":totals,"accounting_incomplete":value["usage_last_24h"]["accounting_incomplete"].as_bool().unwrap_or(true),"costs_incomplete":value["usage_last_24h"]["costs_incomplete"].as_bool().unwrap_or(true)});
    }
    Ok((
        json!({"status":value["status"],"dependencies":clean_dependencies,"signals":clean_signals,"usage_last_24h":usage}),
        alerts,
    ))
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct MonitorAlertState {
    signature: Vec<(String, String, String)>,
    consecutive: u64,
    checked_at: u64,
    alert_active: bool,
    last_sent_at: u64,
    last_sent_signature: Vec<(String, String, String)>,
}
fn alert_transition(
    state: &mut MonitorAlertState,
    alerts: &[MonitorAlert],
    now: u64,
) -> Option<&'static str> {
    let mut signature: Vec<_> = alerts
        .iter()
        .map(|a| (a.component.clone(), a.code.clone(), a.severity.clone()))
        .collect();
    signature.sort();
    signature.dedup();
    state.consecutive = if state.signature == signature {
        state.consecutive.saturating_add(1)
    } else {
        1
    };
    state.signature = signature;
    state.checked_at = now;
    if alerts.is_empty() {
        return state.alert_active.then_some("recovered");
    }
    (state.consecutive >= 2
        && (!state.alert_active
            || state.last_sent_signature != state.signature
            || now.saturating_sub(state.last_sent_at) >= 6 * 3600))
        .then_some("degraded")
}
fn append_monitor_event(directory: &Path, event: &Value) -> OpsResult<()> {
    let path = directory.join("events.jsonl");
    rotate_monitor_log(&path, 10 * 1024 * 1024)?;
    let mut output = private_append(&path)?;
    serde_json::to_writer(&mut output, event)?;
    output.write_all(b"\n")?;
    output.sync_all()?;
    Ok(())
}
fn rotate_monitor_log(path: &Path, limit: u64) -> OpsResult<()> {
    if path.exists() && fs::metadata(path)?.len() > limit {
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        fs::rename(path, rotated)?;
    }
    Ok(())
}
async fn fetch_api_monitor(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> OpsResult<(Value, Vec<MonitorAlert>)> {
    let url = monitor_destination(url)?;
    let response = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| "monitor_transport_failed")?;
    if !matches!(response.status().as_u16(), 200 | 503) {
        return Err("monitor_auth_or_http_failed".into());
    }
    let raw = bounded_response(response, 1024 * 1024).await?;
    let value = serde_json::from_slice(&raw).map_err(|_| "monitor_response_invalid")?;
    sanitize_api_monitor(&value)
}
fn pilot_monitor_observation(
    directory: &Path,
    now: u64,
    stale_seconds: u64,
) -> OpsResult<(Value, Vec<MonitorAlert>)> {
    let saved = read_operator_json::<Value>(&directory.join("status.json"))?
        .ok_or("watchdog_status_missing")?;
    let checked = saved["checked_at"]
        .as_u64()
        .ok_or("watchdog_status_invalid")?;
    let status = saved["status"].as_str().ok_or("watchdog_status_invalid")?;
    let mut alerts = Vec::new();
    match status {
        "watching" | "starting" | "waiting" => {
            if checked > now || now.saturating_sub(checked) > stale_seconds {
                alerts.push(alert("ingestion", "watchdog_stale", "error"));
            }
        }
        "halted" => alerts.push(alert("ingestion", "watchdog_halted", "error")),
        "finished_with_failures" => alerts.push(alert(
            "ingestion",
            "pilot_finished_with_failures",
            "warning",
        )),
        "stopped" => alerts.push(alert("ingestion", "watchdog_stopped", "warning")),
        "complete" => {}
        _ => return Err("watchdog_status_invalid".into()),
    }
    // Do not copy raw reason strings, paths, provider messages or arbitrary report fields.
    Ok((json!({"state":status,"checked_at":checked}), alerts))
}
/// Poll once; durable transitions avoid repeat alerts and never interrogate retired HN state.
pub async fn run_production_monitor(root: &Path, args: MonitorArgs) -> OpsResult<()> {
    let config = operator_environment(
        root,
        &[
            "MONITORING_TOKEN",
            "MONITORING_API_URL",
            "MONITORING_ALERT_WEBHOOK",
            "MONITORING_DIR",
            "HN_WATCHDOG_DIR",
        ],
    )?;
    poll_production_monitor(root, args, &config).await
}

// Configuration is resolved once at the command boundary, before any HTTP work.
async fn poll_production_monitor(
    root: &Path,
    args: MonitorArgs,
    config: &std::collections::HashMap<String, String>,
) -> OpsResult<()> {
    let directory = operator_path(
        root,
        &args.directory.unwrap_or_else(|| {
            PathBuf::from(
                config
                    .get("MONITORING_DIR")
                    .map(String::as_str)
                    .unwrap_or("tmp/monitoring"),
            )
        }),
    );
    let _lock = acquire_workflow_lock(&directory)?;
    let client = operator_http_client(Duration::from_secs(12))?;
    let now = operator_now()?;
    let token = config
        .get("MONITORING_TOKEN")
        .map(String::as_str)
        .unwrap_or("");
    let (api, mut alerts) =
        if !(32..=512).contains(&token.len()) || token.chars().any(char::is_whitespace) {
            (
                json!({"status":"unavailable"}),
                vec![alert("api", "monitor_token_unconfigured", "error")],
            )
        } else {
            fetch_api_monitor(
                &client,
                config
                    .get("MONITORING_API_URL")
                    .map(String::as_str)
                    .unwrap_or("http://127.0.0.1:3001/api/monitoring"),
                token,
            )
            .await
            .unwrap_or_else(|_| {
                (
                    json!({"status":"unavailable"}),
                    vec![alert("api", "monitor_unavailable_or_invalid", "error")],
                )
            })
        };
    let watchdog = args
        .watchdog_directory
        .or_else(|| config.get("HN_WATCHDOG_DIR").map(PathBuf::from));
    let ingestion = if let Some(path) = watchdog {
        match pilot_monitor_observation(
            &operator_path(root, &path),
            now,
            args.watchdog_stale_seconds,
        ) {
            Ok((observation, found)) => {
                alerts.extend(found);
                observation
            }
            Err(_) => {
                alerts.push(alert("ingestion", "watchdog_status_unavailable", "error"));
                json!({"state":"unavailable"})
            }
        }
    } else {
        json!({"state":"not_configured"})
    };
    let webhook = config
        .get("MONITORING_ALERT_WEBHOOK")
        .filter(|s| !s.is_empty());
    let report = json!({"status":if alerts.is_empty() {api["status"].as_str().unwrap_or("unavailable")} else {"degraded"},"observed_at":now,"external_alerts_configured":webhook.is_some(),"api":api,"ingestion":ingestion,"alerts":alerts});
    atomic_private_json(&directory.join("status.json"), &report)?;
    rotate_monitor_log(&directory.join("cron-monitor.log"), 5 * 1024 * 1024)?;
    let state_path = directory.join("alert-state.json");
    let mut state = read_operator_json::<MonitorAlertState>(&state_path)?.unwrap_or_default();
    if let Some(event) = alert_transition(&mut state, &alerts, now) {
        let payload = json!({"status":event,"observed_at":now,"alerts":alerts});
        append_monitor_event(&directory, &payload)?;
        let delivered = if let Some(webhook) = webhook {
            let delivery: OpsResult<()> = async {
                let response = client
                    .post(monitor_destination(webhook)?)
                    .json(&payload)
                    .send()
                    .await
                    .map_err(|_| "alert_transport_failed")?;
                if !response.status().is_success() {
                    return Err("alert_delivery_rejected".into());
                }
                bounded_response(response, 1024 * 1024).await?;
                Ok(())
            }
            .await;
            if delivery.is_err() {
                append_monitor_event(
                    &directory,
                    &json!({"status":"delivery_failed","observed_at":now,"code":"webhook_unavailable"}),
                )?;
            }
            delivery.is_ok()
        } else {
            true
        };
        if delivered {
            state.alert_active = event == "degraded";
            state.last_sent_at = now;
            state.last_sent_signature = state.signature.clone();
        }
    }
    atomic_private_json(&state_path, &state)?;
    println!("{}", json!({"status":report["status"],"alerts":alerts}));
    if !alerts.is_empty() {
        return Err("monitor_detected_alerts".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "production_monitor_tests.rs"]
mod regression_tests;
