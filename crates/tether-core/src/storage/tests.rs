use super::*;
use crate::{SessionEventKind, SessionOrigin, TetherRuntime};

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        name: id.into(),
        path: PathBuf::from(format!("/工作区/{id}")),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
        group_id: None,
        sort_order: 0,
    }
}

fn session(id: &str, workspace_id: &str) -> Session {
    Session {
        id: id.into(),
        title: "新会话".into(),
        title_customized: false,
        workspace_id: workspace_id.into(),
        runner_id: "codex".into(),
        has_bot_prompt: true,
        owner_plugin: None,
        origin: SessionOrigin::Bot {
            bot_id: "example".into(),
        },
        status: SessionStatus::Idle,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 10,
        updated_at_ms: 10,
        last_attention_at_ms: None,
    }
}

fn event(id: &str, session_id: &str, timestamp_ms: i64) -> SessionEvent {
    SessionEvent {
        id: id.into(),
        session_id: session_id.into(),
        request_id: Some("request".into()),
        timestamp_ms,
        kind: SessionEventKind::AssistantDelta {
            text: "核对完成".into(),
        },
    }
}

#[test]
fn persists_workspace_and_session_metadata_with_foreign_keys() {
    let store = SqliteStore::open_in_memory().unwrap();
    assert!(store
        .create_session(&session("missing", "unknown"))
        .is_err());
    assert!(store
        .append_event(&event("missing", "unknown", 11))
        .is_err());

    let mut first = workspace("first");
    let second = workspace("second");
    store.create_workspace(&first).unwrap();
    store.create_workspace(&second).unwrap();
    let mut duplicate = first.clone();
    duplicate.id = "duplicate".into();
    assert!(store.create_workspace(&duplicate).is_err());
    first.name = "主要工作区".into();
    first.path.push("src");
    first.access_mode = AccessMode::AutoExecute;
    first.default_runner = Some("agy".into());
    assert!(store.update_workspace(&first).unwrap());
    let saved = store.get_workspace(&first.id).unwrap().unwrap();
    assert_eq!(saved.name, first.name);
    assert_eq!(saved.path, first.path);
    assert_eq!(saved.access_mode, AccessMode::AutoExecute);
    assert_eq!(saved.default_runner.as_deref(), Some("agy"));
    assert_eq!(store.list_workspaces().unwrap().len(), 2);

    let mut alpha = session("alpha", &first.id);
    store.create_session(&alpha).unwrap();
    store.create_session(&session("beta", &second.id)).unwrap();
    alpha.title = "修改后的标题".into();
    alpha.status = SessionStatus::Completed;
    alpha.external_session_id = Some("native-session".into());
    alpha.model = Some("gpt-test".into());
    alpha.thinking_level = Some("high".into());
    alpha.unread = true;
    alpha.updated_at_ms = 20;
    assert!(store.update_session(&alpha).unwrap());
    let saved = store.get_session(&alpha.id).unwrap().unwrap();
    assert_eq!(saved.title, alpha.title);
    assert_eq!(saved.origin, alpha.origin);
    assert_eq!(saved.status, SessionStatus::Completed);
    assert_eq!(saved.external_session_id.as_deref(), Some("native-session"));
    assert_eq!(saved.model.as_deref(), Some("gpt-test"));
    assert_eq!(saved.thinking_level.as_deref(), Some("high"));
    assert!(saved.unread);
    assert_eq!((saved.created_at_ms, saved.updated_at_ms), (10, 20));
    let all = store.list_sessions(None).unwrap();
    assert_eq!((&all[0].id[..], &all[1].id[..]), ("alpha", "beta"));
    assert_eq!(store.list_sessions(Some(&second.id)).unwrap()[0].id, "beta");

    store.append_event(&event("event", &alpha.id, 15)).unwrap();
    assert!(store.remove_workspace(&first.id).unwrap());
    assert!(!store.remove_workspace(&first.id).unwrap());
    assert!(store.get_session(&alpha.id).unwrap().is_none());
    assert!(store.list_session_events(&alpha.id).unwrap().is_empty());
    assert!(store.get_session("beta").unwrap().is_some());
}

