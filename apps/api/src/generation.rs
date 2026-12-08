//! Creates and streams AI answers, including retries and edited answers.
//! SSE (server-sent events) lets the browser receive small updates as text arrives.
//! A database lease is a time-limited right to save an answer; heartbeats keep it alive.
//! Saved request keys let retries reuse an existing attempt instead of paying for another.

use crate::markers::{MarkerParser, Segment};
use crate::{
    AppState, HISTORY_TURNS, PROMPT_MAX_CHARS,
    access::authorize_write,
    db,
    error::{AppError, json_body, map_db_error, parse_id, validated},
    operations, prompt,
};
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header as http_header},
    response::{IntoResponse, Response, sse::Event, sse::KeepAlive, sse::Sse},
};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::time::Instant;
use std::{convert::Infallible, time::Duration};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tracing::Instrument;
use tumble_knowledge::KnowledgeBase;
use tumble_provider::{LlmClient, ProviderEvent};
use uuid::Uuid;

#[derive(Deserialize)]
pub(crate) struct CreateTurnRequest {
    prompt: String,
}

#[derive(Serialize)]
struct StartEvent {
    turn_id: Uuid,
}

#[derive(Serialize)]
struct RetrievalStartEvent<'a> {
    knowledge_base: &'a KnowledgeBase,
    turn_id: Uuid,
    retrieval_status: &'a str,
    sources: &'a [tumble_knowledge::Source],
}

#[derive(Serialize)]
struct TextEvent<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct ErrorEvent<'a> {
    message: &'a str,
    retryable: bool,
}

fn sse_event(name: &'static str, data: &impl Serialize) -> Event {
    Event::default()
        .event(name)
        .json_data(data)
        .expect("SSE payload is serializable")
}

/// Starts a new question through the same checks used for revisions.
pub(crate) async fn create_turn(
    State(state): State<AppState>,
    Path((id, node_id)): Path<(String, String)>,
    headers: HeaderMap,
    request: Result<Json<CreateTurnRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    create_or_revise_turn(state, id, node_id, None, headers, request).await
}

