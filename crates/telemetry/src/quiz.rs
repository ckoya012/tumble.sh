//! Request-scoped quiz latency trace. No SQL, source text or capability values are retained.
use http::{HeaderValue, Response};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone)]
struct QuizTrace {
    started: Instant,
    id: String,
    state: Arc<Mutex<QuizState>>,
}
#[derive(Default)]
struct QuizState {
    spans: Vec<QuizSpan>,
    authorized: bool,
    cache: Option<bool>,
    finished: bool,
}
#[derive(Clone, Serialize)]
struct QuizSpan {
    name: &'static str,
    offset_ms: f64,
    duration_ms: f64,
}
#[derive(Serialize)]
struct QuizReport {
    trace: String,
    status: Option<u16>,
    cache: &'static str,
    total_ms: f64,
    spans: Vec<QuizSpan>,
}
tokio::task_local! { static QUIZ_TRACE: QuizTrace; }
impl QuizTrace {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            id: uuid::Uuid::new_v4().to_string(),
            state: Arc::new(Mutex::new(QuizState::default())),
        }
    }
    fn record(&self, name: &'static str, started: Instant) {
        if let Ok(mut state) = self.state.lock()
            && !state.finished
            && state.spans.len() < 64
        {
            state.spans.push(QuizSpan {
                name,
                offset_ms: started.duration_since(self.started).as_secs_f64() * 1000.0,
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            });
        }
    }
    fn finish(&self, status: Option<u16>) -> Option<(QuizReport, bool)> {
        let mut state = self.state.lock().ok()?;
        if state.finished {
            return None;
        }
        state.finished = true;
        let report = QuizReport {
            trace: self.id.clone(),
            status,
            cache: match state.cache {
                Some(true) => "hit",
                Some(false) => "miss",
                None => "unknown",
            },
            total_ms: self.started.elapsed().as_secs_f64() * 1000.0,
            spans: state.spans.clone(),
        };
        Some((report, state.authorized))
    }
}
impl QuizReport {
    fn header(&self) -> String {
        let mut totals = BTreeMap::<&str, f64>::new();
        for span in &self.spans {
            *totals.entry(span.name).or_default() += span.duration_ms;
        }
        totals.insert("quiz_total", self.total_ms);
        totals
            .iter()
            .map(|(name, ms)| format!("{name};dur={ms:.3}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn log(&self) {
        // Aggregate only a few labels in the existing bounded operator window.
        for name in [
            "quiz_provider_headers",
            "quiz_provider_body",
            "quiz_db_pool_wait",
            "quiz_db_execute",
        ] {
            let values: Vec<_> = self.spans.iter().filter(|span| span.name == name).collect();
            if !values.is_empty() {
                crate::duration(name, values.iter().map(|span| span.duration_ms).sum());
            }
        }
        crate::duration("quiz_total", self.total_ms);
        if let Ok(report) = serde_json::to_string(self) {
            tracing::info!(target: crate::TIMING_TARGET, parent: None, quiz_latency = %report, "quiz latency breakdown");
        }
    }
}
struct QuizRequest {
    trace: QuizTrace,
}
impl QuizRequest {
    fn finish<B>(self, mut response: Response<B>) -> Response<B> {
        if let Some((report, authorized)) = self.trace.finish(Some(response.status().as_u16())) {
            if authorized {
                if let Ok(value) = HeaderValue::from_str(&report.header()) {
                    response.headers_mut().insert("server-timing", value);
                }
                if let Ok(value) = HeaderValue::from_str(&report.trace) {
                    response.headers_mut().insert("x-quiz-trace", value);
                }
                response
                    .headers_mut()
                    .insert("x-quiz-cache", HeaderValue::from_static(report.cache));
            }
            report.log();
        }
        response
    }
}
impl Drop for QuizRequest {
    fn drop(&mut self) {
        if let Some((report, _)) = self.trace.finish(None) {
            report.log();
        }
    }
}
pub struct QuizStage {
    trace: QuizTrace,
    name: &'static str,
    started: Instant,
}
impl QuizStage {
    pub fn new(name: &'static str) -> Option<Self> {
        QUIZ_TRACE
            .try_with(|trace| Self {
                trace: trace.clone(),
                name,
                started: Instant::now(),
            })
            .ok()
    }
}
impl Drop for QuizStage {
    fn drop(&mut self) {
        self.trace.record(self.name, self.started);
    }
}
/// Run one quiz request under a fresh trace. Authorized responses get `Server-Timing`,
/// `X-Quiz-Trace` and `X-Quiz-Cache`; every request, including a cancelled one, is
/// logged once.
pub async fn trace_quiz<B>(work: impl Future<Output = Response<B>>) -> Response<B> {
    let trace = QuizTrace::new();
    let request = QuizRequest {
        trace: trace.clone(),
    };
    let response = QUIZ_TRACE.scope(trace, work).await;
    request.finish(response)
}

/// Await `work`, recording it as a quiz span when a quiz trace is active.
pub async fn quiz_stage<T>(name: &'static str, work: impl Future<Output = T>) -> T {
    let _stage = QuizStage::new(name);
    work.await
}
pub fn quiz_authorized() {
    let _ = QUIZ_TRACE.try_with(|trace| {
        if let Ok(mut state) = trace.state.lock() {
            state.authorized = true;
        }
    });
}
pub fn quiz_cache(hit: bool) {
    let _ = QUIZ_TRACE.try_with(|trace| {
        if let Ok(mut state) = trace.state.lock() {
            state.cache = Some(hit);
        }
    });
}

#[cfg(test)]
#[path = "tests/quiz.rs"]
mod tests;