#[test]
fn deleting_session_cascades_to_its_events_only() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    for id in ["deleted", "kept"] {
        store.create_session(&session(id, "work")).unwrap();
        store.append_event(&event(id, id, 11)).unwrap();
    }

    assert!(store.delete_session("deleted").unwrap());
    assert!(!store.delete_session("deleted").unwrap());
    assert!(store.get_session("deleted").unwrap().is_none());
    assert!(store.list_session_events("deleted").unwrap().is_empty());
    assert!(store.get_workspace("work").unwrap().is_some());
    assert_eq!(store.list_session_events("kept").unwrap().len(), 1);
}

#[test]
fn updates_bot_prompt_when_appending_a_bot_prompt() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    store.create_session(&session("bot", "work")).unwrap();
    let local = Session {
        origin: SessionOrigin::Local,
        has_bot_prompt: false,
        ..session("local", "work")
    };
    store.create_session(&local).unwrap();

    let assert_flags = |has_bot_prompt| {
        assert_eq!(
            store.get_session("local").unwrap().unwrap().has_bot_prompt,
            has_bot_prompt
        );
        assert!(store.get_session("bot").unwrap().unwrap().has_bot_prompt);
        for filter in [None, Some("work")] {
            let sessions = store.list_sessions(filter).unwrap();
            assert_eq!(sessions.len(), 2);
            assert!(sessions[0].has_bot_prompt);
            assert_eq!(sessions[1].has_bot_prompt, has_bot_prompt);
            assert_eq!(sessions[1].origin, SessionOrigin::Local);
            let page = store.list_session_changes(0, 10, filter).unwrap();
            assert_eq!(
                page.changes[1].session.as_ref().unwrap().has_bot_prompt,
                has_bot_prompt
            );
        }
    };
    assert_flags(false);
    for (i, sender) in [
        "你",
        "本地",
        "\tLoCaL\n",
        "\u{3000}USER ",
        "",
        "plugin:notes",
    ]
    .into_iter()
    .enumerate()
    {
        store
            .append_event(&SessionEvent {
                kind: SessionEventKind::Prompt {
                    sender: sender.into(),
                    text: "继续".into(),
                    images: Vec::new(),
                },
                ..event(&format!("local-{i}"), &local.id, 11)
            })
            .unwrap();
    }
    assert_flags(false);
    let mut prompt = SessionEvent {
        kind: SessionEventKind::Prompt {
            sender: "bot-x".into(),
            text: "检查进度".into(),
            images: Vec::new(),
        },
        ..event("local-0", &local.id, 12)
    };
    assert!(store.append_event(&prompt).is_err());
    assert_flags(false);
    prompt.id = "remote-prompt".into();
    store.append_event(&prompt).unwrap();
    assert_flags(true);
}

#[test]
fn renames_legacy_prompt_column_and_reads_old_origin() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(&SCHEMA.replace("has_bot_prompt", "has_brain_prompt"))
        .unwrap();
    db.execute_batch(
        r#"INSERT INTO workspaces (id, name, path, access_mode)
           VALUES ('work', '工作区', '/work', 'read_only');
           INSERT INTO sessions
              (id, title, workspace_id, runner_id, origin, has_brain_prompt, status, unread, created_at_ms, updated_at_ms)
           VALUES ('remote', '远程', 'work', 'agy', '{"type":"brain","brain_id":"dot"}', 1, 'completed', 0, 10, 12),
                  ('local', '本地', 'work', 'agy', '{"type":"local"}', 1, 'completed', 0, 10, 12);"#,
    ).unwrap();
    let store = SqliteStore::initialize(db).unwrap();
    // 本地会话没有事件可供回填，必须保留旧列中的标记。
    assert!(store.get_session("local").unwrap().unwrap().has_bot_prompt);
    let remote = store.get_session("remote").unwrap().unwrap();
    assert!(remote.has_bot_prompt);
    assert_eq!(
        serde_json::to_value(remote.origin).unwrap(),
        serde_json::json!({"type":"bot","bot_id":"dot"})
    );
}

