use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
};

pub(crate) const QUERIES: &[&str] = &[
    "bots.list",
    "plugins.list",
    "core.list_pending_approvals",
    "core.list_pending_questions",
    "core.all_session_usages",
    "core.get_permission_mode",
];

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SnapshotMode {
    #[default]
    Full,
    Compact,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct SessionListParams {
    workspace_id: Option<String>,
    filter: SessionFilter,
    query: Option<String>,
    #[serde(deserialize_with = "deserialize_session_offset")]
    offset: usize,
    limit: Option<usize>,
}

fn deserialize_session_offset<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<usize, D::Error> {
    usize::try_from(i32::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SessionFilter {
    #[default]
    All,
    Pending,
    Running,
}

#[derive(Default, Serialize)]
struct WorkspaceActivity {
    pending: usize,
    running: usize,
    latest_updated_at_ms: u64,
}

#[derive(Serialize)]
pub(crate) struct SessionSummary<'a> {
    session_total: usize,
    list_revision: u64,
    workspace_session_totals: BTreeMap<&'a str, usize>,
    workspace_activity: BTreeMap<&'a str, WorkspaceActivity>,
}

#[derive(Clone, Copy)]
struct SessionRow<'a> {
    session: &'a Value,
    id: &'a str,
    workspace_id: Option<&'a str>,
    pending: bool,
    running: bool,
    activity_ms: u64,
}

impl<'a> SessionRow<'a> {
    fn sort_key(&self) -> (Reverse<bool>, Reverse<bool>, Reverse<u64>, &'a str) {
        (
            Reverse(self.pending),
            Reverse(self.running),
            Reverse(self.activity_ms),
            self.id,
        )
    }
}

#[derive(Deserialize)]
#[serde(default)]
pub(crate) struct Snapshot {
    workspaces: Vec<Value>,
    workspace_groups: Vec<Value>,
    sessions: Vec<Value>,
    runners: Vec<Value>,
    accounts: Vec<Value>,
    bots: Vec<Value>,
    plugins: Vec<Value>,
    bot_statuses: Vec<Value>,
    pending_approvals: Vec<Value>,
    pending_questions: Vec<Value>,
    usages: Map<String, Value>,
    permission_mode: String,
    #[serde(skip)]
    list_revision: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            workspaces: Vec::new(),
            workspace_groups: Vec::new(),
            sessions: Vec::new(),
            runners: Vec::new(),
            accounts: Vec::new(),
            bots: Vec::new(),
            plugins: Vec::new(),
            bot_statuses: Vec::new(),
            pending_approvals: Vec::new(),
            pending_questions: Vec::new(),
            usages: Map::new(),
            permission_mode: "cli_default".into(),
            list_revision: 1,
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

    pub(crate) fn replay_query_event(&mut self, method: &str, event: &str, params: &Value) {
        // 仅重放当前查询覆盖的字段，不能回退其他查询已经处理的后续事件。
        match (method, event) {
            (
                "core.list_pending_approvals" | "core.list_pending_questions",
                "core.session_deleted",
            ) => {
                if let Some(id) = params["session_id"].as_str() {
                    let pending = if method == "core.list_pending_approvals" {
                        &mut self.pending_approvals
                    } else {
                        &mut self.pending_questions
                    };
                    replace_entry(pending, "session_id", id, &Value::Null);
                }
            }
            ("core.all_session_usages", "core.session_deleted") => {
                if let Some(id) = params["session_id"].as_str() {
                    self.usages.remove(id);
                }
            }
            ("core.all_session_usages", "core.workspace_changed") => {
                let sessions: HashSet<_> = self
                    .sessions
                    .iter()
                    .filter_map(|session| session["id"].as_str())
                    .collect();
                self.usages.retain(|id, _| sessions.contains(id.as_str()));
            }
            ("core.all_session_usages", "core.usage_updated")
            | ("core.list_pending_questions", "core.question_updated")
            | ("core.list_pending_approvals", "core.approval_updated")
            | ("core.get_permission_mode", "core.permission_mode_updated")
            | ("plugins.list", "plugins.changed")
            | ("bots.list", "bots.status_changed") => self.update_from_event(event, params),
            _ => {}
        }
    }

    // 只比较本次查询负责的字段，避免实时事件或无关的会话变化触发重复同步。
    pub(crate) fn query_state(&self, method: &str) -> Value {
        match method {
            "plugins.list" => json!(self.plugins),
            "bots.list" => json!([self.bots, self.bot_statuses]),
            "core.list_pending_approvals" => json!(self.pending_approvals),
            "core.list_pending_questions" => json!(self.pending_questions),
            "core.all_session_usages" => Value::Object(self.usages.clone()),
            "core.get_permission_mode" => json!(self.permission_mode),
            _ => unreachable!(),
        }
    }

    pub(crate) fn apply_query(&mut self, method: &str, mut result: Value) {
        match method {
            "plugins.list" => {
                if let Some(Value::Array(plugins)) = result.get_mut("plugins").map(Value::take) {
                    self.plugins = plugins;
                }
            }
            "bots.list" => {
                #[derive(Deserialize)]
                struct BotsList {
                    bots: Vec<Value>,
                    statuses: Vec<Value>,
                }
                if let Ok(result) = serde_json::from_value::<BotsList>(result) {
                    self.bots = result.bots;
                    self.bot_statuses = result.statuses;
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
                        if let Some(id) = session["id"].as_str() {
                            if let Some(usage) = usages.get(id) {
                                session["usage"] = usage.clone();
                            } else if session.get("usage").is_some() {
                                session["usage"] = Value::Null;
                            }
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

    pub(crate) fn apply_event(&mut self, event: &str, params: &Value) -> bool {
        self.update_from_event(event, params);
        let list_changed = matches!(
            event,
            "core.session_updated"
                | "core.session_deleted"
                | "core.approval_updated"
                | "core.question_updated"
                | "core.workspace_changed"
        );
        if list_changed {
            self.list_revision += 1;
        }
        list_changed
    }

    fn update_from_event(&mut self, event: &str, params: &Value) {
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
            "core.permission_mode_updated" => {
                if let Some(mode) = params["mode"].as_str() {
                    self.permission_mode = mode.into();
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
            "plugins.changed" => {
                if let Some(id) = params["plugin_id"].as_str() {
                    let plugin = if params["change"] == "removed" {
                        &Value::Null
                    } else {
                        &params["plugin"]
                    };
                    replace_entry(&mut self.plugins, "id", id, plugin);
                }
            }
            "bots.status_changed" => {
                let status = &params["status"];
                if let Some(id) = status["bot_id"].as_str() {
                    replace_entry(&mut self.bot_statuses, "bot_id", id, status);
                }
            }
            _ => {}
        }
    }

    fn session_rows(&self) -> impl Iterator<Item = SessionRow<'_>> {
        let pending: HashSet<_> = self
            .pending_approvals
            .iter()
            .chain(&self.pending_questions)
            .filter_map(|control| control["session_id"].as_str())
            .collect();
        self.sessions.iter().filter_map(move |session| {
            let id = session["id"].as_str()?;
            Some(SessionRow {
                session,
                id,
                workspace_id: session["workspace_id"].as_str(),
                pending: pending.contains(id),
                running: session["status"] == "running",
                activity_ms: ["created_at_ms", "updated_at_ms", "last_attention_at_ms"]
                    .into_iter()
                    .filter_map(|key| session[key].as_u64())
                    .max()
                    .unwrap_or(0),
            })
        })
    }

    fn session_with_usage(&self, row: &SessionRow<'_>) -> Value {
        let mut session = row.session.clone();
        if let Some(usage) = self.usages.get(row.id) {
            session["usage"] = usage.clone();
        } else if session.get("usage").is_none() {
            session["usage"] = Value::Null;
        }
        session
    }

    pub(crate) fn summary(&self) -> SessionSummary<'_> {
        self.summarize_rows(self.session_rows())
    }

    fn summarize_rows<'a>(
        &'a self,
        rows: impl Iterator<Item = SessionRow<'a>>,
    ) -> SessionSummary<'a> {
        let workspace_ids = self
            .workspaces
            .iter()
            .filter_map(|workspace| workspace["id"].as_str());
        let mut workspace_session_totals: BTreeMap<_, usize> =
            workspace_ids.clone().map(|id| (id, 0)).collect();
        let mut workspace_activity: BTreeMap<_, WorkspaceActivity> = workspace_ids
            .map(|id| (id, WorkspaceActivity::default()))
            .collect();
        for row in rows {
            if let Some(workspace_id) = row.workspace_id {
                *workspace_session_totals.entry(workspace_id).or_default() += 1;
                let activity = workspace_activity.entry(workspace_id).or_default();
                activity.pending += usize::from(row.pending);
                activity.running += usize::from(row.running);
                activity.latest_updated_at_ms = activity.latest_updated_at_ms.max(row.activity_ms);
            }
        }
        SessionSummary {
            session_total: self.sessions.len(),
            list_revision: self.list_revision,
            workspace_session_totals,
            workspace_activity,
        }
    }

    pub(crate) fn value(&self, mode: SnapshotMode) -> Value {
        let mut rows = Vec::new();
        let summary = self.summarize_rows(self.session_rows().inspect(|row| {
            if matches!(mode, SnapshotMode::Compact) {
                rows.push(*row);
            }
        }));
        let (sessions, usages) = match mode {
            SnapshotMode::Full => (json!(self.sessions), json!(self.usages)),
            SnapshotMode::Compact => {
                let mut recent: Vec<_> = summary.workspace_activity.iter().collect();
                recent.sort_unstable_by_key(|(&id, activity)| {
                    (Reverse(activity.latest_updated_at_ms), id)
                });
                let mut shown: HashMap<_, usize> = recent
                    .into_iter()
                    .enumerate()
                    .filter(|(index, (_, activity))| {
                        *index < 2 || activity.pending > 0 || activity.running > 0
                    })
                    .map(|(_, (&id, _))| (id, 0))
                    .collect();
                rows.retain(|row| {
                    row.pending
                        || row.running
                        || row.workspace_id.is_some_and(|id| shown.contains_key(id))
                });
                rows.sort_unstable_by_key(SessionRow::sort_key);
                let mut sessions = Vec::new();
                let mut usages = Map::new();
                for row in rows {
                    let active = row.pending || row.running;
                    if let Some(count) = row.workspace_id.and_then(|id| shown.get_mut(id)) {
                        if *count >= 5 && !active {
                            continue;
                        }
                        *count += 1;
                    }
                    let session = self.session_with_usage(&row);
                    if !session["usage"].is_null() {
                        usages.insert(row.id.into(), session["usage"].clone());
                    }
                    sessions.push(session);
                }
                (Value::Array(sessions), Value::Object(usages))
            }
        };

        let mut snapshot = json!({
            "workspaces": self.workspaces,
            "workspace_groups": self.workspace_groups,
            "runners": self.runners,
            "accounts": self.accounts,
            "bots": self.bots,
            "plugins": self.plugins,
            "bot_statuses": self.bot_statuses,
            "pending_approvals": self.pending_approvals,
            "pending_questions": self.pending_questions,
            "permission_mode": self.permission_mode,
            "session_total": summary.session_total,
            "list_revision": summary.list_revision,
            "workspace_session_totals": summary.workspace_session_totals,
            "workspace_activity": summary.workspace_activity,
        });
        snapshot["sessions"] = sessions;
        snapshot["usages"] = usages;
        snapshot
    }

    pub(crate) fn list_sessions(&self, params: SessionListParams) -> Value {
        let workspaces: HashMap<_, _> = self
            .workspaces
            .iter()
            .filter_map(|workspace| Some((workspace["id"].as_str()?, workspace["name"].as_str()?)))
            .collect();
        let bots: HashMap<_, _> = self
            .bots
            .iter()
            .filter_map(|bot| Some((bot["id"].as_str()?, bot["display_name"].as_str()?)))
            .collect();
        let query = params.query.as_deref().map(str::to_lowercase);
        let mut rows: Vec<_> = self
            .session_rows()
            .filter(|row| {
                params
                    .workspace_id
                    .as_deref()
                    .is_none_or(|id| Some(id) == row.workspace_id)
                    && match params.filter {
                        SessionFilter::All => true,
                        SessionFilter::Pending => row.pending,
                        SessionFilter::Running => row.running,
                    }
                    && query.as_deref().is_none_or(|query| {
                        query.is_empty()
                            || [
                                row.session["title"].as_str(),
                                row.session["runner_id"].as_str(),
                                row.session["model"].as_str(),
                                row.workspace_id.and_then(|id| workspaces.get(id).copied()),
                                row.session["origin"]["bot_id"]
                                    .as_str()
                                    .and_then(|id| bots.get(id).copied()),
                            ]
                            .into_iter()
                            .flatten()
                            .any(|field| field.to_lowercase().contains(query))
                    })
            })
            .collect();
        rows.sort_unstable_by_key(SessionRow::sort_key);
        let limit = params.limit.unwrap_or(10).clamp(1, 50);
        let sessions: Vec<_> = rows
            .iter()
            .skip(params.offset)
            .take(limit)
            .map(|row| self.session_with_usage(row))
            .collect();
        let next_offset = params.offset + sessions.len();
        json!({
            "sessions": sessions,
            "total": rows.len(),
            "offset": params.offset,
            "next_offset": next_offset,
            "has_more": next_offset < rows.len(),
            "revision": self.list_revision,
        })
    }

    pub(crate) fn probe(&self, host_info: Value) -> Value {
        let (mut pending_count, mut running_count) = (0, 0);
        for row in self.session_rows() {
            pending_count += usize::from(row.pending);
            running_count += usize::from(row.running);
        }
        let runner_ids: Vec<_> = self
            .runners
            .iter()
            .filter_map(|runner| runner["id"].as_str())
            .collect();
        json!({
            "type": "auth.probe_ok",
            "host_info": host_info,
            "runner_ids": runner_ids,
            "pending_count": pending_count,
            "running_count": running_count,
            "session_total": self.sessions.len(),
        })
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
    fn plugin_focus_survives_snapshot_refresh_and_clears_on_event() {
        let mut snapshot = Snapshot::default();
        let owner = json!({"id":"owner","enabled":true,"view_context":{"view":"plugin:owner","workspace_id":"w","session_id":"s","runner_ids":["local"]}});
        let before = json!({"plugins":[owner]});
        snapshot.apply_query("plugins.list", before.clone());
        assert_eq!(snapshot.value(SnapshotMode::Compact)["plugins"][0], owner);
        let mut next = owner.clone();
        next["view_context"]["session_id"] = Value::Null;
        let update = json!({"plugin_id":"owner","change":"view_context","plugin":next});
        assert!(!snapshot.apply_event("plugins.changed", &update));
        assert_eq!(snapshot.value(SnapshotMode::Full)["plugins"][0], next);
        snapshot.apply_query("plugins.list", before);
        snapshot.replay_query_event("plugins.list", "plugins.changed", &update);
        assert_eq!(snapshot.value(SnapshotMode::Compact)["plugins"][0], next);
        let disabled = json!({"id":"owner","enabled":false,"view_context":null});
        snapshot.apply_event(
            "plugins.changed",
            &json!({"plugin_id":"owner","change":"enabled","plugin":disabled}),
        );
        assert_eq!(
            snapshot.value(SnapshotMode::Compact)["plugins"][0],
            disabled
        );
    }

    #[test]
    fn compact_keeps_active_sessions_and_limits_history_to_expanded_workspaces() {
        let mut snapshot = Snapshot::default();
        let mut sessions = Vec::new();
        for (workspace, count, base) in [
            ("newest", 7, 200),
            ("recent", 7, 100),
            ("busy", 8, 0),
            ("archive", 1, 50),
        ] {
            for index in 0..count {
                sessions.push(json!({
                    "id": format!("{workspace}-{index}"), "workspace_id": workspace,
                    "status": if workspace == "busy" && index < 6 { "running" } else { "completed" },
                    "created_at_ms": base, "updated_at_ms": base + index,
                    "last_attention_at_ms": if workspace == "busy" { Some(20) } else { None },
                    "usage": {"total": index},
                }));
            }
        }
        snapshot.initialize(json!({
            "sessions": sessions,
            "workspaces":[{"id":"newest"},{"id":"recent"},{"id":"archive"},{"id":"busy"},{"id":"empty"}],
            "workspace_groups":[{"id":"group"}], "accounts":[{"runner_id":"agy"}],
            "runners":[{"id":"agy"}], "bots":[{"id":"mobile"}], "bot_statuses":[{"bot_id":"mobile"}],
            "pending_approvals":[{"session_id":"busy-0"}],
            "pending_questions":[{"session_id":"busy-0"},{"session_id":"busy-6"}],
            "permission_mode":"auto_execute",
        }));
        let compact = snapshot.value(SnapshotMode::Compact);
        let full = snapshot.value(SnapshotMode::Full);
        for key in [
            "workspaces",
            "workspace_groups",
            "accounts",
            "runners",
            "bots",
            "bot_statuses",
            "pending_approvals",
            "pending_questions",
            "permission_mode",
            "session_total",
            "list_revision",
            "workspace_session_totals",
            "workspace_activity",
        ] {
            assert_eq!(compact[key], full[key], "{key}");
        }
        assert_eq!(full["sessions"].as_array().unwrap().len(), 23);
        assert_eq!(compact["session_total"], 23);
        assert_eq!(
            compact["workspace_session_totals"],
            json!({"newest":7,"recent":7,"busy":8,"archive":1,"empty":0})
        );
        assert_eq!(
            compact["workspace_activity"]["busy"],
            json!({"pending":2,"running":6,"latest_updated_at_ms":20})
        );
        assert_eq!(
            compact["workspace_activity"]["empty"],
            json!({"pending":0,"running":0,"latest_updated_at_ms":0})
        );
        let rows = compact["sessions"].as_array().unwrap();
        let ids: Vec<_> = rows
            .iter()
            .map(|session| session["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "busy-0", "busy-6", "busy-1", "busy-2", "busy-3", "busy-4", "busy-5", "newest-6",
                "newest-5", "newest-4", "newest-3", "newest-2", "recent-6", "recent-5", "recent-4",
                "recent-3", "recent-2",
            ]
        );
        assert_eq!(compact["usages"].as_object().unwrap().len(), ids.len());
        for (row, id) in rows.iter().zip(ids) {
            assert_eq!(row["usage"], compact["usages"][id]);
        }
    }

    #[test]
    fn lists_global_search_matches_with_stable_offsets_and_filters() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({
            "workspaces": [{"id":"w1","name":"Studio"},{"id":"w2","name":"Archives"}],
            "bots": [{"id":"dot","display_name":"OpenAI Dot"}],
            "pending_approvals": [{"session_id":"pending"}],
            "sessions": [
                {"id":"b","workspace_id":"w2","title":"Review","runner_id":"agy","last_attention_at_ms":25},
                {"id":"pending","workspace_id":"w1","title":"Approval","status":"completed"},
                {"id":"working","workspace_id":"w1","status":"running","updated_at_ms":10},
                {"id":"a","workspace_id":"w2","model":"Model-X","origin":{"type":"bot","bot_id":"dot"},"has_bot_prompt":true,"created_at_ms":25,"usage":{"total":9}},
            ],
        }));
        let list = |params| snapshot.list_sessions(serde_json::from_value(params).unwrap());
        let id = |result: Value| result["sessions"][0]["id"].clone();
        let first = list(json!({"limit":2}));
        assert_eq!(first["revision"], 1);
        assert_eq!(first["sessions"][0]["id"], "pending");
        assert_eq!(first["sessions"][1]["id"], "working");
        assert_eq!(first["next_offset"], 2);
        assert_eq!(first["has_more"], true);
        let second = list(json!({"offset":first["next_offset"],"limit":2}));
        assert_eq!(second["revision"], first["revision"]);
        assert_eq!(second["sessions"][0]["id"], "a");
        assert_eq!(second["sessions"][0]["has_bot_prompt"], true);
        assert_eq!(second["sessions"][0]["usage"], json!({"total":9}));
        assert_eq!(second["sessions"][1]["id"], "b");
        assert_eq!(second["total"], 4);
        assert_eq!(second["has_more"], false);
        assert_eq!(
            id(list(json!({"filter":"pending","query":"STUDIO"}))),
            "pending"
        );
        assert_eq!(
            id(list(json!({"filter":"running","workspace_id":"w1"}))),
            "working"
        );
        assert_eq!(
            list(json!({"filter":"pending","workspace_id":"w2"}))["total"],
            0
        );
        for (query, expected) in [
            ("REVIEW", "b"),
            ("AGY", "b"),
            ("MODEL-X", "a"),
            ("oPENai doT", "a"),
        ] {
            assert_eq!(id(list(json!({"query":query}))), expected);
        }
        let zero = list(json!({"query":"ARCHIVES","limit":0}));
        assert_eq!(zero["total"], 2);
        assert_eq!(zero["next_offset"], 1);
        let past_end = list(json!({"offset":10}));
        assert_eq!(
            past_end,
            json!({"sessions":[],"total":4,"offset":10,"next_offset":10,"has_more":false,"revision":1})
        );
    }

    #[test]
    fn list_revision_advances_once_per_live_list_event_and_reaches_every_response() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({"list_revision":99,"workspaces":[{"id":"w1"}]}));
        assert_eq!(snapshot.value(SnapshotMode::Full)["list_revision"], 1);

        let session = json!({"id":"s1","workspace_id":"w1","updated_at_ms":42});
        let events = [
            ("core.session_updated", json!({"session":session})),
            (
                "core.session_updated",
                json!({"session":{ "title":"重命名", "id":"s1", "workspace_id":"w1", "updated_at_ms":42 }}),
            ),
            (
                "core.approval_updated",
                json!({"session_id":"s1","approval":{"session_id":"s1"}}),
            ),
            (
                "core.question_updated",
                json!({"session_id":"s1","question":{"session_id":"s1"}}),
            ),
            (
                "core.workspace_changed",
                json!({"workspaces":[{"id":"w1","name":"更新"}]}),
            ),
            ("core.session_deleted", json!({"session_id":"s1"})),
        ];
        for (index, (event, data)) in events.iter().enumerate() {
            let revision = index + 2;
            assert!(snapshot.apply_event(event, data));
            assert_eq!(json!(snapshot.summary())["list_revision"], revision);
            assert_eq!(
                snapshot.value(SnapshotMode::Compact)["list_revision"],
                revision
            );
            assert_eq!(
                snapshot.list_sessions(SessionListParams::default())["revision"],
                revision
            );
        }

        assert!(!snapshot.apply_event("core.usage_updated", &json!({})));
        snapshot.replay_query_event(
            "core.list_pending_questions",
            "core.question_updated",
            &events[3].1,
        );
        snapshot.replay_query_event(
            "core.all_session_usages",
            "core.workspace_changed",
            &events[4].1,
        );
        assert_eq!(json!(snapshot.summary())["list_revision"], 7);
    }

    #[test]
    fn list_sessions_validates_android_offset_and_clamps_page_size() {
        let mut snapshot = Snapshot::default();
        let sessions: Vec<_> = (0..55).map(|i| json!({"id":format!("s{i}")})).collect();
        snapshot.initialize(json!({"sessions":sessions}));
        let list = |params| snapshot.list_sessions(serde_json::from_value(params).unwrap());
        assert_eq!(list(json!({}))["next_offset"], 10);
        assert_eq!(list(json!({"limit":0}))["next_offset"], 1);
        let clamped = list(json!({"limit":500}));
        assert_eq!(clamped["sessions"].as_array().unwrap().len(), 50);
        assert_eq!(clamped["next_offset"], 50);
        assert_eq!(clamped["has_more"], true);
        assert_eq!(
            list(json!({"offset":i32::MAX})),
            json!({
                "sessions":[],"total":55,"offset":i32::MAX,"next_offset":i32::MAX,"has_more":false,"revision":1
            })
        );
        for offset in [
            json!(-1),
            json!(i64::from(i32::MAX) + 1),
            json!(1.5),
            json!("1"),
        ] {
            assert!(serde_json::from_value::<SessionListParams>(json!({"offset":offset})).is_err());
        }
    }

    #[test]
    fn permission_change_survives_a_stale_snapshot_query() {
        let mut snapshot = Snapshot::default();
        let event = "core.permission_mode_updated";
        let update = json!({"mode":"full_access"});
        assert!(!snapshot.apply_event(event, &update));
        assert_eq!(
            snapshot.value(SnapshotMode::Compact)["permission_mode"],
            "full_access"
        );

        let query = "core.get_permission_mode";
        snapshot.apply_query(query, json!("read_only"));
        snapshot.replay_query_event(query, event, &update);
        assert_eq!(
            snapshot.value(SnapshotMode::Full)["permission_mode"],
            "full_access"
        );
    }

    #[test]
    fn supplements_the_initial_snapshot_and_applies_live_control_changes() {
        let mut snapshot = Snapshot::default();
        snapshot.initialize(json!({"sessions":[{"id":"s1","usage":{"total":1}}]}));
        snapshot.apply_query(
            "bots.list",
            json!({
                "bots":[{"id":"mobile","display_name":"手机"}],
                "statuses":[{"bot_id":"mobile","state":"disconnected"}],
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
        let data = snapshot.value(SnapshotMode::Full);
        assert_eq!(data["workspace_groups"], json!([]));
        assert_eq!(data["usages"]["s1"], json!({"total":1}));
        assert_eq!(data["bots"][0]["display_name"], "手机");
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
            "bots.status_changed",
            &json!({
                "status":{"bot_id":"mobile","state":"connected"},
            }),
        );
        snapshot.apply_event(
            "core.usage_updated",
            &json!({"session_id":"s1","usage":{"total":2}}),
        );
        snapshot.apply_query("core.set_permission_mode", json!({"mode":"auto_execute"}));
        let data = snapshot.value(SnapshotMode::Full);
        assert_eq!(data["pending_questions"], json!([]));
        assert_eq!(
            data["pending_approvals"],
            json!([{"session_id":"s1","approval_id":"a2"}])
        );
        assert_eq!(
            data["bot_statuses"],
            json!([{"bot_id":"mobile","state":"connected"}])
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
                {"id":"s1","workspace_id":"old","updated_at_ms":99},
                {"id":"s2","workspace_id":"keep","updated_at_ms":88},
                {"id":"s3","workspace_id":"keep","updated_at_ms":77},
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
        let data = snapshot.value(SnapshotMode::Full);
        assert_eq!(data["workspaces"], json!([{"id":"keep"}]));
        assert_eq!(data["workspace_groups"], json!([{"id":"group"}]));
        assert_eq!(
            data["sessions"],
            json!([
                {"id":"s2","workspace_id":"keep","updated_at_ms":88,"usage":{"total":2}},
                {"id":"s3","workspace_id":"keep","updated_at_ms":77},
            ])
        );
        assert_eq!(data["usages"], json!({"s2":{"total":2}}));
        assert_eq!(
            json!(snapshot.summary()),
            json!({
                "session_total":2,"list_revision":2,"workspace_session_totals":{"keep":2},
                "workspace_activity":{"keep":{"pending":0,"running":0,"latest_updated_at_ms":88}}
            })
        );

        snapshot.apply_event("core.session_deleted", &json!({"session_id":"s2"}));
        let data = snapshot.value(SnapshotMode::Full);
        assert_eq!(
            data["sessions"],
            json!([{"id":"s3","workspace_id":"keep","updated_at_ms":77}])
        );
        assert_eq!(data["usages"], json!({}));
        assert_eq!(
            json!(snapshot.summary()),
            json!({
                "session_total":1,"list_revision":3,"workspace_session_totals":{"keep":1},
                "workspace_activity":{"keep":{"pending":0,"running":0,"latest_updated_at_ms":77}}
            })
        );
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
        snapshot.replay_query_event(
            "core.all_session_usages",
            "core.workspace_changed",
            &deletion,
        );
        snapshot.replay_query_event(
            "core.all_session_usages",
            "core.workspace_changed",
            &addition,
        );

        let data = snapshot.value(SnapshotMode::Full);
        assert_eq!(data["workspaces"], json!([{"id":"new"}]));
        assert_eq!(
            data["sessions"],
            json!([{"id":"current","workspace_id":"new"}])
        );
        assert_eq!(data["usages"], json!({}));
    }
}
