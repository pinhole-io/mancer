use super::*;
use porque::ideas::{InMemoryIdeaMemoryReader, ScriptedModelClient};
use std::sync::Mutex;

fn make_goal(id: Uuid, statement: &str, timestamp_rfc3339: &str) -> Result<GoalRecord, String> {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "statement": statement,
        "goal_type": IDEA_TOPIC_GOAL_TYPE,
        "status": "active",
        "confidence": 0.9,
        "derived_from": [],
        "created_at": timestamp_rfc3339,
        "updated_at": timestamp_rfc3339,
    }))
    .map_err(|err| err.to_string())
}

#[derive(Default)]
struct FakeGoalStore {
    goals: Mutex<Vec<GoalRecord>>,
    tick: Mutex<u32>,
}

impl FakeGoalStore {
    fn next_timestamp(&self) -> String {
        let mut t = self.tick.lock().unwrap_or_else(|p| p.into_inner());
        *t += 1;
        let secs = *t;
        format!("2026-12-22T00:00:{secs:02}Z")
    }
}

impl GoalTopicStore for FakeGoalStore {
    async fn list_active_goals(&self, _scope: &AgentScope) -> Result<Vec<GoalRecord>, String> {
        Ok(self
            .goals
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|g| g.status == "active")
            .cloned()
            .collect())
    }

    async fn upsert_goal(&self, _scope: &AgentScope, row: UpsertGoal) -> Result<Uuid, String> {
        let ts = self.next_timestamp();
        let mut guard = self.goals.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = row.id
            && let Some(existing) = guard.iter_mut().find(|g| g.id == id)
        {
            let created = existing.created_at.to_rfc3339();
            let patched: GoalRecord = serde_json::from_value(serde_json::json!({
                "id": id,
                "statement": row.statement,
                "goal_type": row.goal_type,
                "status": row.status,
                "confidence": row.confidence,
                "derived_from": row.derived_from,
                "created_at": created,
                "updated_at": ts,
            }))
            .map_err(|err| err.to_string())?;
            *existing = patched;
            return Ok(id);
        }
        let id = row.id.unwrap_or_else(Uuid::new_v4);
        let created: GoalRecord = serde_json::from_value(serde_json::json!({
            "id": id,
            "statement": row.statement,
            "goal_type": row.goal_type,
            "status": row.status,
            "confidence": row.confidence,
            "derived_from": row.derived_from,
            "created_at": ts,
            "updated_at": ts,
        }))
        .map_err(|err| err.to_string())?;
        guard.push(created);
        Ok(id)
    }
}

#[tokio::test]
async fn saved_topic_selection_picks_oldest_and_rotates_to_back() -> Result<(), String> {
    let store = FakeGoalStore::default();
    let older_id = Uuid::new_v4();
    let newer_id = Uuid::new_v4();
    store
        .goals
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .extend([
            make_goal(newer_id, "Newer topic", "2026-12-20T00:00:00Z")?,
            make_goal(older_id, "Oldest waiting topic", "2026-12-10T00:00:00Z")?,
        ]);

    let reader = InMemoryIdeaMemoryReader::new();
    let model = ScriptedModelClient::new();

    let (first, first_id) =
        select_background_topic(&store, &reader, &model, &AgentScope::Chief).await?;
    assert_eq!(first, "Oldest waiting topic");
    assert_eq!(first_id, Some(older_id));

    let (second, second_id) =
        select_background_topic(&store, &reader, &model, &AgentScope::Chief).await?;
    assert_eq!(second, "Newer topic");
    assert_eq!(second_id, Some(newer_id));
    Ok(())
}