#[test]
fn migrates_legacy_bot_prompt_flags_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-prompts.db");
    {
        let db = Connection::open(&path).unwrap();
        let legacy = SCHEMA.replace(",\n    has_bot_prompt INTEGER NOT NULL DEFAULT 0", "");
        db.execute_batch(&legacy).unwrap();
        db.execute_batch(
            "INSERT INTO workspaces (id, name, path, access_mode)
             VALUES ('work', '工作区', '/work', 'read_only');
             INSERT INTO sessions
                (id, title, workspace_id, runner_id, origin, status, unread, created_at_ms, updated_at_ms)
             VALUES ('remote', '远程提问', 'work', 'agy', '{\"type\":\"local\"}', 'completed', 0, 10, 12),
                    ('local', '本地提问', 'work', 'agy', '{\"type\":\"local\"}', 'completed', 0, 10, 12);",
        )
        .unwrap();
        for (i, (session_id, sender)) in [
            ("local", "\t\u{3000}UsEr\u{00a0}"),
            ("local", "\u{2003}\u{202f}"),
            ("local", "plugin:notes"),
            ("remote", "远程 Bot"),
        ]
        .into_iter()
        .enumerate()
        {
            let kind = serde_json::json!({"type": "prompt", "sender": sender, "text": "继续"});
            db.execute(
                "INSERT INTO session_events (id, session_id, timestamp_ms, kind)
                 VALUES (?1, ?2, 11, ?3)",
                params![format!("prompt-{i}"), session_id, kind.to_string()],
            )
            .unwrap();
        }
    }

    for _ in 0..2 {
        let store = SqliteStore::open(&path).unwrap();
        let sessions = store.list_sessions(None).unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "local");
        assert!(!sessions[0].has_bot_prompt);
        assert_eq!(sessions[1].id, "remote");
        assert!(sessions[1].has_bot_prompt);
    }
}

#[test]
fn preserves_append_order_and_rolls_back_session_update_on_event_conflict() {
    let mut store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    let mut session = session("session", "work");
    store.create_session(&session).unwrap();
    store.append_event(&event("z", &session.id, 15)).unwrap();
    store.append_event(&event("a", &session.id, 14)).unwrap();
    let events = store.list_session_events(&session.id).unwrap();
    assert_eq!((&events[0].id[..], &events[1].id[..]), ("z", "a"));
    assert_eq!(events[1].request_id.as_deref(), Some("request"));
    assert!(
        matches!(&events[1].kind, SessionEventKind::AssistantDelta { text } if text == "核对完成")
    );

    session.status = SessionStatus::Running;
    assert!(store.record_event(&session, &events[0], None, &[]).is_err());
    assert_eq!(
        store.get_session(&session.id).unwrap().unwrap().status,
        SessionStatus::Idle
    );
    assert_eq!(store.list_session_events(&session.id).unwrap().len(), 2);
}

#[test]
fn pages_session_events_by_sequence_and_checks_anchor_ownership() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    store.create_session(&session("main", "work")).unwrap();
    store.create_session(&session("other", "work")).unwrap();
    let empty = store.list_session_events_page("main", None, 10).unwrap();
    assert!(empty.events.is_empty() && !empty.has_older && !empty.has_newer);

    for index in 0..203 {
        store
            .append_event(&event(&format!("main-{index}"), "main", 300 - index / 2))
            .unwrap();
        store
            .append_event(&event(&format!("other-{index}"), "other", 300 - index / 2))
            .unwrap();
    }
    let newest = store
        .list_session_events_page("main", None, usize::MAX)
        .unwrap();
    assert_eq!(newest.events.len(), 200);
    assert_eq!(newest.events.first().unwrap().id, "main-3");
    assert_eq!(newest.events.last().unwrap().id, "main-202");
    assert!(newest.has_older && !newest.has_newer);

    store.append_event(&event("new", "main", 10)).unwrap();
    let previous = store
        .list_session_events_page("main", Some("main-3"), 3)
        .unwrap();
    let ids: Vec<_> = previous
        .events
        .iter()
        .map(|event| event.id.as_str())
        .collect();
    assert_eq!(ids, ["main-0", "main-1", "main-2"]);
    assert!(!previous.has_older && previous.has_newer);

    let oldest = store
        .list_session_events_page("main", Some("main-0"), 5)
        .unwrap();
    assert!(oldest.events.is_empty() && !oldest.has_older && oldest.has_newer);
    let clamped = store.list_session_events_page("main", None, 0).unwrap();
    assert_eq!(clamped.events.len(), 1);
    assert_eq!(clamped.events[0].id, "new");
    for id in ["other-3", "missing"] {
        assert!(matches!(
            store.list_session_events_page("main", Some(id), 3),
            Err(StoreError::SessionEventCursorNotFound { before_id, .. }) if before_id == id
        ));
    }
}

