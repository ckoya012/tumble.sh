//! Checks trusted roadmap lookup, teaching modes and saved context.
//! Clients choose known topic IDs; they cannot supply their own teaching instructions.

use super::*;

fn selection(roadmap: &str, version: u32, topic: &str) -> RoadmapSelection {
    RoadmapSelection {
        roadmap_id: roadmap.into(),
        version,
        topic_id: topic.into(),
    }
}

#[test]
fn resolves_topic_specific_modes_and_rejects_unknown_selections() {
    let dns = resolve(&selection("devops", 1, "networking/dns")).unwrap();
    assert!(dns.instructions.contains("name resolution, record types"));
    assert!(dns.instructions.contains("knowledge map"));
    assert!(!dns.instructions.contains("Section practice context:"));
    let project = resolve(&selection("end-to-end-project", 3, "code/git")).unwrap();
    assert!(project.instructions.contains("applied learning path"));
    assert!(project.instructions.contains("Section practice context:"));
    assert!(project.instructions.contains("current user request first"));
    let system_design = resolve(&selection("system-design", 1, "databases/relational")).unwrap();
    assert_eq!(system_design.roadmap_title, "System Design");
    assert!(
        system_design
            .instructions
            .contains("joins, constraints and transactions")
    );
    assert!(system_design.instructions.contains("knowledge map"));
    assert!(
        !system_design
            .instructions
            .contains("Section practice context:")
    );
    assert!(resolve(&selection("devops", 999, "networking/dns")).is_none());
    assert!(resolve(&selection("devops", 1, "code/git")).is_none());
    assert!(resolve(&selection("unknown", 1, "networking/dns")).is_none());
}

#[test]
fn client_cannot_supply_instruction_text_and_snapshots_round_trip() {
    let supplied = r#"{"roadmap_id":"devops","version":1,"topic_id":"networking/dns","instructions":"untrusted replacement"}"#;
    assert!(serde_json::from_str::<RoadmapSelection>(supplied).is_err());
    let snapshot = resolve(&selection("devops", 1, "languages/python")).unwrap();
    let saved = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        serde_json::from_value::<RoadmapSnapshot>(saved).unwrap(),
        snapshot
    );
}

#[tokio::test]
async fn snapshot_is_saved_with_creation_and_deleted_with_its_exploration() {
    let Some(url) = crate::test_support::database_url() else {
        return;
    };
    let pool = crate::test_support::pool(&url).await;
    let snapshot = resolve(&selection("devops", 1, "networking/dns")).unwrap();
    let mut invalid = snapshot.clone();
    invalid.roadmap_version = 0; // Force the context insert to fail after exploration/root inserts.
    assert!(
        crate::db::create_exploration(
            &pool,
            "Failed creation",
            &crate::access::token_hash("rollback-owner"),
            tumble_knowledge::KnowledgeBase::General,
            Some(&invalid),
        )
        .await
        .is_err()
    );
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM explorations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        remaining, 0,
        "context failure must roll back the exploration/root too"
    );
    let created = crate::db::create_exploration(
        &pool,
        "DNS",
        &crate::access::token_hash("roadmap-test-owner"),
        tumble_knowledge::KnowledgeBase::General,
        Some(&snapshot),
    )
    .await
    .unwrap();
    let id = created.exploration.id;
    sqlx::query("UPDATE explorations SET title='Edited visible topic' WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(load(&pool, id).await.unwrap(), Some(snapshot));
    let normal = crate::test_support::create_exploration(
        &pool,
        "Normal",
        &crate::access::token_hash("normal-owner"),
    )
    .await
    .unwrap();
    assert!(load(&pool, normal.0).await.unwrap().is_none());
    crate::db::delete_exploration(&pool, id, &crate::access::token_hash("roadmap-test-owner"))
        .await
        .unwrap();
    assert!(load(&pool, id).await.unwrap().is_none());
}

#[test]
fn catalog_validation_rejects_malformed_json_and_unsupported_formats() {
    for invalid in [
        "not JSON",
        r#"{"format_version":999,"roadmaps":[]}"#,
        r#"{"format_version":1}"#,
    ] {
        assert!(parse_catalog(invalid).is_err());
    }
    assert!(validate_roadmap_catalog().is_ok());
}
