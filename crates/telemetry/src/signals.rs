//! Bounded, content-free, per-process outcome counts and stage-duration samples.
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(900);
const MAX_SAMPLES: usize = 256;
#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    AnswerHttp,
    AnswerStream,
    Rewrite,
    Retrieval,
    Preparation,
    Concepts,
}
impl Component {
    pub const ALL: [Self; 6] = [
        Self::AnswerHttp,
        Self::AnswerStream,
        Self::Rewrite,
        Self::Retrieval,
        Self::Preparation,
        Self::Concepts,
    ];
}
#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Error,
    Timeout,
    RateLimited,
    Interrupted,
}
#[derive(Clone, Default)]
struct Signals {
    stages: BTreeMap<&'static str, VecDeque<(Instant, f64)>>,
    outcomes: VecDeque<(Instant, Component, Outcome)>,
    totals: BTreeMap<(Component, Outcome), u64>,
}
fn signals() -> &'static Mutex<Signals> {
    static STORE: OnceLock<Mutex<Signals>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Signals::default()))
}
pub fn duration(stage: &'static str, ms: f64) {
    if !ms.is_finite() || ms < 0.0 {
        return;
    }
    let Ok(mut store) = signals().lock() else {
        return;
    };
    if !store.stages.contains_key(stage) && store.stages.len() >= 64 {
        return;
    }
    let samples = store.stages.entry(stage).or_default();
    let now = Instant::now();
    while samples
        .front()
        .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
    {
        samples.pop_front();
    }
    if samples.len() >= MAX_SAMPLES {
        samples.pop_front();
    }
    samples.push_back((now, ms));
}
pub fn outcome(component: Component, result: Outcome) {
    let Ok(mut store) = signals().lock() else {
        return;
    };
    let now = Instant::now();
    while store
        .outcomes
        .front()
        .is_some_and(|(at, _, _)| now.duration_since(*at) > WINDOW)
    {
        store.outcomes.pop_front();
    }
    if store.outcomes.len() >= 2048 {
        store.outcomes.pop_front();
    }
    store.outcomes.push_back((now, component, result));
    let count = store.totals.entry((component, result)).or_default();
    *count = count.saturating_add(1);
}
pub struct Attempt {
    component: Component,
    finished: bool,
}
impl Attempt {
    pub fn new(component: Component) -> Self {
        Self {
            component,
            finished: false,
        }
    }
    pub fn finish(mut self, result: Outcome) {
        self.finished = true;
        outcome(self.component, result);
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.finished {
            outcome(self.component, Outcome::Interrupted);
        }
    }
}
/// Recent samples within the window plus totals since process start.
pub fn snapshot() -> Value {
    let store = signals().lock().map(|s| s.clone()).unwrap_or_default();
    let now = Instant::now();
    let stages: Vec<Value> = store
        .stages
        .iter()
        .filter_map(|(stage, samples)| {
            let mut values: Vec<f64> = samples
                .iter()
                .filter(|(at, _)| now.duration_since(*at) <= WINDOW)
                .map(|(_, value)| *value)
                .collect();
            if values.is_empty() {
                return None;
            }
            values.sort_by(f64::total_cmp);
            Some(json!({
                "stage": stage,
                "samples": values.len(),
                "p50_ms": values[(values.len() - 1) / 2],
                "p95_ms": values[(values.len() * 95).div_ceil(100) - 1],
            }))
        })
        .collect();
    let outcomes: Vec<Value> = store
        .totals
        .iter()
        .map(|((component, result), total)| {
            let count = store
                .outcomes
                .iter()
                .filter(|(at, recorded_component, recorded_result)| {
                    now.duration_since(*at) <= WINDOW
                        && recorded_component == component
                        && recorded_result == result
                })
                .count();
            json!({"component": component, "outcome": result, "recent_samples": count, "since_process_start": total})
        })
        .collect();
    json!({"per_process":true,"window_seconds":WINDOW.as_secs(),"samples_bounded":true,"max_samples_per_stage":MAX_SAMPLES,"max_outcome_samples":2048,"stages":stages,"outcomes":outcomes})
}

#[cfg(test)]
#[path = "tests/signals.rs"]
mod tests;