#[test]
fn reopens_wal_database_and_recovers_only_running_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("data/tether.db");
    {
        let store = SqliteStore::open(&path).unwrap();
        let mode: String = store
            .db
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        store.create_workspace(&workspace("work")).unwrap();
        let mut running = session("active", "work");
        running.status = SessionStatus::Running;
        running.external_session_id = Some("resumable".into());
        store.create_session(&running).unwrap();
        store.append_event(&event("event", "active", 14)).unwrap();
        let mut completed = session("done", "work");
        completed.status = SessionStatus::Completed;
        store.create_session(&completed).unwrap();
    }

    let recovery_started_at = now_ms();
    let runtime = TetherRuntime::new(SqliteStore::open(&path).unwrap()).unwrap();
    let recovered = runtime.get_session("active").unwrap().unwrap();
    assert_eq!(recovered.status, SessionStatus::Cancelled);
    assert_eq!(recovered.external_session_id.as_deref(), Some("resumable"));
    assert!(recovered.updated_at_ms >= recovery_started_at);
    assert_eq!(runtime.list_session_events("active").unwrap().len(), 1);
    let completed = runtime.get_session("done").unwrap().unwrap();
    assert_eq!(completed.status, SessionStatus::Completed);
    assert_eq!(completed.updated_at_ms, 10);
}

#[test]
fn opens_a_database_created_before_session_usage() {
    let database = Connection::open_in_memory().unwrap();
    database
        .execute_batch(&SCHEMA.replace(",\n    usage_json TEXT", ""))
        .unwrap();
    let store = SqliteStore::initialize(database).unwrap();
    assert!(store.session_usages().unwrap().is_empty());
}

#[test]
fn migrates_legacy_workspace_order_and_backfills_terminal_attention() {
    let db = Connection::open_in_memory().unwrap();
    let legacy = SCHEMA
        .replace(
            ",\n    group_id TEXT REFERENCES workspace_groups(id) ON DELETE SET NULL,\n    sort_order INTEGER NOT NULL DEFAULT 0",
            "",
        )
        .replace(",\n    last_attention_at_ms INTEGER", "")
        .replace("    service_tier TEXT,\n", "")
        .replace("    title_customized INTEGER NOT NULL DEFAULT 0,\n", "")
        .replace("    title_revision INTEGER NOT NULL DEFAULT 0,\n", "")
        .replace("    permission_mode TEXT,\n", "");
    db.execute_batch(&legacy).unwrap();
    db.execute_batch(
        "INSERT INTO workspaces (id, name, path, access_mode)
         VALUES ('z', 'Z', '/z', 'read_only'), ('a', 'A', '/a', 'auto_execute');
         INSERT INTO sessions
            (id, title, workspace_id, runner_id, origin, status, unread, created_at_ms, updated_at_ms)
         VALUES ('old', '保留', 'z', 'agy', '{\"type\":\"local\"}', 'completed', 0, 5, 20);
         INSERT INTO session_events (id, session_id, timestamp_ms, kind)
         VALUES ('done', 'old', 10, '{\"type\":\"completed\",\"summary\":\"完成\"}');",
    )
    .unwrap();
    let store = SqliteStore::initialize(db).unwrap();
    assert_eq!(
        store
            .list_workspaces()
            .unwrap()
            .into_iter()
            .map(|workspace| (workspace.id, workspace.group_id, workspace.sort_order))
            .collect::<Vec<_>>(),
        [("a".into(), None, 0), ("z".into(), None, 1)]
    );
    let mut old = store.get_session("old").unwrap().unwrap();
    assert!(!old.title_customized);
    assert_eq!(store.title_revision("old").unwrap(), 0);
    assert_eq!(old.service_tier, None);
    assert_eq!(old.permission_mode, None);
    assert_eq!(old.last_attention_at_ms, Some(10));
    assert_eq!(old.updated_at_ms, 20);
    assert_eq!(store.next_attention_at_ms("z", 9).unwrap(), 11);
    assert_eq!(store.next_attention_at_ms("a", 9).unwrap(), 9);
    let cursor = store.list_session_changes(0, 10, None).unwrap().next_cursor;
    old.service_tier = Some("priority".into());
    assert!(store.update_session(&old).unwrap());
    assert_eq!(store.title_revision("old").unwrap(), 0);
    let page = store.list_session_changes(cursor, 10, None).unwrap();
    let [change] = page.changes.as_slice() else {
        panic!("仅修改档位也应产生一条会话变更");
    };
    assert_eq!(
        change.session.as_ref().unwrap().service_tier.as_deref(),
        Some("priority")
    );
}