/// Creates a replacement answer while retaining the old version in history.
pub(crate) async fn revise_turn(
    State(state): State<AppState>,
    Path((id, node_id, turn_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    request: Result<Json<CreateTurnRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    create_or_revise_turn(state, id, node_id, Some(turn_id), headers, request).await
}

/// Adds a request trace and timing around answer preparation.
async fn create_or_revise_turn(
    state: AppState,
    id: String,
    node_id: String,
    revision: Option<String>,
    headers: HeaderMap,
    request: Result<Json<CreateTurnRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    async move {
        let _timer = tumble_telemetry::Stage::new("request_to_sse_response");
        create_or_revise_turn_inner(state, id, node_id, revision, headers, request).await
    }
    .instrument(tracing::info_span!("generation", request_id = %Uuid::new_v4()))
    .await
}

/// Checks access, prepares sources, reserves a saved attempt and starts the response stream.
async fn create_or_revise_turn_inner(
    state: AppState,
    id: String,
    node_id: String,
    revision: Option<String>,
    headers: HeaderMap,
    request: Result<Json<CreateTurnRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let authorization_timer = tumble_telemetry::Stage::new("authorization_preflight");
    let request = json_body(request)?;
    let id = parse_id(&id)?;
    let node_id = parse_id(&node_id)?;
    let prompt = validated(&request.prompt, "Prompt", PROMPT_MAX_CHARS)?.to_owned();
    authorize_write(&state, id, &headers).await?;
    let request_key = headers
        .get("idempotency-key")
        .map(|value| {
            value
                .to_str()
                .map_err(|_| AppError::validation("Invalid idempotency key"))
        })
        .transpose()?
        .map(parse_id)
        .transpose()?;
    let revision_id = revision.as_deref().map(parse_id).transpose()?;
    let begin = db::BeginTurn {
        exploration_id: id,
        node_id,
        prompt: &prompt,
        revision: revision_id,
        request_key,
        max_turns: state.limits.max_turns,
        max_generations: state.limits.max_generations,
    };
    // A repeated request key replays saved state before retrieval or another paid AI call.
    if let Some(turn_id) = db::replayed_turn(&state.pool, &begin)
        .await
        .map_err(map_db_error)?
    {
        return snapshot_response(&state.pool, node_id, turn_id).await;
    }
    if state.is_shutting_down() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "API is shutting down; retry shortly",
        ));
    }
    operations::rate(
        &state.pool,
        &format!("generation:{id}"),
        crate::setting("MAX_REQUESTS_PER_MINUTE", 30),
    )
    .await?;
    if !state.llm.is_configured() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Generation is unavailable: OPENROUTER_API_KEY is not configured",
        ));
    }
    let permit = state
        .generation_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Generation capacity is currently full; retry shortly",
            )
        })?;

    db::generation_preflight(&state.pool, &begin)
        .await
        .map_err(map_db_error)?;

    drop(authorization_timer);
    let context_timer = tumble_telemetry::Stage::new("context_reads");
    let context = db::generation_context(&state.pool, id, node_id, HISTORY_TURNS, revision_id)
        .await
        .map_err(map_db_error)?;
    let roadmap = crate::roadmap::load(&state.pool, id)
        .await
        .map_err(map_db_error)?;
    let mut llm = state
        .llm
        .tracked(state.pool.clone(), id, node_id)
        .with_roadmap_context(roadmap.map(|snapshot| snapshot.instructions))
        .with_knowledge_search(!context.knowledge_base.is_general());
    drop(context_timer);
    let preparation_timer = tumble_telemetry::Stage::new("knowledge_preparation_total");
    let (retrieval_status, sources) = if !context.knowledge_base.is_general() {
        let sources = state
            .knowledge
            .retrieve_selected(&context.knowledge_base, &llm, &prompt, prompt::retrieval_query(&context, &prompt))
            .await
            .map_err(|error| {
                tracing::warn!(kind = ?error.kind, detail = %error.detail, "Knowledge-base retrieval failed");
                AppError::new(StatusCode::SERVICE_UNAVAILABLE, error.kind.user_message())
            })?;
        (
            if sources.is_empty() {
                "no_matches"
            } else {
                "matched"
            },
            sources,
        )
    } else {
        ("not_requested", Vec::new())
    };
    drop(preparation_timer);
    if state.is_shutting_down() {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "API is shutting down; retry shortly",
        ));
    }
    let admission_timer = tumble_telemetry::Stage::new("input_admission_save");
    let input = prompt::answer_input(&context, &prompt, &sources);
    tracing::debug!(target: "tumble_api::timing", input_bytes = input.len(), sources = sources.len(), "answer input size");
    // Retrieval can take time. The database rechecks inputs and limits before reserving this attempt.
    let (turn_id, created) = db::begin_prepared_turn(&state.pool, &begin, &context)
        .await
        .map_err(map_db_error)?;
    if llm.link_turn(turn_id).await.is_err() {
        if created {
            let _ = db::fail_turn(
                &state.pool,
                turn_id,
                "",
                "Could not link model accounting; retry the saved attempt",
            )
            .await;
        }
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Model accounting is unavailable; retry shortly",
        ));
    }
    if !created {
        return snapshot_response(&state.pool, node_id, turn_id).await;
    }

    if let Err(error) = db::save_retrieval(&state.pool, turn_id, retrieval_status, &sources).await {
        let _ = db::fail_turn(&state.pool, turn_id, "", "Could not save retrieval sources").await;
        return Err(map_db_error(error));
    }
    drop(admission_timer);
    let (sender, receiver) = mpsc::channel(32);
    {
        sender
            .try_send(Ok(sse_event(
                "start",
                &RetrievalStartEvent {
                    knowledge_base: &context.knowledge_base,
                    turn_id,
                    retrieval_status,
                    sources: &sources,
                },
            )))
            .expect("new channel");
        let annotation_job = crate::concepts::ConceptAnnotationJob {
            pool: state.pool.clone(),
            llm: llm.clone(),
            slots: state.concept_slots.clone(),
            prompt,
            excluded: context.ancestor_titles,
        };
        let pool = state.pool.clone();
        let llm = llm.clone();
        let channel = sender.clone();
        let shutdown = state.shutdown.clone();
        tokio::spawn(async move {
            let work = async {
                let _timer = tumble_telemetry::Stage::new("answer_work_total");
                let mut budget = llm.answer_budget();
                let upstream = {
                    let _timer = tumble_telemetry::Stage::new("answer_provider_headers");
                    llm.start_with_budget(&input, &mut budget).await
                };
                match upstream {
                    Ok(upstream) => {
                        run_generation(
                            pool.clone(),
                            llm.clone(),
                            input,
                            upstream,
                            turn_id,
                            channel.clone(),
                            permit,
                            annotation_job,
                            budget,
                        )
                        .await
                    }
                    Err(_) => {
                        let _ = db::fail_turn(
                            &pool,
                            turn_id,
                            "",
                            "Generation could not start; retry the saved attempt",
                        )
                        .await;
                        let _ = channel
                            .send(Ok(sse_event(
                                "error",
                                &ErrorEvent {
                                    message: "Generation could not start; retry the saved attempt",
                                    retryable: true,
                                },
                            )))
                            .await;
                    }
                }
            };
            tokio::pin!(work);
            let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => {
                        let _ = sqlx::query("UPDATE turns SET status='failed',error='API shutdown interrupted generation',completed_at=now() WHERE id=$1 AND status='running' AND lease_expires_at>now()")
                            .bind(turn_id).execute(&pool).await;
                        let _ = channel.try_send(Ok(sse_event("error", &ErrorEvent {
                            message: "API shutdown interrupted generation; retry the saved answer", retryable: true,
                        })));
                        break;
                    },
                    _ = &mut work => break,
                    _ = channel.closed() => {
                        // Dropping work also cancels provider startup/retries. Preserve saved partials.
                        let _ = sqlx::query("UPDATE turns SET status='failed', error='Generation interrupted',completed_at=now() WHERE id=$1 AND status='running' AND lease_expires_at > now()")
                            .bind(turn_id).execute(&pool).await;
                        break;
                    },
                    _ = heartbeat.tick() => if db::renew_lease(&pool, turn_id).await.is_err() {
                        let _ = channel.try_send(Ok(sse_event("error", &ErrorEvent { message: "Generation ownership expired; reload the saved answer", retryable: true })));
                        break;
                    }
                }
            }
        }.in_current_span());
    }
    drop(sender);

    let mut response = Sse::new(ReceiverStream::new(receiver))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response();
    response.headers_mut().insert(
        http_header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

/// Why an unfinished stream ended. `Interrupted` is the default until a cause is known;
/// any other cause (or saved text) prevents restarting the provider stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Interrupted,
    TimedOut,
    TooLarge,
    Persistence,
    Truncated,
}

