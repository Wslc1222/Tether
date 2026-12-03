use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub(crate) const QUERIES: &[&str] = &[
    "brains.list",
    "core.list_pending_approvals",
    "core.list_pending_questions",
    "core.all_session_usages",
    "core.get_permission_mode",
];

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Snapshot {
    workspaces: Vec<Value>,
    workspace_groups: Vec<Value>,
    sessions: Vec<Value>,
    runners: Vec<Value>,
    accounts: Vec<Value>,
    brains: Vec<Value>,
    brain_statuses: Vec<Value>,
    pending_approvals: Vec<Value>,
    pending_questions: Vec<Value>,
    usages: Map<String, Value>,
    permission_mode: String,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            workspaces: Vec::new(),
            workspace_groups: Vec::new(),
            sessions: Vec::new(),
            runners: Vec::new(),
            accounts: Vec::new(),
            brains: Vec::new(),
            brain_statuses: Vec::new(),
            pending_approvals: Vec::new(),
            pending_questions: Vec::new(),
            usages: Map::new(),
            permission_mode: "cli_default".into(),
        }
    }
}

impl Snapshot {
    pub(crate) fn initialize(&mut self, initial: Value) {
        let Ok(mut snapshot) = serde_json::from_value::<Self>(initial) else {
            return;
        };
        for session in &snapshot.sessions {
            if let Some(id) = session["id"].as_str() {
                let usage = &session["usage"];
                if !usage.is_null() {
                    snapshot.usages.entry(id).or_insert_with(|| usage.clone());
                }
            }
        }
        *self = snapshot;
    }

