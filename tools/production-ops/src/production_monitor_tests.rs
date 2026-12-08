//! Offline production monitor contracts; no external services or credentials.
use super::*;
mod tests {
    use super::*;
    #[test]
    fn alerts_require_confirmation_and_recovery_is_emitted_once_after_delivery() {
        let mut state = MonitorAlertState::default();
        let alerts = vec![alert("api", "unavailable", "error")];
        assert_eq!(alert_transition(&mut state, &alerts, 1), None);
        assert_eq!(alert_transition(&mut state, &alerts, 2), Some("degraded"));
        state.alert_active = true;
        state.last_sent_at = 2;
        state.last_sent_signature = state.signature.clone();
        assert_eq!(alert_transition(&mut state, &alerts, 3), None);
        assert_eq!(alert_transition(&mut state, &[], 4), Some("recovered"));
        state.alert_active = false;
        assert_eq!(alert_transition(&mut state, &[], 5), None);
    }
    #[test]
    fn api_sanitization_never_copies_source_or_credential_fields() {
        let mut value = json!({"status":"ok","dependencies":{"database":{"state":"ok","code":"ready","elapsed_ms":1,"secret":"do not copy"}},"signals":{"stages":[],"outcomes":[]},"source_text":"do not copy"});
        let (clean, _) = sanitize_api_monitor(&value).unwrap();
        assert!(!clean.to_string().contains("do not copy"));
        value["dependencies"]["database"]["code"] = json!("https://private/source?secret");
        assert!(sanitize_api_monitor(&value).is_err());
    }
    #[test]
    fn completed_pilot_does_not_become_stale_but_active_supervision_does() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("status.json");
        atomic_private_json(&path, &json!({"status":"watching","checked_at":1})).unwrap();
        assert_eq!(
            pilot_monitor_observation(temp.path(), 1000, 300).unwrap().1[0].code,
            "watchdog_stale"
        );
        atomic_private_json(&path, &json!({"status":"complete","checked_at":1})).unwrap();
        assert!(
            pilot_monitor_observation(temp.path(), 1000, 300)
                .unwrap()
                .1
                .is_empty()
        );
    }
}

mod http_contract_tests {
    use super::*;
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    #[derive(Clone, Default)]
    struct FixtureState {
        degraded: Arc<AtomicBool>,
        deliveries: Arc<AtomicUsize>,
    }
    async fn api(
        State(state): State<FixtureState>,
        headers: HeaderMap,
    ) -> (StatusCode, axum::Json<Value>) {
        assert_eq!(
            headers.get("authorization").unwrap(),
            "Bearer fixture-monitor-token-32-characters"
        );
        let degraded = state.degraded.load(Ordering::SeqCst);
        (
            if degraded {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::OK
            },
            axum::Json(
                json!({"status":if degraded {"degraded"} else {"ok"},"dependencies":{},"signals":{"stages":[],"outcomes":[]},"alerts":if degraded {json!([{"component":"api","code":"provider_unavailable","severity":"error"}])} else {json!([])},"private_source":"must never be written"}),
            ),
        )
    }
    async fn webhook(
        State(state): State<FixtureState>,
        headers: HeaderMap,
        axum::Json(payload): axum::Json<Value>,
    ) -> StatusCode {
        assert!(!headers.contains_key("authorization"));
        assert!(matches!(
            payload["status"].as_str(),
            Some("degraded" | "recovered")
        ));
        let count = state.deliveries.fetch_add(1, Ordering::SeqCst);
        if count == 0 {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::NO_CONTENT
        }
    }
    #[tokio::test]
    async fn real_monitor_http_retries_failed_alert_and_delivers_one_recovery_without_leaking_data()
    {
        let state = FixtureState::default();
        state.degraded.store(true, Ordering::SeqCst);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/monitor", get(api))
            .route("/alert", post(webhook))
            .with_state(state.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let config = std::collections::HashMap::from([
            (
                "MONITORING_TOKEN".into(),
                "fixture-monitor-token-32-characters".into(),
            ),
            (
                "MONITORING_API_URL".into(),
                format!("http://{address}/monitor"),
            ),
            (
                "MONITORING_ALERT_WEBHOOK".into(),
                format!("http://{address}/alert"),
            ),
        ]);
        for expected_deliveries in [0, 1, 2] {
            let args = MonitorArgs {
                directory: Some("monitoring".into()),
                watchdog_directory: None,
                watchdog_stale_seconds: 300,
            };
            assert!(
                poll_production_monitor(root.path(), args, &config)
                    .await
                    .is_err()
            );
            assert_eq!(state.deliveries.load(Ordering::SeqCst), expected_deliveries);
        }
        state.degraded.store(false, Ordering::SeqCst);
        for _ in 0..2 {
            poll_production_monitor(
                root.path(),
                MonitorArgs {
                    directory: Some("monitoring".into()),
                    watchdog_directory: None,
                    watchdog_stale_seconds: 300,
                },
                &config,
            )
            .await
            .unwrap();
        }
        assert_eq!(state.deliveries.load(Ordering::SeqCst), 3);
        let report = fs::read_to_string(root.path().join("monitoring/status.json")).unwrap();
        assert!(!report.contains("must never be written"));
        assert!(!report.contains("fixture-monitor-token"));
        server.abort();
    }
}