impl Failure {
    fn message(self) -> &'static str {
        match self {
            Self::Interrupted => "Generation interrupted",
            Self::TimedOut => "Generation timed out; retry the saved answer",
            Self::TooLarge => "Response exceeded the 128 KB storage limit; ask a narrower question",
            Self::Persistence => "Could not persist generation; retry the saved answer",
            Self::Truncated => {
                "Response reached the output limit. Retry with a smaller example or ask to continue."
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Reads provider events, saves partial text and sends browser updates until completion or failure.
async fn run_generation(
    pool: PgPool,
    llm: LlmClient,
    input: String,
    mut started: tumble_provider::StartedAnswer,
    turn_id: Uuid,
    sender: mpsc::Sender<Result<Event, Infallible>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    annotation_job: crate::concepts::ConceptAnnotationJob,
    mut budget: tumble_provider::AnswerBudget,
) {
    let observed = tumble_telemetry::Attempt::new(tumble_telemetry::Component::AnswerStream);
    let mut sender = Some(sender);
    let mut parser = MarkerParser::default();
    let mut raw = String::new();
    let mut completed = false;
    let mut failure = Failure::Interrupted;
    let mut stream_attempt = 1;
    let mut last_partial = tokio::time::Instant::now();
    let stream_started = Instant::now();
    let mut first_delta = None;
    let mut first_output = false;
    let mut last_delta = None;

    loop {
        let (response, mut usage_call) = (started.response, started.call);
        let headers_at = tokio::time::Instant::now();
        let mut finished_at: Option<tokio::time::Instant> = None;
        let mut last_content = None;
        let mut content_timed_out = false;
        let mut upstream = response.bytes_stream().eventsource();
        loop {
            // After completion, wait briefly for a trailing usage report.
            let deadline = finished_at
                .map_or(budget.content_deadline(headers_at, last_content), |at| {
                    budget.deadline.min(at + Duration::from_millis(500))
                });
            let Some(channel) = sender.as_ref() else {
                break;
            };
            let next = tokio::select! {
                _ = channel.closed() => None,
                result = tokio::time::timeout_at(deadline, upstream.next()) => match result {
                    Ok(item) => item,
                    Err(_) => {
                        if finished_at.is_none() {
                            content_timed_out = true;
                            tracing::warn!(stream_attempt, "answer content deadline exceeded");
                            if !raw.is_empty() || tokio::time::Instant::now() >= budget.deadline {
                                failure = Failure::TimedOut;
                            }
                        }
                        None
                    }
                },
            };
            let Some(item) = next else {
                break;
            };
            // A perpetually-ready stream of ignored/empty events must not evade
            // Tokio timeout checks by repeatedly completing in the same poll.
            if tokio::time::Instant::now() >= deadline {
                if finished_at.is_some() {
                    break;
                }
                content_timed_out = true;
                if !raw.is_empty() || tokio::time::Instant::now() >= budget.deadline {
                    failure = Failure::TimedOut;
                }
                break;
            }
            let event = match item {
                Ok(event) => event,
                Err(_) => {
                    tracing::warn!(stream_attempt, "model stream transport failed");
                    break;
                }
            };
            let frame = match tumble_provider::decode_frame(&event.event, &event.data) {
                Ok(frame) => frame,
                Err(_) => {
                    tracing::warn!(stream_attempt, "could not decode model stream event");
                    break;
                }
            };
            let usage_reported = matches!(
                frame.usage,
                tumble_provider::usage::Observation::Reported(_)
            );
            if let Some(call) = &mut usage_call {
                call.observe(frame.usage, frame.model.as_deref());
            }
            // Reasoning is progress: without this, a model that thinks longer than the
            // first-content limit is cut off and the whole paid request is started again.
            if frame.reasoning {
                last_content = Some(tokio::time::Instant::now());
            }
            match frame.event {
                ProviderEvent::Delta(delta) => {
                    if !delta.is_empty() {
                        if first_delta.is_none() {
                            tumble_telemetry::elapsed(
                                "answer_headers_to_first_delta",
                                stream_started,
                            );
                            first_delta = Some(Instant::now());
                        }
                        last_delta = Some(Instant::now());
                        last_content = Some(tokio::time::Instant::now());
                    }
                    if raw.len().saturating_add(delta.len()) > 128_000 {
                        failure = Failure::TooLarge;
                        break;
                    }
                    raw.push_str(&delta);
                    let segments = parser.push(&delta);
                    // A concept can be opened immediately: persist its surrounding text first.
                    if last_partial.elapsed() >= Duration::from_millis(500)
                        || segments
                            .iter()
                            .any(|part| matches!(part, Segment::Concept(_)))
                    {
                        let _timer = tumble_telemetry::Stage::new("partial_persistence");
                        if !matches!(
                            tokio::time::timeout_at(
                                budget.deadline,
                                db::save_partial_turn(&pool, turn_id, &raw)
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            tracing::warn!("could not save partial turn before deadline");
                            failure = Failure::Persistence;
                            break;
                        }
                        last_partial = tokio::time::Instant::now();
                    }
                    if !first_output && !segments.is_empty() {
                        tumble_telemetry::elapsed("answer_headers_to_first_output", stream_started);
                        first_output = true;
                    }
                    if tokio::time::timeout_at(
                        budget.deadline,
                        send_segments(&mut sender, segments),
                    )
                    .await
                    .is_err()
                    {
                        failure = Failure::TimedOut;
                        break;
                    }
                }
                ProviderEvent::Completed => {
                    if finished_at.is_none() {
                        completed = true;
                    }
                    finished_at.get_or_insert_with(tokio::time::Instant::now);
                    if frame.terminal || usage_reported {
                        break;
                    }
                }
                ProviderEvent::Truncated => {
                    failure = Failure::Truncated;
                    finished_at.get_or_insert_with(tokio::time::Instant::now);
                }
                ProviderEvent::Failed => {
                    completed = false;
                    tracing::warn!(event = %event.event, stream_attempt, "model provider reported a failed stream");
                    break;
                }
                ProviderEvent::Ignore => {}
            }
            if frame.truncated {
                completed = false;
                failure = Failure::Truncated;
                finished_at.get_or_insert_with(tokio::time::Instant::now);
            } else if frame.finished && finished_at.is_none() {
                completed = true;
                finished_at = Some(tokio::time::Instant::now());
            }
            if finished_at.is_some() && usage_reported {
                break;
            }
        }
        if let Some(call) = usage_call {
            call.finish_later(completed);
        }

        let client_connected = sender.as_ref().is_some_and(|channel| !channel.is_closed());
        if completed
            || failure != Failure::Interrupted
            || !raw.is_empty()
            || !client_connected
            || !budget.can_retry()
        {
            if content_timed_out {
                failure = Failure::TimedOut;
            }
            break;
        }

        stream_attempt += 1;
        tracing::warn!(
            stream_attempt,
            "retrying model stream before any output was emitted"
        );
        match llm.start_with_budget(&input, &mut budget).await {
            Ok(next) => started = next,
            Err(error) => {
                tracing::warn!(?error, stream_attempt, "could not restart model stream");
                break;
            }
        }
    }

    observed.finish(if completed {
        tumble_telemetry::Outcome::Success
    } else if sender.as_ref().is_none_or(|channel| channel.is_closed()) {
        tumble_telemetry::Outcome::Interrupted
    } else if failure == Failure::TimedOut {
        tumble_telemetry::Outcome::Timeout
    } else {
        tumble_telemetry::Outcome::Error
    });
    if let (Some(first), Some(last)) = (first_delta, last_delta) {
        tracing::debug!(target: "tumble_api::timing", stage = "answer_stream_after_first_delta", elapsed_ms = last.duration_since(first).as_secs_f64()*1000.0, response_chars = raw.chars().count(), completed, "pipeline latency");
    }
    tumble_telemetry::elapsed("answer_stream_total", stream_started);
    if !completed {
        tracing::warn!(
            client_connected = sender.as_ref().is_some_and(|channel| !channel.is_closed()),
            response_chars = raw.chars().count(),
            stream_attempt,
            "generation stream ended before completion"
        );
    }
    // Final persistence is deliberately outside the inference deadline: timeout must
    // still leave a durable failed attempt/partial answer rather than a running lease.
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        send_segments(&mut sender, parser.finish()),
    )
    .await;
    if completed {
        let completion = {
            let _timer = tumble_telemetry::Stage::new("completion_persistence");
            db::complete_turn(&pool, turn_id, &raw).await
        };
        match completion {
            Ok(()) => {
                let annotations = {
                    let _timer = tumble_telemetry::Stage::new("annotation_initialization");
                    annotation_job.after_answer(turn_id, &raw).await
                };
                #[derive(Serialize)]
                struct DoneEvent {
                    turn_id: Uuid,
                    #[serde(flatten)]
                    annotations: crate::concepts::AnnotationState,
                }
                send_terminal(
                    &mut sender,
                    sse_event(
                        "done",
                        &DoneEvent {
                            turn_id,
                            annotations,
                        },
                    ),
                )
                .await;
                return;
            }
            Err(error) => tracing::error!(?error, "failed to persist completed generation"),
        }
    } else if let Err(error) = db::fail_turn(&pool, turn_id, &raw, failure.message()).await {
        tracing::error!(?error, "failed to persist interrupted generation");
    }

    send_terminal(
        &mut sender,
        sse_event(
            "error",
            &ErrorEvent {
                message: failure.message(),
                retryable: true,
            },
        ),
    )
    .await;
}

async fn send_segments(
    sender: &mut Option<mpsc::Sender<Result<Event, Infallible>>>,
    segments: Vec<Segment>,
) {
    for segment in segments {
        let (name, text) = match &segment {
            Segment::Text(text) => ("text", text.as_str()),
            Segment::Concept(text) => ("concept", text.as_str()),
        };
        send_sse(sender, sse_event(name, &TextEvent { text })).await;
    }
}

/// Gives the final event a short delivery window so a slow client cannot hold the worker forever.
async fn send_terminal(sender: &mut Option<mpsc::Sender<Result<Event, Infallible>>>, event: Event) {
    let _ = tokio::time::timeout(Duration::from_secs(2), send_sse(sender, event)).await;
}

/// Stops sending when the client disconnects or the event channel remains blocked too long.
async fn send_sse(sender: &mut Option<mpsc::Sender<Result<Event, Infallible>>>, event: Event) {
    let _timer = tumble_telemetry::Stage::new("sse_channel_send");
    if let Some(channel) = sender
        && !matches!(
            tokio::time::timeout(Duration::from_secs(20), channel.send(Ok(event))).await,
            Ok(Ok(()))
        )
    {
        *sender = None;
    }
}

/// Replays saved attempt state without starting another provider request.
async fn snapshot_response(pool: &PgPool, node: Uuid, id: Uuid) -> Result<Response, AppError> {
    let turn = db::turn(pool, node, id).await.map_err(map_db_error)?;
    let events: Vec<Result<Event, Infallible>> = vec![
        Ok(sse_event("start", &StartEvent { turn_id: id })),
        Ok(sse_event("snapshot", &turn)),
    ];
    Ok(Sse::new(futures_util::stream::iter(events)).into_response())
}
