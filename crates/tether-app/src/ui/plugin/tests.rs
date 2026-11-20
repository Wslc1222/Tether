use serde_json::json;
use tether_plugins::{SelectOption, TabItem};

use super::{
    active_tab_index, initial_panel_open, selected_option, selection_payload, SelectChoice,
};

#[test]
fn right_panel_opens_at_startup_only_with_explicit_opt_in() {
    assert!(initial_panel_open(Some("1")));
    for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
        assert!(!initial_panel_open(value));
    }
}

#[test]
fn tabs_prefer_the_user_choice_then_the_declared_default() {
    let tabs = ["overview", "activity"].map(|id| TabItem {
        id: id.into(),
        label: id.into(),
        children: vec![],
    });

    assert_eq!(active_tab_index(&tabs, Some("activity"), None), Some(1));
    assert_eq!(
        active_tab_index(&tabs, Some("activity"), Some("overview")),
        Some(0)
    );
    assert_eq!(
        active_tab_index(&tabs, Some("activity"), Some("removed")),
        Some(1)
    );
    assert_eq!(active_tab_index(&tabs, Some("removed"), None), Some(0));
    assert_eq!(active_tab_index(&[], Some("activity"), None), None);
}

#[test]
fn select_tracks_successful_choices_and_accepts_new_plugin_defaults() {
    let options = ["quiet", "verbose"].map(|value| SelectOption {
        value: value.into(),
        label: value.into(),
    });
    let selected = |options: &[SelectOption], action, declared, choice| {
        selected_option(options, action, declared, choice)
            .0
            .map(|option| option.value.clone())
    };
    let choice = SelectChoice {
        action_id: "set-mode".into(),
        declared: Some("quiet".into()),
        value: "verbose".into(),
    };

    assert_eq!(
        selected(&options, "set-mode", Some("quiet"), None).as_deref(),
        Some("quiet")
    );
    assert_eq!(selection_payload(Some("quiet"), "quiet"), None);
    assert_eq!(
        selection_payload(Some("quiet"), "verbose"),
        Some(json!({ "value": "verbose" }))
    );
    assert_eq!(
        selected(&options, "set-mode", Some("quiet"), Some(&choice)).as_deref(),
        Some("verbose")
    );
    assert_eq!(selected(&options, "set-mode", None, Some(&choice)), None);
    assert!(!selected_option(&options, "set-mode", Some("verbose"), Some(&choice)).1);
    assert_eq!(
        selected(&options[..1], "set-mode", Some("quiet"), Some(&choice)).as_deref(),
        Some("quiet")
    );
    assert_eq!(
        selected(&options, "new-action", Some("quiet"), Some(&choice)).as_deref(),
        Some("quiet")
    );
    assert_eq!(selected(&options, "set-mode", Some("removed"), None), None);
}
