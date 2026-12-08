//! Content-free diagnostics: stage timings, outcome signals and the per-request quiz
//! trace. Never record prompt text, source text, keys or provider bodies.
mod quiz;
mod signals;

pub use quiz::{QuizStage, quiz_authorized, quiz_cache, quiz_stage, trace_quiz};
pub use signals::{Attempt, Component, Outcome, duration, outcome, snapshot};

use std::time::Instant;

/// Log target for pipeline latency events (`RUST_LOG=tumble_api::timing=debug`).
pub const TIMING_TARGET: &str = "tumble_api::timing";

/// Records its lifetime as a named stage duration when dropped.
pub struct Stage {
    name: &'static str,
    started: Instant,
}
impl Stage {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            started: Instant::now(),
        }
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        elapsed(self.name, self.started);
    }
}
pub fn elapsed(stage: &'static str, started: Instant) {
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    duration(stage, elapsed_ms);
    tracing::debug!(target: TIMING_TARGET, stage, elapsed_ms, "pipeline latency");
}
