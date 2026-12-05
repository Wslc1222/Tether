use std::collections::HashSet;

#[cfg(all(target_os = "macos", not(test)))]
use objc2_foundation::{NSString, NSUserDefaults};
#[cfg(any(target_os = "macos", test))]
use serde::{Deserialize, Serialize};

#[cfg(all(target_os = "macos", not(test)))]
const DEFAULTS_KEY: &str = "SidebarCollapsedState";

#[derive(Default)]
pub(super) struct Preferences {
    #[cfg(test)]
    saved: std::cell::RefCell<Option<String>>,
}

impl Preferences {
    pub(super) fn load(&self) -> (HashSet<String>, HashSet<String>) {
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(value) =
            NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str(DEFAULTS_KEY))
        {
            return deserialize(&value.to_string());
        }
        #[cfg(test)]
        if let Some(value) = self.saved.borrow().as_deref() {
            return deserialize(value);
        }
        Default::default()
    }

    pub(super) fn save(&self, workspaces: &HashSet<String>, groups: &HashSet<String>) {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            let defaults = NSUserDefaults::standardUserDefaults();
            let key = NSString::from_str(DEFAULTS_KEY);
            if let Some(value) = serialize(workspaces, groups) {
                let value = NSString::from_str(&value);
                // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
                unsafe { defaults.setObject_forKey(Some(&value), &key) };
            } else {
                defaults.removeObjectForKey(&key);
            }
        }
        #[cfg(test)]
        self.saved.replace(serialize(workspaces, groups));
        #[cfg(not(any(target_os = "macos", test)))]
        let _ = (workspaces, groups);
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Default, Serialize, Deserialize)]
struct CollapsedState<Ids> {
    workspaces: Ids,
    groups: Ids,
}

#[cfg(any(target_os = "macos", test))]
fn serialize(workspaces: &HashSet<String>, groups: &HashSet<String>) -> Option<String> {
    if workspaces.is_empty() && groups.is_empty() {
        return None;
    }
    let mut workspaces: Vec<_> = workspaces.iter().collect();
    let mut groups: Vec<_> = groups.iter().collect();
    workspaces.sort_unstable();
    groups.sort_unstable();
    Some(
        serde_json::to_string(&CollapsedState { workspaces, groups })
            .expect("侧栏折叠状态可以序列化为 JSON"),
    )
}

#[cfg(any(target_os = "macos", test))]
fn deserialize(value: &str) -> (HashSet<String>, HashSet<String>) {
    let CollapsedState { workspaces, groups } = serde_json::from_str(value).unwrap_or_default();
    (workspaces, groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_preferences_round_trip_in_id_order() {
        let workspaces = HashSet::from(["work-z".into(), "work-a".into()]);
        let groups = HashSet::from(["group-z".into(), "group-a".into()]);
        let saved = serialize(&workspaces, &groups).unwrap();
        assert_eq!(
            saved,
            r#"{"workspaces":["work-a","work-z"],"groups":["group-a","group-z"]}"#
        );
        assert_eq!(deserialize(&saved), (workspaces, groups));
    }

    #[test]
    fn invalid_collapse_preferences_restore_empty_sets() {
        for invalid in ["", "null", "{", r#"{"workspaces":["work"],"groups":[42]}"#] {
            assert_eq!(deserialize(invalid), Default::default());
        }
    }

    #[test]
    fn empty_collapse_preferences_remove_the_saved_value() {
        let preferences = Preferences::default();
        preferences.save(&HashSet::from(["work".into()]), &HashSet::new());
        assert!(preferences.saved.borrow().is_some());
        preferences.save(&HashSet::new(), &HashSet::new());
        assert!(preferences.saved.borrow().is_none());
        assert_eq!(preferences.load(), Default::default());
    }
}
