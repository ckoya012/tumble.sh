//! Looks up trusted roadmap topics and builds their teaching instructions.
//! The generated catalog comes from the frontend's authored roadmap definitions.
//! Each new roadmap chat saves a copy of its context so future catalog edits do not change it.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::db::DbError;

// The generated catalog and saved teaching snapshots have independent format contracts.
const CATALOG_FORMAT_VERSION: u32 = 1;
const SNAPSHOT_FORMAT_VERSION: u32 = 1;
const MAX_ROADMAP_ID_BYTES: usize = 80;
const MAX_TOPIC_ID_BYTES: usize = 160;

const KNOWLEDGE_GUIDANCE: &str = concat!(
    "This is a knowledge map. Teach what the selected concept is, why it matters, how it works and its ",
    "important trade-offs. Use a simple, topic-specific example. Do not turn conceptual learning into a ",
    "mandatory hands-on assignment.",
);

const PROJECT_GUIDANCE: &str = concat!(
    "This is an applied learning path. Relate the selected step to building and delivering a small app. ",
    "Use one safe local example and a small, verifiable exercise when useful. Treat the section practice ",
    "as background for this step, not a demand to complete the whole stage. Do not assume prior steps or ",
    "the learner's code are complete. Never request real credentials or changes to production resources.",
);

const SHARED_TEACHING_RULES: &str = concat!(
    "Assume beginner-to-intermediate knowledge, define new terms and avoid substituting a generic subject",
    " overview for the selected goal. For an introductory lesson, finish with a short topic-specific ",
    "comprehension check. Answer the current user request first: follow-ups, edits and child branches may",
    " change the immediate subject. Use this context as background, not a reason to repeat the root ",
    "lesson, force an exercise on a narrow question or redirect unrelated branches. These instructions ",
    "supplement, and do not replace, the application's source-safety and conversation rules.",
);

/// Client-selected IDs only; teaching instructions are looked up on the server.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoadmapSelection {
    pub roadmap_id: String,
    pub version: u32,
    pub topic_id: String,
}

/// A saved copy of the selected curriculum context used throughout this chat.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct RoadmapSnapshot {
    pub format_version: u32,
    pub roadmap_id: String,
    pub roadmap_version: u32,
    pub roadmap_title: String,
    pub section_id: String,
    pub topic_id: String,
    pub topic_title: String,
    pub instructions: String,
}

#[derive(Deserialize)]
struct Catalog {
    format_version: u32,
    roadmaps: Vec<Curriculum>,
}
#[derive(Deserialize)]
struct Curriculum {
    id: String,
    version: u32,
    kind: Kind,
    title: String,
    sections: Vec<Section>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Project,
    Knowledge,
}
#[derive(Deserialize)]
struct Section {
    id: String,
    title: String,
    objective: String,
    guidance: String,
    practice: String,
    topics: Vec<Topic>,
}
#[derive(Deserialize)]
struct Topic {
    id: String,
    title: String,
    objective: String,
}

/// Parses catalog JSON and rejects formats this executable does not understand.
fn parse_catalog(text: &str) -> Result<Catalog, String> {
    let catalog: Catalog = serde_json::from_str(text)
        .map_err(|error| format!("Roadmap catalog JSON is invalid: {error}"))?;
    if catalog.format_version != CATALOG_FORMAT_VERSION {
        return Err(format!(
            "Unsupported roadmap catalog format: expected {CATALOG_FORMAT_VERSION}, got {}",
            catalog.format_version,
        ));
    }
    Ok(catalog)
}

/// Caches either the parsed catalog or its error, without panicking inside a request.
fn catalog() -> Result<&'static Catalog, &'static str> {
    static CATALOG: OnceLock<Result<Catalog, String>> = OnceLock::new();
    CATALOG
        .get_or_init(|| parse_catalog(include_str!("../roadmaps.generated.json")))
        .as_ref()
        .map_err(String::as_str)
}

/// Validates the embedded roadmap catalog before the API server connects or accepts requests.
pub fn validate_roadmap_catalog() -> Result<(), std::io::Error> {
    catalog()
        .map(|_| ())
        .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidData, message))
}

/// Accepts only a known roadmap version and topic, then builds a frozen teaching context.
pub(crate) fn resolve(selection: &RoadmapSelection) -> Option<RoadmapSnapshot> {
    if selection.roadmap_id.len() > MAX_ROADMAP_ID_BYTES
        || selection.topic_id.len() > MAX_TOPIC_ID_BYTES
    {
        return None;
    }
    let roadmap = catalog().ok()?.roadmaps.iter().find(|roadmap| {
        roadmap.id == selection.roadmap_id && roadmap.version == selection.version
    })?;
    let (section, topic) = roadmap.sections.iter().find_map(|section| {
        section
            .topics
            .iter()
            .find(|topic| topic.id == selection.topic_id)
            .map(|topic| (section, topic))
    })?;
    let (mode, practice) = match roadmap.kind {
        Kind::Knowledge => (KNOWLEDGE_GUIDANCE, String::new()),
        Kind::Project => (
            PROJECT_GUIDANCE,
            format!("\nSection practice context: {}", section.practice),
        ),
    };
    let instructions = format!(
        "Roadmap teaching context (server-curated, pinned at conversation creation):\nRoadmap: {:?} (curriculum version {}).\nRoot topic: {:?}.\nSection: {:?}.\nTopic learning goal: {}\nSection background: {}\nSection guidance: {}{}\n{}\n{SHARED_TEACHING_RULES}",
        roadmap.title,
        roadmap.version,
        topic.title,
        section.title,
        topic.objective,
        section.objective,
        section.guidance,
        practice,
        mode,
    );
    Some(RoadmapSnapshot {
        format_version: SNAPSHOT_FORMAT_VERSION,
        roadmap_id: roadmap.id.clone(),
        roadmap_version: roadmap.version,
        roadmap_title: roadmap.title.clone(),
        section_id: section.id.clone(),
        topic_id: topic.id.clone(),
        topic_title: topic.title.clone(),
        instructions,
    })
}

/// Called only after the normal generation write-authorization/preflight checks.
pub(crate) async fn load(
    pool: &PgPool,
    exploration: Uuid,
) -> Result<Option<RoadmapSnapshot>, DbError> {
    let row = sqlx::query_scalar::<_, sqlx::types::Json<RoadmapSnapshot>>(
        "SELECT snapshot FROM exploration_roadmaps WHERE exploration_id=$1",
    )
    .bind(exploration)
    .fetch_optional(pool)
    .await?;
    let snapshot = row.map(|row| row.0);
    if snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.format_version != SNAPSHOT_FORMAT_VERSION)
    {
        return Err(DbError::Sqlx(sqlx::Error::Decode(
            "Unsupported roadmap context format".into(),
        )));
    }
    Ok(snapshot)
}

#[cfg(test)]
#[path = "tests/roadmap.rs"]
mod tests;
