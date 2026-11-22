use super::View;

#[test]
fn initial_view_uses_command_by_default_and_recognizes_navigation_pages() {
    for (value, expected) in [
        (None, View::Command),
        (Some(""), View::Command),
        (Some("unknown"), View::Command),
        (Some("command"), View::Command),
        (Some("brain_web"), View::BrainWeb),
        (Some("brain-web"), View::BrainWeb),
        (Some("web"), View::BrainWeb),
        (Some("bridge"), View::Settings),
        (Some("plugins"), View::Plugins),
        (Some("settings"), View::Settings),
    ] {
        assert_eq!(View::initial(value, false), expected);
    }
    assert_eq!(View::initial(None, true), View::BrainWeb);
    assert_eq!(View::initial(Some("bridge"), true), View::Settings);
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::{mpsc, Arc};

    use gpui_kit::{px, size, TestAppContext};
    use tether_core::{AccessMode, AgentRunner, SessionOrigin, SqliteStore, TetherRuntime};

    use super::View;
    use crate::{
        state::ConsoleState,
        ui::{new_session::tests::TestRunner, TetherWindow},
    };

    #[gpui_kit::test]
    fn web_session_sidebar_collapses_and_session_selection_returns_to_command(
        cx: &mut TestAppContext,
    ) {
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let (sent, _) = mpsc::channel();
        let runner = TestRunner(sent);
        let runner_id = runner.id();
        runtime.register_runner(Arc::new(runner));
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let initial_session = runtime
            .create_session(
                &workspace.id,
                runner_id,
                SessionOrigin::Local,
                "当前会话",
                None,
                None,
            )
            .unwrap();
        let session = runtime
            .create_session(
                &workspace.id,
                runner_id,
                SessionOrigin::Local,
                "另一个会话",
                None,
                None,
            )
            .unwrap();
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
            let mut view = TetherWindow::loading(window, cx, View::BrainWeb, false);
            view.state = ConsoleState::load(&runtime).unwrap();
            view.state.select(&runtime, &initial_session.id).unwrap();
            view.state
                .sessions
                .iter_mut()
                .find(|row| row.session.id == session.id)
                .unwrap()
                .session
                .unread = true;
            view.runtime = Some(runtime);
            view
        });
        handle
            .update(cx, |view, window, cx| {
                assert!(view.session_list_visible());
                view.toggle_web_sessions(cx);
                assert!(!view.session_list_visible());
                view.focus_workspace_path(window, cx);
                assert!(view.session_list_visible());
                assert!(window.focused(cx).is_some());
                view.show_view(View::BrainWeb, window, cx);
                assert!(!view.session_list_visible());
                assert!(window.focused(cx).is_none());
                view.toggle_web_sessions(cx);
                assert!(view.session_list_visible());

                assert_eq!(view.state.active().unwrap().session.id, initial_session.id);
                view.select_session(&session.id, window, cx);
                assert_eq!(view.view, View::Command);
                assert!(view.conversation_visible());
                let active = &view.state.active().unwrap().session;
                assert_eq!(active.id, session.id);
                assert!(!active.unread);
            })
            .unwrap();
    }
}
