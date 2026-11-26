use gpui_kit::{
    point, px, size, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext,
    WindowHandle,
};
use tether_core::{
    FollowUpMode, RuntimeEvent, UserQuestion, UserQuestionAnswer, UserQuestionOption,
    UserQuestionResponse,
};

use crate::{
    test_support::{QuestionFixture, WAIT},
    ui::{ConsoleState, TetherWindow, View},
};

use super::QuestionSelection;

fn question(id: &str, multi_select: bool) -> UserQuestion {
    UserQuestion {
        id: id.into(),
        header: None,
        prompt: format!("请选择 {id}"),
        options: ["甲", "乙"]
            .into_iter()
            .map(|label| UserQuestionOption {
                value: label.into(),
                label: label.into(),
                description: Some(format!("{label}的说明")),
            })
            .collect(),
        multi_select,
        allow_custom: true,
        secret: false,
    }
}

#[test]
fn single_choice_requires_a_repeat_on_the_current_selection() {
    let mut draft = QuestionSelection::default();
    assert!(!draft.click_preset("甲", false, false));
    assert_eq!(draft.selected, ["甲"]);
    assert!(draft.click_preset("甲", false, true));
    assert!(!draft.click_preset("乙", false, true));
    assert_eq!(draft.selected, ["乙"]);
    assert!(draft.click_preset("乙", false, true));
}

#[test]
fn repeat_requires_every_question_to_be_answered() {
    let mut first = QuestionSelection::default();
    let mut second = QuestionSelection::default();
    assert!(!first.click_preset("甲", false, false));
    assert!(!first.click_preset("甲", false, second.answered("")));
    assert_eq!(first.selected, ["甲"]);
    assert!(!second.click_preset("乙", false, false));
    assert!(first.click_preset("甲", false, second.answered("")));
}

#[test]
fn multi_choice_only_toggles_and_custom_answers_preserve_the_selected_values() {
    let mut multi = QuestionSelection::default();
    assert!(!multi.click_preset("甲", true, false));
    assert!(!multi.click_preset("乙", true, true));
    assert!(!multi.click_preset("甲", true, true));
    multi.select_custom(true);
    assert!(multi.custom_selected);
    assert_eq!(
        multi.answer("multi", "补充"),
        UserQuestionAnswer {
            id: "multi".into(),
            selected: vec!["乙".into()],
            custom_text: Some("补充".into()),
        },
    );

    let mut single = QuestionSelection::default();
    single.click_preset("甲", false, false);
    single.select_custom(false);
    assert!(single.custom_selected);
    assert!(!single.answered(" \n "));
    assert!(single.answered(" 自定义 "));
    assert_eq!(
        single.answer("single", " 自定义 "),
        UserQuestionAnswer {
            id: "single".into(),
            selected: Vec::new(),
            custom_text: Some(" 自定义 ".into()),
        },
    );
}

fn open_question(fixture: &QuestionFixture, cx: &mut TestAppContext) -> WindowHandle<TetherWindow> {
    cx.update(gpui_kit::init);
    cx.open_window(size(px(820.), px(540.)), |window, cx| {
        let mut view = TetherWindow::loading(window, cx, View::Command, false);
        view.state = ConsoleState::load(&fixture.runtime).unwrap();
        view.runtime = Some(fixture.runtime.clone());
        view.select_session(&fixture.session.id, window, cx);
        view
    })
}

fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    draw(visual);
    let bounds = visual.debug_bounds(selector).unwrap();
    visual.simulate_click(bounds.center(), Default::default());
    draw(visual);
}

