use super::*;

#[test]
fn process_metrics_are_bounded_and_invalid_timings_are_ignored() {
    for _ in 0..300 {
        duration("monitoring_contract_stage", 12.0);
    }
    duration("monitoring_contract_stage", f64::NAN);
    duration("monitoring_contract_stage", -1.0);
    for _ in 0..2100 {
        outcome(Component::Concepts, Outcome::Success);
    }
    let value = snapshot();
    let row = value["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["stage"] == "monitoring_contract_stage")
        .unwrap();
    assert!(row["samples"].as_u64().unwrap() <= 256);
    assert_eq!(row["p95_ms"], 12.0);
    assert!(signals().lock().unwrap().outcomes.len() <= 2048);
    assert!(value["outcomes"].as_array().unwrap().len() <= 30);
}
