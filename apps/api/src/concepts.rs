//! Chooses words in an answer that the UI can make clickable, without changing the answer.
//!
//! Starts with words marked like [[concept]]. The AI can suggest more words
//! in the background, but we only keep suggestions already found in the answer.
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use sqlx::PgPool;
use std::{collections::HashSet, ops::Range, sync::Arc};
use tokio::sync::Semaphore;
use tumble_provider::LlmClient;
use uuid::Uuid;

fn normalize(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Finds the parts of the answer where words can become clickable.
/// Skips headings, code, math, links, images, and quotes. Positions are byte offsets.
fn annotation_text_ranges(answer: &str) -> Vec<Range<usize>> {
    let mut protected: usize = 0;
    let mut ranges = Vec::new();
    for (event, range) in Parser::new_ext(answer, Options::ENABLE_MATH).into_offset_iter() {
        match event {
            Event::Start(
                Tag::CodeBlock(_)
                | Tag::Heading { .. }
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::BlockQuote(_),
            ) => protected += 1,
            Event::End(
                TagEnd::CodeBlock
                | TagEnd::Heading(_)
                | TagEnd::Link
                | TagEnd::Image
                | TagEnd::BlockQuote(_),
            ) => protected = protected.saturating_sub(1),
            Event::Text(_) if protected == 0 => ranges.push(range),
            _ => {}
        }
    }
    ranges
}

/// Allow at most this many clickable concepts; fewer is fine.
pub(crate) const MAX_CONCEPTS: usize = 15;

/// Only ask the AI for more clickable words when the answer is at least this long.
const MIN_ENRICHMENT_ANSWER_CHARS: usize = 200;

/// Ignore AI suggestions that are not saved within this many seconds of the request.
pub(crate) const CONCEPT_ANNOTATION_SAVE_DEADLINE_SECONDS: f64 = 30.0;

/// Rejects words that are too short, too long, malformed, or on the excluded topic list.
/// Short and slash terms such as `AI`, `Go`, `TCP/IP` and `I/O` are real concepts and stay
/// eligible; the colon ban already keeps URLs out.
fn is_eligible_concept_term(term: &str, normalized: &str, excluded: &HashSet<String>) -> bool {
    (2..=80).contains(&term.chars().count())
        && term.split_whitespace().count() <= 8
        && term.chars().any(char::is_alphabetic)
        && !term.contains(['[', ']', '*', '`', '$', '<', '>', '\n', '\r', ':'])
        && !excluded.contains(normalized)
}

/// Keeps suggested words only if they appear exactly in an allowed part of the answer.
///
/// Removes duplicates, keeps the original order, and stops at MAX_CONCEPTS.
pub(crate) fn validate<T: AsRef<str>>(
    answer: &str,
    candidates: impl IntoIterator<Item = T>,
    excluded: &[String],
) -> Vec<String> {
    let ranges = annotation_text_ranges(answer);
    let excluded = excluded.iter().map(|topic| normalize(topic)).collect();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for candidate in candidates {
        let candidate = candidate.as_ref().trim();
        let normalized = normalize(candidate);
        if !is_eligible_concept_term(candidate, &normalized, &excluded)
            || seen.contains(&normalized)
        {
            continue;
        }
        let found = answer.match_indices(candidate).any(|(start, _)| {
            let end = start + candidate.len();
            // Do not match "attention" inside "antiattention".
            // Only apply this rule to ASCII text; other writing systems may not use spaces.
            let boundary = !candidate.is_ascii()
                || (answer[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric())
                    && answer[end..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric()));
            boundary
                && ranges
                    .iter()
                    .any(|range| range.start <= start && end <= range.end)
        });
        if found {
            seen.insert(normalized);
            result.push(candidate.to_owned());
            if result.len() == MAX_CONCEPTS {
                break;
            }
        }
    }
    result
}

/// Finds words marked like [[concept]] and checks that they are safe to make clickable.
pub(crate) fn extract_marked_concepts(answer: &str, excluded: &[String]) -> Vec<String> {
    let mut remaining = answer;
    let candidates = std::iter::from_fn(move || {
        let (_, after_open) = remaining.split_once("[[")?;
        let (term, after_close) = after_open.split_once("]]")?;
        remaining = after_close;
        Some(term)
    });
    validate(answer, candidates, excluded)
}

#[derive(Serialize)]
/// The clickable words and progress status available before the AI finishes.
pub(crate) struct AnnotationState {
    pub concept_annotations: Vec<String>,
    pub concept_annotation_status: &'static str,
}

#[derive(Clone)]
/// Holds what we need to ask the AI for more clickable words in the background.
pub(crate) struct ConceptAnnotationJob {
    pub pool: PgPool,
    pub llm: LlmClient,
    pub slots: Arc<Semaphore>,
    pub prompt: String,
    pub excluded: Vec<String>,
}

impl ConceptAnnotationJob {
    /// Saves the words already marked in the answer, then may ask the AI for more.
    ///
    /// Does not wait for the AI to finish. If all background jobs are busy,
    /// keeps the existing words and skips asking for more.
    pub(crate) async fn after_answer(&self, id: Uuid, answer: &str) -> AnnotationState {
        let initial = extract_marked_concepts(answer, &self.excluded);
        // If all background jobs are busy, skip the extra AI request instead of waiting.
        let permit = if initial.len() < MAX_CONCEPTS
            && answer
                .chars()
                .nth(MIN_ENRICHMENT_ANSWER_CHARS - 1)
                .is_some()
            && self.llm.is_configured()
        {
            self.slots.clone().try_acquire_owned().ok()
        } else {
            None
        };
        let status = if permit.is_some() { "pending" } else { "ready" };
        // Save the starting list only once, and only if the answer has not changed.
        let saved = sqlx::query(
            "UPDATE turns
             SET concept_annotations = $2,
                 concept_annotation_status = $3,
                 concept_annotation_requested_at = CASE WHEN $3 = 'pending' THEN now() ELSE NULL END
             WHERE id = $1 AND status = 'completed' AND response = $4
               AND concept_annotation_status = 'not_requested'",
        )
        .bind(id)
        .bind(sqlx::types::Json(&initial))
        .bind(status)
        .bind(answer)
        .execute(&self.pool)
        .await;
        match saved {
            Ok(result) if result.rows_affected() == 1 => {}
            Ok(_) => {
                tracing::debug!(turn_id = %id, "Concept annotation initialization skipped: answer changed or already initialized");
                return AnnotationState {
                    concept_annotations: initial,
                    concept_annotation_status: "failed",
                };
            }
            Err(_) => {
                tracing::warn!(turn_id = %id, "Concept annotation initialization database update failed");
                return AnnotationState {
                    concept_annotations: initial,
                    concept_annotation_status: "failed",
                };
            }
        }

        if let Some(permit) = permit {
            let job = self.clone();
            let answer = answer.to_owned();
            let initial = initial.clone();
            tokio::spawn(async move {
                job.enrich_concepts(id, answer, initial, permit).await;
            });
        }
        AnnotationState {
            concept_annotations: initial,
            concept_annotation_status: status,
        }
    }

    /// Enriches a completed answer while holding its concurrency slot through the save.
    async fn enrich_concepts(
        self,
        id: Uuid,
        answer: String,
        initial: Vec<String>,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) {
        // Keep this job counted as busy until the AI request and database save finish.
        let _permit = permit;
        let proposed = self
            .llm
            .concept_terms(
                &answer,
                &self.prompt,
                &self.excluded,
                MAX_CONCEPTS.saturating_sub(initial.len()),
                &initial,
            )
            .await;
        let (terms, outcome) = match proposed {
            Some(proposed) if !proposed.is_empty() => (
                validate(&answer, initial.into_iter().chain(proposed), &self.excluded),
                "ready",
            ),
            Some(_) => (initial, "ready"),
            None => (initial, "failed"),
        };
        // Save only if the answer has not changed, the request is still pending,
        // and the 30-second save deadline has not passed.
        let saved = sqlx::query(
            "UPDATE turns
             SET concept_annotations = $2, concept_annotation_status = $3
             WHERE id = $1 AND status = 'completed' AND response = $4
               AND concept_annotation_status = 'pending'
               AND concept_annotation_requested_at > now() - make_interval(secs => $5)",
        )
        .bind(id)
        .bind(sqlx::types::Json(terms))
        .bind(outcome)
        .bind(answer)
        .bind(CONCEPT_ANNOTATION_SAVE_DEADLINE_SECONDS)
        .execute(&self.pool)
        .await;
        match saved {
            Ok(result) if result.rows_affected() == 1 => {}
            Ok(_) => {
                tracing::debug!(turn_id = %id, "Concept annotation save skipped: answer changed or request no longer current")
            }
            Err(_) => {
                tracing::warn!(turn_id = %id, "Concept annotation save database update failed")
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/concepts.rs"]
mod tests;