#[test]
fn persists_session_permission_changes_and_tolerates_invalid_stored_modes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("permissions.db");
    let store = SqliteStore::open(&path).unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    let mut session = session("session", "work");
    session.permission_mode = Some(PermissionMode::FullAccess);
    store.create_session(&session).unwrap();
    drop(store);

    let store = SqliteStore::open(&path).unwrap();
    let saved = || store.get_session(&session.id).unwrap().unwrap();
    assert_eq!(saved().permission_mode, Some(PermissionMode::FullAccess));
    let mut cursor = store.list_session_changes(0, 10, None).unwrap().next_cursor;
    for expected in [Some(PermissionMode::ReadOnly), None] {
        let mut session = saved();
        session.permission_mode = expected;
        assert!(store.update_session(&session).unwrap());
        let page = store.list_session_changes(cursor, 10, None).unwrap();
        let [change] = page.changes.as_slice() else {
            panic!("仅修改权限也应产生一条会话变更");
        };
        assert_eq!(change.kind, SessionChangeKind::Updated);
        assert_eq!(change.session.as_ref().unwrap().permission_mode, expected);
        assert_eq!(saved().permission_mode, expected);
        cursor = page.next_cursor;
    }
    for value in ["", "unknown"] {
        store
            .db
            .execute(
                "UPDATE sessions SET permission_mode = ?1 WHERE id = ?2",
                params![value, session.id],
            )
            .unwrap();
        assert_eq!(saved().permission_mode, None);
    }
}