    pub(crate) fn affected_query(event: &str) -> Option<&'static str> {
        match event {
            "core.usage_updated" | "core.session_deleted" | "core.workspace_changed" => {
                Some("core.all_session_usages")
            }
            "core.question_updated" => Some("core.list_pending_questions"),
            "core.approval_updated" => Some("core.list_pending_approvals"),
            "brains.status_changed" => Some("brains.list"),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn replay_query_event(&mut self, event: &str, params: &Value) {
        match event {
            // Only the usage map was replaced by the query. The live sessions already reflect
            // these deletions, including workspace cascades with no session_deleted events.
            "core.session_deleted" => {
                if let Some(id) = params["session_id"].as_str() {
                    self.usages.remove(id);
                }
            }
            "core.workspace_changed" => {
                let sessions: HashSet<_> = self
                    .sessions
                    .iter()
                    .filter_map(|session| session["id"].as_str())
                    .collect();
                self.usages.retain(|id, _| sessions.contains(id.as_str()));
            }
            _ => self.apply_event(event, params),
        }
    }

    pub(crate) fn apply_query(&mut self, method: &str, result: Value) {
        match method {
            "brains.list" => {
                #[derive(Deserialize)]
                struct BrainsList {
                    brains: Vec<Value>,
                    statuses: Vec<Value>,
                }
                if let Ok(result) = serde_json::from_value::<BrainsList>(result) {
                    self.brains = result.brains;
                    self.brain_statuses = result.statuses;
                }
            }
            "core.list_pending_approvals" | "core.list_pending_questions" => {
                if let Value::Object(controls) = result {
                    let destination = if method == "core.list_pending_approvals" {
                        &mut self.pending_approvals
                    } else {
                        &mut self.pending_questions
                    };
                    *destination = controls.into_values().collect();
                }
            }
            "core.all_session_usages" => {
                if let Value::Object(usages) = result {
                    for session in &mut self.sessions {
                        if let Some(usage) = session["id"].as_str().and_then(|id| usages.get(id)) {
                            session["usage"] = usage.clone();
                        }
                    }
                    self.usages = usages;
                }
            }
            "core.get_permission_mode" | "core.set_permission_mode" => {
                let mode = if method == "core.get_permission_mode" {
                    &result
                } else {
                    &result["mode"]
                };
                if let Some(mode) = mode.as_str() {
                    self.permission_mode = mode.into();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn apply_event(&mut self, event: &str, params: &Value) {
        match event {
            "core.session_updated" => {
                let session = &params["session"];
                if let Some(id) = session["id"].as_str() {
                    replace_entry(&mut self.sessions, "id", id, session);
                }
            }
            "core.session_deleted" => {
                if let Some(id) = params["session_id"].as_str() {
                    replace_entry(&mut self.sessions, "id", id, &Value::Null);
                    self.usages.remove(id);
                    replace_entry(&mut self.pending_approvals, "session_id", id, &Value::Null);
                    replace_entry(&mut self.pending_questions, "session_id", id, &Value::Null);
                }
            }
            "core.usage_updated" => {
                if let (Some(id), Some(usage)) =
                    (params["session_id"].as_str(), params.get("usage"))
                {
                    self.usages.insert(id.into(), usage.clone());
                    if let Some(session) =
                        self.sessions.iter_mut().find(|session| session["id"] == id)
                    {
                        session["usage"] = usage.clone();
                    }
                }
            }
            "core.account_updated" => {
                let account = &params["account"];
                if let Some(id) = account["runner_id"].as_str() {
                    replace_entry(&mut self.accounts, "runner_id", id, account);
                }
            }
            "core.runners_updated" => {
                if let Some(runners) = params["runners"].as_array() {
                    let removed = removed_ids(&self.runners, runners);
                    self.accounts.retain(|account| {
                        account["runner_id"]
                            .as_str()
                            .is_none_or(|id| !removed.contains(id))
                    });
                    self.runners.clone_from(runners);
                }
            }
            "core.workspace_changed" => {
                if let Some(workspaces) = params["workspaces"].as_array() {
                    let removed = removed_ids(&self.workspaces, workspaces);
                    // Removing a workspace cascades to its sessions. The host only emits this event.
                    self.sessions.retain(|session| {
                        if session["workspace_id"]
                            .as_str()
                            .is_none_or(|id| !removed.contains(id))
                        {
                            return true;
                        }
                        if let Some(id) = session["id"].as_str() {
                            self.usages.remove(id);
                        }
                        false
                    });
                    self.workspaces.clone_from(workspaces);
                }
                if let Some(groups) = params["workspace_groups"].as_array() {
                    self.workspace_groups.clone_from(groups);
                }
            }
            "core.approval_updated" | "core.question_updated" => {
                if let Some(id) = params["session_id"].as_str() {
                    let (controls, field) = if event == "core.approval_updated" {
                        (&mut self.pending_approvals, "approval")
                    } else {
                        (&mut self.pending_questions, "question")
                    };
                    if let Some(value) = params.get(field) {
                        replace_entry(controls, "session_id", id, value);
                    }
                }
            }
            "brains.status_changed" => {
                let status = &params["status"];
                if let Some(id) = status["brain_id"].as_str() {
                    replace_entry(&mut self.brain_statuses, "brain_id", id, status);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn value(&self) -> Value {
        json!(self)
    }
}

fn replace_entry(entries: &mut Vec<Value>, field: &str, id: &str, value: &Value) {
    let index = entries.iter().position(|entry| entry[field] == id);
    match (index, value) {
        (Some(index), Value::Null) => {
            entries.remove(index);
        }
        (Some(index), value) => entries[index] = value.clone(),
        (None, Value::Null) => {}
        (None, value) => entries.push(value.clone()),
    }
}

fn removed_ids<'a>(previous: &'a [Value], current: &[Value]) -> HashSet<&'a str> {
    let current: HashSet<_> = current
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    previous
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .filter(|id| !current.contains(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplements_the_initial_snapshot_and_applies_live_control_changes() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({"sessions":[{"id":"s1","usage":{"total":1}}]}));
        snapshot.apply_query(
            "brains.list",
            json!({
                "brains":[{"id":"mobile","display_name":"手机"}],
                "statuses":[{"brain_id":"mobile","state":"disconnected"}],
            }),
        );
        snapshot.apply_query(
            "core.list_pending_questions",
            json!({
                "s1":{"session_id":"s1","question_id":"q1"},
            }),
        );
        snapshot.apply_query(
            "core.list_pending_approvals",
            json!({
                "s1":{"session_id":"s1","approval_id":"a1"},
            }),
        );
        snapshot.apply_query("core.get_permission_mode", json!("read_only"));
        let data = snapshot.value();
        assert_eq!(data["workspace_groups"], json!([]));
        assert_eq!(data["usages"]["s1"], json!({"total":1}));
        assert_eq!(data["brains"][0]["display_name"], "手机");
        assert_eq!(data["permission_mode"], "read_only");
        assert_eq!(data["pending_questions"][0]["question_id"], "q1");
        assert_eq!(data["pending_approvals"][0]["approval_id"], "a1");

        snapshot.apply_event(
            "core.question_updated",
            &json!({"session_id":"s1","question":null}),
        );
        snapshot.apply_event(
            "core.approval_updated",
            &json!({
                "session_id":"s1","approval":{"session_id":"s1","approval_id":"a2"},
            }),
        );
        snapshot.apply_event(
            "brains.status_changed",
            &json!({
                "status":{"brain_id":"mobile","state":"connected"},
            }),
        );
        snapshot.apply_event(
            "core.usage_updated",
            &json!({"session_id":"s1","usage":{"total":2}}),
        );
        snapshot.apply_query("core.set_permission_mode", json!({"mode":"auto_execute"}));
        let data = snapshot.value();
        assert_eq!(data["pending_questions"], json!([]));
        assert_eq!(
            data["pending_approvals"],
            json!([{"session_id":"s1","approval_id":"a2"}])
        );
        assert_eq!(
            data["brain_statuses"],
            json!([{"brain_id":"mobile","state":"connected"}])
        );
        assert_eq!(data["sessions"][0]["usage"], data["usages"]["s1"]);
        assert_eq!(data["usages"]["s1"]["total"], 2);
        assert_eq!(data["permission_mode"], "auto_execute");
    }

    #[test]
    fn removes_sessions_and_usage_when_a_workspace_is_deleted() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({
            "workspaces":[{"id":"old"},{"id":"keep"}],
            "sessions":[
                {"id":"s1","workspace_id":"old"},
                {"id":"s2","workspace_id":"keep"},
            ],
        }));
        snapshot.apply_query(
            "core.all_session_usages",
            json!({"s1":{"total":1},"s2":{"total":2}}),
        );
        snapshot.apply_event(
            "core.workspace_changed",
            &json!({
                "workspaces":[{"id":"keep"}],"workspace_groups":[{"id":"group"}],
            }),
        );
        let data = snapshot.value();
        assert_eq!(data["workspaces"], json!([{"id":"keep"}]));
        assert_eq!(data["workspace_groups"], json!([{"id":"group"}]));
        assert_eq!(
            data["sessions"],
            json!([{"id":"s2","workspace_id":"keep","usage":{"total":2}}])
        );
        assert_eq!(data["usages"], json!({"s2":{"total":2}}));

        snapshot.apply_event("core.session_deleted", &json!({"session_id":"s2"}));
        let data = snapshot.value();
        assert_eq!(data["sessions"], json!([]));
        assert_eq!(data["usages"], json!({}));
    }

    #[test]
    fn replaying_workspace_changes_does_not_remove_new_sessions() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({
            "workspaces": [{"id":"old"}],
            "sessions": [{"id":"stale","workspace_id":"old"}],
        }));
        let deletion = json!({"workspaces":[]});
        let addition = json!({"workspaces":[{"id":"new"}]});
        snapshot.apply_event("core.workspace_changed", &deletion);
        snapshot.apply_event("core.workspace_changed", &addition);
        snapshot.apply_event(
            "core.session_updated",
            &json!({"session":{"id":"current","workspace_id":"new"}}),
        );

        snapshot.apply_query("core.all_session_usages", json!({"stale":{"total":1}}));
        snapshot.replay_query_event("core.workspace_changed", &deletion);
        snapshot.replay_query_event("core.workspace_changed", &addition);

        let data = snapshot.value();
        assert_eq!(data["workspaces"], json!([{"id":"new"}]));
        assert_eq!(
            data["sessions"],
            json!([{"id":"current","workspace_id":"new"}])
        );
        assert_eq!(data["usages"], json!({}));
    }
}
