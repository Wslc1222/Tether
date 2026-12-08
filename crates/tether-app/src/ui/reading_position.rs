use std::collections::HashMap;

#[cfg(all(target_os = "macos", not(test)))]
use objc2_foundation::{NSString, NSUserDefaults};
use serde::{Deserialize, Serialize};

#[cfg(all(target_os = "macos", not(test)))]
const DEFAULTS_KEY: &str = "SessionReadingAnchors";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReadingAnchor {
    Latest,
    /// 轮次首条事件的持久 ID。
    Turn(String),
}

pub(super) type SessionReadingAnchors = HashMap<String, ReadingAnchor>;

pub(super) fn load() -> SessionReadingAnchors {
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(value) =
        NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str(DEFAULTS_KEY))
    {
        return deserialize(&value.to_string());
    }
    SessionReadingAnchors::new()
}

pub(super) fn save(anchors: &SessionReadingAnchors) {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(DEFAULTS_KEY);
        if anchors.is_empty() {
            defaults.removeObjectForKey(&key);
        } else {
            let value = NSString::from_str(&serialize(anchors));
            // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
            unsafe { defaults.setObject_forKey(Some(&value), &key) };
        }
    }
    #[cfg(not(all(target_os = "macos", not(test))))]
    let _ = anchors;
}

#[cfg(any(target_os = "macos", test))]
fn serialize(anchors: &SessionReadingAnchors) -> String {
    serde_json::to_string(anchors).expect("会话阅读位置可以序列化为 JSON")
}

#[cfg(any(target_os = "macos", test))]
fn deserialize(value: &str) -> SessionReadingAnchors {
    serde_json::from_str(value).unwrap_or_default()
}

impl super::TetherWindow {
    pub(super) fn schedule_reading_anchor_write(&mut self, cx: &mut gpui_kit::Context<Self>) {
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(350));
        self.reading_anchor_write = Some(cx.spawn(async move |view, cx| {
            delay.await;
            let _ = view.update(cx, |view, _| {
                save(&view.session_reading_anchors);
                view.reading_anchor_write = None;
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_anchors_restore_both_latest_and_a_saved_turn() {
        let saved =
            r#"{"session-at-bottom":"latest","session-in-history":{"turn":"prompt-event-id"}}"#;
        let anchors = SessionReadingAnchors::from([
            ("session-at-bottom".into(), ReadingAnchor::Latest),
            (
                "session-in-history".into(),
                ReadingAnchor::Turn("prompt-event-id".into()),
            ),
        ]);
        assert_eq!(deserialize(saved), anchors);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&serialize(&anchors)).unwrap(),
            serde_json::from_str::<serde_json::Value>(saved).unwrap()
        );
    }

    #[test]
    fn invalid_preferences_restore_no_anchors() {
        for invalid in ["", "null", r#"{"session":{"turn":42}}"#] {
            assert!(deserialize(invalid).is_empty());
        }
    }
}
