use super::*;
use crate::{SessionEventKind, SessionOrigin, TetherRuntime};

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        name: id.into(),
        path: PathBuf::from(format!("/工作区/{id}")),
        access_mode: AccessMode::ReadOnly,
        default_runner: None,
    }
}

fn session(id: &str, workspace_id: &str) -> Session {
    Session {
        id: id.into(),
        title: "新会话".into(),
        workspace_id: workspace_id.into(),
        runner_id: "codex".into(),
        has_brain_prompt: true,
        origin: SessionOrigin::Brain {
            brain_id: "example".into(),
        },
        status: SessionStatus::Idle,
        external_session_id: None,
        model: None,
        thinking_level: None,
        unread: false,
        created_at_ms: 10,
        updated_at_ms: 10,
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
fn derives_brain_prompt_from_session_origin_and_stored_prompts() {
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace("work")).unwrap();
    store.create_session(&session("brain", "work")).unwrap();
    let local = Session {
        origin: SessionOrigin::Local,
        has_brain_prompt: false,
        ..session("local", "work")
    };
    store.create_session(&local).unwrap();

    let assert_flags = |has_brain_prompt| {
        assert_eq!(
            store
                .get_session("local")
                .unwrap()
                .unwrap()
                .has_brain_prompt,
            has_brain_prompt
        );
        assert!(
            store
                .get_session("brain")
                .unwrap()
                .unwrap()
                .has_brain_prompt
        );
        for filter in [None, Some("work")] {
            let sessions = store.list_sessions(filter).unwrap();
            assert_eq!(sessions.len(), 2);
            assert!(sessions[0].has_brain_prompt);
            assert_eq!(sessions[1].has_brain_prompt, has_brain_prompt);
            assert_eq!(sessions[1].origin, SessionOrigin::Local);
        }
    };
    assert_flags(false);
    for (i, sender) in ["你", "本地", "\tLoCaL\n", "\u{3000}USER ", ""]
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
    store
        .append_event(&SessionEvent {
            kind: SessionEventKind::Prompt {
                sender: "brain-x".into(),
                text: "检查进度".into(),
                images: Vec::new(),
            },
            ..event("remote-prompt", &local.id, 12)
        })
        .unwrap();
    assert_flags(true);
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
    assert!(store.record_event(&session, &events[0], None).is_err());
    assert_eq!(
        store.get_session(&session.id).unwrap().unwrap().status,
        SessionStatus::Idle
    );
    assert_eq!(store.list_session_events(&session.id).unwrap().len(), 2);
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