#[test]
fn tracks_monotonic_session_changes_across_mutations_reopen_and_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("changes.db");
    let first_ws = workspace("ws-a");
    let second_ws = workspace("ws-b");

    // 1. 模拟旧版数据库（尚无 change_counters / session_changes 行），验证升级自动回填
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute(
            "INSERT INTO workspaces (id, name, path, access_mode, default_runner)
             VALUES (?1, ?2, ?3, 'read_only', NULL)",
            rusqlite::params![first_ws.id, first_ws.name, first_ws.path.to_str().unwrap()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sessions (id, title, workspace_id, runner_id, origin, status,
                external_session_id, model, thinking_level, unread, created_at_ms, updated_at_ms)
             VALUES ('legacy-1', '旧会话', 'ws-a', 'agy', '{\"type\":\"local\"}', 'completed',
                NULL, NULL, NULL, 0, 100, 200)",
            [],
        )
        .unwrap();
    }

    let mut store = SqliteStore::open(&path).unwrap();
    store.create_workspace(&second_ws).unwrap();

    // 首次同步（cursor=0）应包含回填的旧会话
    let page0 = store.list_session_changes(0, 50, None).unwrap();
    assert_eq!(page0.cursor, 0);
    assert_eq!(page0.latest_cursor, 1);
    assert_eq!(page0.next_cursor, 1);
    assert!(!page0.has_more);
    assert_eq!(page0.changes.len(), 1);
    assert_eq!(page0.changes[0].session_id, "legacy-1");
    assert_eq!(page0.changes[0].kind, crate::SessionChangeKind::Updated);
    assert_eq!(page0.changes[0].session.as_ref().unwrap().title, "旧会话");

    // 2. 创建两个新会话，验证分页与 cursor 严格递增
    let mut s1 = session("s1", "ws-a");
    let s2 = session("s2", "ws-b");
    store.create_session(&s1).unwrap();
    store.create_session(&s2).unwrap();

    let p1 = store
        .list_session_changes(page0.next_cursor, 1, None)
        .unwrap();
    assert_eq!(p1.changes.len(), 1);
    assert_eq!(p1.changes[0].session_id, "s1");
    assert_eq!(p1.changes[0].kind, crate::SessionChangeKind::Created);
    assert!(p1.has_more);
    assert_eq!(p1.next_cursor, p1.changes[0].cursor);

    let p2 = store.list_session_changes(p1.next_cursor, 1, None).unwrap();
    assert_eq!(p2.changes.len(), 1);
    assert_eq!(p2.changes[0].session_id, "s2");
    assert!(!p2.has_more);
    assert_eq!(p2.next_cursor, p2.latest_cursor);

    // 3. 仅修改 unread 不产生伪变更
    s1.unread = true;
    assert!(store.update_session(&s1).unwrap());
    let empty = store
        .list_session_changes(p2.next_cursor, 50, None)
        .unwrap();
    assert!(empty.changes.is_empty());
    assert_eq!(empty.next_cursor, p2.next_cursor);

    // 4. 同一会话连续写入多条事件，聚合为 1 条最新变更且携带 latest_request_id
    s1.status = SessionStatus::Running;
    s1.updated_at_ms = 500;
    store
        .record_event(&s1, &event("ev-1", "s1", 500), None, &[])
        .unwrap();
    s1.status = SessionStatus::Completed;
    s1.updated_at_ms = 600;
    let mut ev2 = event("ev-2", "s1", 600);
    ev2.request_id = Some("req-latest".into());
    store.record_event(&s1, &ev2, None, &[]).unwrap();

    let after_events = store
        .list_session_changes(p2.next_cursor, 50, None)
        .unwrap();
    assert_eq!(after_events.changes.len(), 1);
    assert_eq!(after_events.changes[0].session_id, "s1");
    assert_eq!(
        after_events.changes[0].kind,
        crate::SessionChangeKind::Updated
    );
    assert_eq!(
        after_events.changes[0].latest_request_id.as_deref(),
        Some("req-latest")
    );
    assert_eq!(
        after_events.changes[0].session.as_ref().unwrap().status,
        SessionStatus::Completed
    );

    // 5. 按工作区过滤（无匹配时仍推进 next_cursor 至 latest_cursor）
    let ws_b_only = store
        .list_session_changes(p2.next_cursor, 50, Some("ws-b"))
        .unwrap();
    assert!(ws_b_only.changes.is_empty());
    assert_eq!(ws_b_only.next_cursor, after_events.latest_cursor);

    // 6. 删除会话与级联删除工作区均产生 deleted 墓碑，且跨重开持久化
    assert!(store.delete_session("s1").unwrap());
    assert!(store.remove_workspace("ws-b").unwrap());
    drop(store);

    let reopened = SqliteStore::open(&path).unwrap();
    let deletions = reopened
        .list_session_changes(after_events.next_cursor, 50, None)
        .unwrap();
    assert_eq!(deletions.changes.len(), 2);
    assert_eq!(deletions.changes[0].session_id, "s1");
    assert_eq!(deletions.changes[0].kind, crate::SessionChangeKind::Deleted);
    assert!(deletions.changes[0].session.is_none());
    assert_eq!(deletions.changes[1].session_id, "s2");
    assert_eq!(deletions.changes[1].workspace_id, "ws-b");
    assert_eq!(deletions.changes[1].kind, crate::SessionChangeKind::Deleted);
    assert!(deletions.changes[1].session.is_none());
}