#[tokio::test]
async fn proposes_topic_from_recent_and_contested_memories_when_no_topics_saved()
-> Result<(), String> {
    let store = FakeGoalStore::default();
    let mut reader = InMemoryIdeaMemoryReader::new();
    reader.push_memory(
        &AgentScope::Owner,
        "Local CI spends 8 minutes rebuilding unchanged crates",
        Some("ci"),
        false,
        false,
    );
    reader.push_memory(
        &AgentScope::Chief,
        "Shared cargo target dir vs per-worktree isolation",
        Some("ci"),
        true,
        false,
    );
    let model = ScriptedModelClient::new();
    model.push_ok("Content-addressed shared Cargo artifact cache across isolated worktrees");

    let (topic, goal_id) =
        select_background_topic(&store, &reader, &model, &AgentScope::Chief).await?;
    assert_eq!(goal_id, None);
    assert!(topic.contains("Cargo"));
    Ok(())
}

#[test]
fn idea_rows_include_ids_status_sources_and_parent() {
    let idea_id = Uuid::new_v4();
    let idea: porque::ideas::IdeaRecord = serde_json::from_value(serde_json::json!({
        "id": idea_id,
        "run_id": Uuid::new_v4(),
        "agent_id": "chief",
        "claim": "Skip-list eviction for critical tokens",
        "mechanism": "Keep a skip list of user-marked tokens during cache eviction",
        "is_wild": false,
        "is_code": false,
        "novelty_rationale": "token-aware",
        "sources": [{
            "title": "Parent source",
            "url": "https://example.org/parent",
            "source": "web"
        }],
        "closest_match": null,
        "status": "selected",
        "rejection_reason": null,
        "test_status": "user_test_provided",
        "evidence": "run bench",
        "user_outcome": null,
        "outcome_note": null,
        "parent_idea_id": null,
        "created_at": "2026-12-30T00:00:00Z",
        "updated_at": "2026-12-30T00:00:00Z"
    }))
    .expect("idea record");
    let rows = idea_rows(&[idea]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], idea_id.to_string());
    assert_eq!(rows[0]["claim"], "Skip-list eviction for critical tokens");
    assert_eq!(rows[0]["status"], "selected");
    assert_eq!(rows[0]["sources"][0]["url"], "https://example.org/parent");
    assert!(rows[0]["parent_idea_id"].is_null());
}

async fn insert_scoped_idea(
    store: &porque::ideas::InMemoryIdeaStore,
    scope: &AgentScope,
) -> Result<porque::ideas::IdeaRecord, String> {
    let run = store
        .create_run(scope, "parent topic", None)
        .await
        .map_err(|err| err.to_string())?;
    store
        .insert_idea(
            scope,
            porque::ideas::NewIdeaRecord {
                run_id: run.id,
                claim: "Skip-list eviction for critical tokens".into(),
                mechanism: "Keep a skip list of user-marked tokens during cache eviction".into(),
                is_wild: false,
                is_code: false,
                novelty_rationale: "token-aware".into(),
                sources: vec![],
                closest_match: None,
                status: porque::ideas::IdeaStatus::Selected,
                rejection_reason: None,
                test_status: porque::ideas::IdeaTestStatus::UserTestProvided,
                evidence: "run bench".into(),
                embedding: vec![1.0, 0.0],
                parent_idea_id: None,
            },
        )
        .await
        .map_err(|err| err.to_string())
}

#[tokio::test]
async fn expand_and_followups_reject_missing_or_foreign_scope_ids() -> Result<(), String> {
    let store = porque::ideas::InMemoryIdeaStore::new();
    let chief_idea = insert_scoped_idea(&store, &AgentScope::Chief).await?;
    let owner_idea = insert_scoped_idea(&store, &AgentScope::Owner).await?;
    let missing = Uuid::new_v4();

    let loaded = require_idea_in_scope(&store, chief_idea.id).await?;
    assert_eq!(loaded.id, chief_idea.id);

    let missing_err = require_idea_in_scope(&store, missing)
        .await
        .expect_err("missing idea");
    assert!(missing_err.contains("not found in scope"));

    let foreign_err = require_idea_in_scope(&store, owner_idea.id)
        .await
        .expect_err("foreign idea");
    assert!(foreign_err.contains("not found in scope"));
    Ok(())
}
