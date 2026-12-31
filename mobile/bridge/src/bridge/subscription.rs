use super::*;

// * 不包括 plugins。配对、设置及槽位事件独立于主题，探测按需查询。
const LIVE: &[&str] = &["*", "plugins"];
const BASE: &[(&str, &str)] = &[
    ("core.list_sessions", "sessions"),
    ("core.list_workspaces", "workspaces"),
    ("core.list_workspace_groups", "workspace_groups"),
    ("core.list_runners", "runners"),
    ("core.list_accounts", "accounts"),
];

#[derive(PartialEq, Eq)]
pub(super) enum Subscription {
    Idle,
    Changing,
    Retry(Instant),
    Restoring,
    Live,
}

impl Bridge {
    fn wants_live(&self) -> bool {
        !self.authenticated.is_empty()
            || self
                .snapshot_waiters
                .iter()
                .any(|reply| matches!(reply, SnapshotReply::Hello { .. }))
    }

    // 宿主可并行分派 RPC。一次只允许一个订阅请求在途，收到确认再检查最新需求。
    pub(super) fn reconcile_subscription(&mut self) {
        if !self.initialized {
            return;
        }
        let live = self.wants_live();
        match self.subscription {
            Subscription::Changing => return,
            Subscription::Retry(at) if at > Instant::now() => return,
            Subscription::Idle if !live => return,
            Subscription::Live | Subscription::Restoring if live => return,
            Subscription::Live | Subscription::Restoring => {
                self.feed = Feed::default();
                self.snapshot = Snapshot::default();
                self.snapshot_complete = false;
                self.snapshot_refreshed = None;
                self.snapshot_changed = false;
                self.degraded_sent = false;
                self.snapshot_retry = None;
                self.snapshot_backoff = Duration::from_secs(1);
                self.snapshot_queries = 0;
                self.snapshot_results.clear();
                self.snapshot_waiters.clear();
                self.pending
                    .retain(|_, (_, call)| !matches!(call, Call::Snapshot { .. }));
            }
            _ => {}
        }
        self.subscription = Subscription::Changing;
        let topics = if live { LIVE } else { &[] };
        self.call(
            "events.subscribe",
            json!({"topics": topics}),
            Call::Subscribe(live),
        );
    }

    pub(super) fn subscribed(&mut self, live: bool, reply: Result<Value, Error>) {
        let topics = if live { LIVE } else { &[] };
        if !reply.is_ok_and(|reply| {
            reply["topics"].as_array().is_some_and(|actual| {
                actual.len() == topics.len()
                    && topics.iter().all(|topic| actual.iter().any(|v| v == topic))
            })
        }) {
            self.subscription = Subscription::Retry(Instant::now() + self.snapshot_backoff);
            self.snapshot_backoff = (self.snapshot_backoff * 2).min(Duration::from_secs(30));
            return;
        }
        self.snapshot_backoff = Duration::from_secs(1);
        if live {
            self.subscription = Subscription::Restoring;
            if self.wants_live() {
                self.refresh_snapshot(None);
            }
        } else {
            self.subscription = Subscription::Idle;
        }
    }

    pub(super) fn start_baseline(&mut self, after: u64) {
        self.snapshot_queries += BASE.len();
        for &(method, _) in BASE {
            self.call(method, json!({}), Call::Snapshot { method, after });
        }
    }

    pub(super) fn restore_baseline(&mut self, after: u64) {
        let mut snapshot = from_queries(std::mem::take(&mut self.snapshot_results));
        // 先组装所有字段，再按统一顺序重放，避免慢查询覆盖并发的删除或用量更新。
        for event in self.feed.after(after) {
            snapshot.apply_event(&event.event, &event.data);
        }
        self.snapshot = snapshot;
        self.subscription = Subscription::Live;
    }
}

// Snapshot::initialize 会忽略类型不符的输入。先在宿主回包边界拒绝无效查询，
// 以免把不完整的基线当成合法的空列表下发。
pub(super) fn query_result(method: &str, value: &Value) -> bool {
    match method {
        "bots.list" => value["bots"].is_array() && value["statuses"].is_array(),
        "plugins.list" => value["plugins"].is_array(),
        "core.get_permission_mode" => value.is_string(),
        "core.list_pending_approvals"
        | "core.list_pending_questions"
        | "core.all_session_usages" => value.is_object(),
        _ => value.is_array(),
    }
}

fn from_queries(mut results: Vec<(&'static str, Value)>) -> Snapshot {
    let mut baseline = json!({});
    for &(method, field) in BASE {
        if let Some(index) = results.iter().position(|(name, _)| *name == method) {
            baseline[field] = results.swap_remove(index).1;
        }
    }
    let mut snapshot = Snapshot::default();
    snapshot.initialize(baseline);
    for (method, result) in results {
        snapshot.apply_query(method, result);
    }
    snapshot
}

// 未握手的探测只读取计数所需四项。同轮多个探测共用一次查询，不恢复事件推送。
const PROBE: &[&str] = &[
    "core.list_sessions",
    "core.list_runners",
    "core.list_pending_approvals",
    "core.list_pending_questions",
];

#[derive(Default)]
pub(super) struct Probes {
    pub targets: Vec<(Target, String)>,
    results: Vec<(&'static str, Value)>,
    failed: bool,
    remaining: usize,
}

impl Bridge {
    pub(super) fn probe(&mut self, target: Target, device_id: String) {
        if self.subscription == Subscription::Live && self.snapshot_complete {
            self.forward(
                &target,
                self.snapshot.probe(self.host_info(&target.conn_id)),
            );
            return;
        }
        self.probes.targets.push((target, device_id));
        if self.probes.remaining == 0 {
            self.probes.remaining = PROBE.len();
            for &method in PROBE {
                self.call(method, json!({}), Call::Probe(method));
            }
        }
    }

    pub(super) fn probe_finished(&mut self, method: &'static str, reply: Result<Value, Error>) {
        match reply {
            Ok(value) if query_result(method, &value) => self.probes.results.push((method, value)),
            _ => self.probes.failed = true,
        }
        self.probes.remaining -= 1;
        if self.probes.remaining != 0 {
            return;
        }
        let probes = std::mem::take(&mut self.probes);
        let counts = from_queries(probes.results);
        for (target, _) in probes.targets {
            if !self.connected(&target) {
                continue;
            }
            if probes.failed {
                self.auth_error(&target, "unavailable", "主机状态尚未就绪");
            } else {
                self.forward(&target, counts.probe(self.host_info(&target.conn_id)));
            }
        }
    }
}