#[test]
fn owner_migration_only_uses_historical_prompts_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("old.db");
    let store = SqliteStore::open(&db).unwrap();
    store.create_workspace(&workspace("ws")).unwrap();
    for id in ["a", "b", "main"] {
        store.create_session(&session(id, "ws")).unwrap();
    }
    let prompt = |id: &str, sender: &str| SessionEvent {
        kind: SessionEventKind::Prompt {
            sender: sender.into(),
            text: "继续".into(),
            images: vec![],
        },
        ..event(sender, id, 1)
    };
    for (id, sender) in [
        ("a", "plugin::bad"),
        ("a", "plugin:bad id:note"),
        ("a", "plugin: padded :note"),
        ("a", "plugin:agent-group:member"),
        ("a", "plugin:later"),
        ("b", "plugin:Beta_2"),
        ("main", "plugin:"),
        ("main", "plugin:invalid.name"),
        ("main", "plugin:不合法:note"),
    ] {
        store.append_event(&prompt(id, sender)).unwrap();
    }
    store
        .db
        .execute_batch(
            "ALTER TABLE sessions DROP COLUMN owner_plugin;
        ALTER TABLE session_changes DROP COLUMN owner_plugin;
        DELETE FROM runtime_settings WHERE key='session_owner_migrated';",
        )
        .unwrap();
    drop(store);
    let store = SqliteStore::open(&db).unwrap();
    store
        .append_event(&prompt("main", "plugin:forged"))
        .unwrap();
    drop(store);
    let store = SqliteStore::open(db).unwrap();
    let main = store
        .list_sessions_scoped(None, SessionScope::Main, None)
        .unwrap();
    assert_eq!(main.len(), 1);
    assert_eq!(main[0].id, "main");
    for (id, owner) in [("a", "agent-group"), ("b", "Beta_2")] {
        let page = store
            .list_session_changes_scoped(0, 10, None, SessionScope::All, Some(owner))
            .unwrap();
        assert_eq!(page.changes.len(), 1);
        assert_eq!(page.changes[0].session_id, id);
        assert_eq!(
            page.changes[0]
                .session
                .as_ref()
                .unwrap()
                .owner_plugin
                .as_deref(),
            Some(owner)
        );
    }
}

#[test]
fn scoped_changes_filter_before_limit_and_retain_both_kinds_of_tombstones() {
    let store = SqliteStore::open_in_memory().unwrap();
    for ws in ["ws", "other"] {
        store.create_workspace(&workspace(ws)).unwrap();
    }
    for (id, ws, owner) in [
        ("main", "ws", None),
        ("one", "ws", Some("x")),
        ("two", "ws", Some("y")),
        ("other", "other", Some("x")),
        ("three", "ws", Some("x")),
    ] {
        store
            .create_session(&Session {
                owner_plugin: owner.map(str::to_owned),
                ..session(id, ws)
            })
            .unwrap();
    }
    let page = |cursor| {
        store
            .list_session_changes_scoped(cursor, 1, Some("ws"), SessionScope::Plugin, Some("x"))
            .unwrap()
    };
    let first = page(0);
    assert!(first.has_more);
    assert_eq!(first.changes[0].session_id, "one");
    let last = page(first.next_cursor);
    assert!(!last.has_more);
    assert_eq!(last.changes[0].session_id, "three");
    assert!(store
        .list_sessions_scoped(None, SessionScope::Main, Some("x"))
        .is_err());
    store.delete_session("one").unwrap();
    store.remove_workspace("ws").unwrap();
    let single = page(last.next_cursor);
    assert_eq!(single.changes[0].session_id, "one");
    assert_eq!(single.changes[0].kind, SessionChangeKind::Deleted);
    let cascade = page(single.next_cursor);
    assert_eq!(cascade.changes[0].session_id, "three");
    assert_eq!(cascade.changes[0].kind, SessionChangeKind::Deleted);
    assert!(!cascade.has_more);
}