#[gpui_kit::test]
fn card_only_submits_a_repeated_single_choice_after_all_questions_are_answered(
    cx: &mut TestAppContext,
) {
    let fixture = QuestionFixture::start(vec![question("first", false), question("second", false)]);
    let handle = open_question(&fixture, cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    draw(&mut visual);
    assert!(visual.debug_bounds("session-pending-question").is_some());
    click(&mut visual, "question-submit");
    click(&mut visual, "question-option:0:0");
    click(&mut visual, "question-option:0:0");
    assert!(visual.debug_bounds("question-repeat-hint").is_none());
    assert!(fixture
        .runtime
        .pending_question(&fixture.session.id)
        .is_some());

    click(&mut visual, "question-option:1:0");
    assert!(visual.debug_bounds("question-repeat-hint").is_some());
    click(&mut visual, "question-option:0:1");
    assert!(fixture
        .runtime
        .pending_question(&fixture.session.id)
        .is_some());
    click(&mut visual, "question-option:0:1");
    assert_eq!(
        fixture.answers.recv_timeout(WAIT).unwrap(),
        UserQuestionResponse::Submitted(vec![
            UserQuestionAnswer {
                id: "first".into(),
                selected: vec!["乙".into()],
                custom_text: None
            },
            UserQuestionAnswer {
                id: "second".into(),
                selected: vec!["甲".into()],
                custom_text: None
            },
        ]),
    );
    assert!(visual.debug_bounds("composer-question").is_none());
    assert!(visual.debug_bounds("session-pending-question").is_none());
}

#[gpui_kit::test]
fn card_accepts_multi_choice_and_masked_freeform_with_enter(cx: &mut TestAppContext) {
    let fixture = QuestionFixture::start(vec![
        question("multi", true),
        UserQuestion {
            options: Vec::new(),
            secret: true,
            allow_custom: false,
            ..question("secret", false)
        },
    ]);
    let handle = open_question(&fixture, cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);

    click(&mut visual, "question-option:0:0");
    click(&mut visual, "question-option:0:1");
    click(&mut visual, "question-option:0:0");
    click(&mut visual, "question-option:0:2");
    assert!(visual.debug_bounds("question-input:0").is_some());
    visual.simulate_input("多选补充");
    visual.simulate_keystrokes("enter");
    assert!(fixture
        .runtime
        .pending_question(&fixture.session.id)
        .is_some());

    click(&mut visual, "question-option:1:0");
    assert!(visual.debug_bounds("question-input:1").is_some());
    handle
        .update(&mut visual, |view, _, cx| {
            assert!(view.question_drafts[&fixture.session.id].questions[1]
                .custom_input
                .read(cx)
                .presentation()
                .is_masked());
        })
        .unwrap();
    visual.simulate_input("秘密");
    visual.simulate_keystrokes("enter");
    assert_eq!(
        fixture.answers.recv_timeout(WAIT).unwrap(),
        UserQuestionResponse::Submitted(vec![
            UserQuestionAnswer {
                id: "multi".into(),
                selected: vec!["乙".into()],
                custom_text: Some("多选补充".into()),
            },
            UserQuestionAnswer {
                id: "secret".into(),
                selected: Vec::new(),
                custom_text: Some("秘密".into()),
            },
        ]),
    );
}

#[gpui_kit::test]
fn new_question_discards_previous_draft_and_skip_dismisses_the_request(cx: &mut TestAppContext) {
    let mut long = question("long", false);
    long.options = (1..=12)
        .map(|index| UserQuestionOption {
            value: index.to_string(),
            label: format!("选择 {index}"),
            description: Some("选项说明".into()),
        })
        .collect();
    let fixture = QuestionFixture::start(vec![long]);
    fixture
        .runtime
        .submit_follow_up(
            &fixture.session.id,
            "你",
            "排队中的消息",
            Vec::new(),
            FollowUpMode::Queue,
        )
        .unwrap();
    let handle = open_question(&fixture, cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let session_id = &fixture.session.id;

    draw(&mut visual);
    let card = visual.debug_bounds("composer-question").unwrap();
    let queue = visual.debug_bounds("composer-queue").unwrap();
    let composer = visual.debug_bounds("composer").unwrap();
    let scroll = visual.debug_bounds("question-scroll").unwrap();
    let skip = visual.debug_bounds("question-dismiss").unwrap();
    assert_eq!(card.size.width, composer.size.width);
    assert!(card.bottom() <= queue.top() && queue.bottom() <= composer.top());
    assert!(scroll.size.height <= px(340.) && skip.top() >= scroll.bottom());
    assert!(composer.bottom() <= px(540.));

    click(&mut visual, "question-option:0:0");
    assert!(visual.debug_bounds("question-repeat-hint").is_some());
    visual.simulate_event(ScrollEvent {
        position: scroll.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-1000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    draw(&mut visual);
    assert!(
        visual
            .debug_bounds("question-option:0:12")
            .unwrap()
            .bottom()
            <= scroll.bottom()
    );
    assert_eq!(visual.debug_bounds("question-dismiss"), Some(skip));
    let mut replacement = fixture.pending.clone();
    replacement.question_id = "replacement".into();
    for question in [replacement, fixture.pending.clone()] {
        handle
            .update(&mut visual, |view, window, cx| {
                view.sync_events(
                    std::iter::once(RuntimeEvent::QuestionUpdated {
                        session_id: session_id.clone(),
                        question: Some(question),
                    }),
                    window,
                    cx,
                );
            })
            .unwrap();
        draw(&mut visual);
        assert!(visual.debug_bounds("question-repeat-hint").is_none());
    }
    let queued = fixture.runtime.list_queued_prompts(session_id);
    assert!(fixture
        .runtime
        .remove_queued_prompt(session_id, &queued[0].id));
    click(&mut visual, "question-dismiss");
    assert_eq!(
        fixture.answers.recv_timeout(WAIT).unwrap(),
        UserQuestionResponse::Dismissed
    );
    handle
        .update(&mut visual, |view, window, cx| {
            view.sync_events(fixture.events.try_iter(), window, cx);
            assert!(!view.question_drafts.contains_key(session_id));
        })
        .unwrap();
}

#[gpui_kit::test]
fn submit_button_uses_the_new_preset_after_switching_from_custom(cx: &mut TestAppContext) {
    let fixture = QuestionFixture::start(vec![question("single", false)]);
    let handle = open_question(&fixture, cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);

    click(&mut visual, "question-option:0:0");
    click(&mut visual, "question-option:0:2");
    visual.simulate_input("补充内容");
    click(&mut visual, "question-option:0:1");
    assert!(fixture
        .runtime
        .pending_question(&fixture.session.id)
        .is_some());
    assert!(visual.debug_bounds("question-input:0").is_none());
    click(&mut visual, "question-submit");
    assert_eq!(
        fixture.answers.recv_timeout(WAIT).unwrap(),
        UserQuestionResponse::Submitted(vec![UserQuestionAnswer {
            id: "single".into(),
            selected: vec!["乙".into()],
            custom_text: None,
        }]),
    );
}

#[gpui_kit::test]
fn stale_dismiss_shows_a_toast_and_runtime_clear_discards_the_draft(cx: &mut TestAppContext) {
    let fixture = QuestionFixture::start(vec![question("single", false)]);
    let handle = open_question(&fixture, cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let session_id = &fixture.session.id;

    click(&mut visual, "question-option:0:0");
    fixture
        .runtime
        .answer_question(
            session_id,
            &fixture.pending.question_id,
            UserQuestionResponse::Dismissed,
        )
        .unwrap();
    click(&mut visual, "question-dismiss");
    handle
        .update(&mut visual, |view, window, cx| {
            assert!(view.toast.is_some());
            assert!(view.question_drafts.contains_key(session_id));
            view.sync_events(fixture.events.try_iter(), window, cx);
            assert!(!view.question_drafts.contains_key(session_id));
        })
        .unwrap();
    draw(&mut visual);
    assert!(visual.debug_bounds("composer-question").is_none());
}
