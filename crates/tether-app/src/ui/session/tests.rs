use gpui_kit::{px, size, TestAppContext};

use super::{
    is_local_user_prompt, recent_session_events, session_turn_starts, workspace_session_limit,
    SessionEvent, SessionEventKind, TetherWindow, View, SESSION_TURN_PAGE, WORKSPACE_SESSION_PAGE,
};

#[test]
fn workspace_pages_include_the_selected_session() {
    assert_eq!(WORKSPACE_SESSION_PAGE, 5);
    assert_eq!(workspace_session_limit(WORKSPACE_SESSION_PAGE, None), 5);
    for (index, expected) in [(0, 5), (4, 5), (5, 10), (9, 10), (10, 15)] {
        assert_eq!(
            workspace_session_limit(WORKSPACE_SESSION_PAGE, Some(index)),
            expected,
        );
    }
    assert_eq!(workspace_session_limit(10, Some(2)), 10);
}

#[gpui_kit::test]
fn collapsing_a_workspace_resets_its_session_page(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
        TetherWindow::loading(window, cx, View::Command, false)
    });
    handle
        .update(cx, |view, _, _| {
            view.workspace_session_limits.insert("a".into(), 15);
            view.workspace_session_limits.insert("b".into(), 10);

            view.toggle_workspace("a");
            assert!(view.collapsed_workspaces.contains("a"));
            assert!(!view.workspace_session_limits.contains_key("a"));

            view.toggle_workspace("a");
            assert!(!view.collapsed_workspaces.contains("a"));
            assert!(!view.workspace_session_limits.contains_key("a"));
            assert_eq!(view.workspace_session_limits["b"], 10);
        })
        .unwrap();
}

#[test]
fn timeline_groups_events_at_prompts_and_shows_the_latest_five_turns() {
    let prompt = || SessionEventKind::Prompt {
        sender: "你".into(),
        text: "继续".into(),
        images: Vec::new(),
    };
    let events: Vec<_> = [
        SessionEventKind::ThoughtDelta {
            text: "准备".into(),
        },
        SessionEventKind::Cancelled,
        prompt(),
        SessionEventKind::ThoughtDelta {
            text: "思考".into(),
        },
        SessionEventKind::ToolCall {
            tool_name: "读取文件".into(),
            summary: String::new(),
            ok: Some(true),
        },
        SessionEventKind::AssistantDelta {
            text: "回答".into(),
        },
        SessionEventKind::Completed {
            summary: "完成".into(),
            changed_files: Vec::new(),
        },
        prompt(),
        SessionEventKind::Failed {
            message: "失败".into(),
        },
        prompt(),
        SessionEventKind::Cancelled,
        prompt(),
        prompt(),
        prompt(),
        prompt(),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, kind)| SessionEvent {
        id: index.to_string(),
        session_id: "session".into(),
        request_id: None,
        timestamp_ms: 0,
        kind,
    })
    .collect();

    assert_eq!(session_turn_starts(&events), [0, 2, 7, 9, 11, 12, 13, 14]);
    assert_eq!(SESSION_TURN_PAGE, 5);
    let (visible, remaining) = recent_session_events(&events, SESSION_TURN_PAGE);
    assert_eq!(remaining, 3);
    assert_eq!(visible.first().unwrap().id, "9");
    assert_eq!(visible.last().unwrap().id, "14");

    let (visible, remaining) = recent_session_events(&events, 2 * SESSION_TURN_PAGE);
    assert_eq!(remaining, 0);
    assert_eq!(visible.len(), events.len());
    assert_eq!(
        recent_session_events(&events[..2], SESSION_TURN_PAGE)
            .0
            .len(),
        2
    );
    let (visible, remaining) = recent_session_events(&[], SESSION_TURN_PAGE);
    assert!(visible.is_empty());
    assert_eq!(remaining, 0);
}

#[test]
fn distinguishes_local_prompt_senders_from_remote_brain_ids() {
    for sender in ["你", "本地", "local", "user", " \t本地\n", " user "] {
        assert!(is_local_user_prompt(sender), "{sender:?}");
    }
    for sender in ["remote-brain", "custom-adapter", "LOCAL", "本地大脑", ""] {
        assert!(!is_local_user_prompt(sender), "{sender:?}");
    }
}
