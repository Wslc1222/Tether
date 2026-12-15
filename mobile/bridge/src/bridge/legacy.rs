//! 只在旧手机的输出边界转换字段，快照缓存和断线回放队列始终使用宿主格式。
use serde_json::Value;

fn rename(value: &mut Value, from: &str, to: &str) {
    if let Some(fields) = value.as_object_mut() {
        if let Some(item) = fields.remove(from) {
            fields.insert(to.into(), item);
        }
    }
}

fn session(value: &mut Value) {
    rename(value, "has_bot_prompt", "has_brain_prompt");
    if value["origin"]["type"] == "bot" {
        let origin = &mut value["origin"];
        origin["type"] = "brain".into();
        rename(origin, "bot_id", "brain_id");
    }
}

pub(super) fn result(method: &str, value: &mut Value) {
    match method {
        "mobile.get_snapshot" | "mobile.list_sessions" | "bots.list" => {
            rename(value, "bots", "brains");
            rename(value, "bot_statuses", "brain_statuses");
            for key in ["brain_statuses", "statuses"] {
                if let Some(Value::Array(statuses)) = value.get_mut(key) {
                    for status in statuses {
                        rename(status, "bot_id", "brain_id");
                    }
                }
            }
            if let Some(Value::Array(sessions)) = value.get_mut("sessions") {
                sessions.iter_mut().for_each(session);
            }
        }
        "core.create_session" | "core.get_session" | "core.update_session" => session(value),
        "core.list_sessions" => {
            if let Value::Array(sessions) = value {
                sessions.iter_mut().for_each(session);
            }
        }
        "core.list_session_changes" => {
            if let Some(Value::Array(changes)) = value.get_mut("changes") {
                changes
                    .iter_mut()
                    .filter_map(|change| change.get_mut("session"))
                    .for_each(session);
            }
        }
        "core.session_timeline" => {
            if let Some(item) = value.get_mut("session") {
                session(item);
            }
        }
        _ => {}
    }
}

pub(super) fn event(frame: &mut Value) {
    match frame["event"].as_str() {
        Some("bots.status_changed") => {
            frame["event"] = "brains.status_changed".into();
            rename(&mut frame["data"]["status"], "bot_id", "brain_id");
        }
        Some("bots.mcp_audit") => {
            frame["event"] = "brains.mcp_audit".into();
            rename(&mut frame["data"]["audit"], "bot_id", "brain_id");
        }
        _ => {
            if let Some(item) = frame["data"].get_mut("session") {
                session(item);
            }
        }
    }
}
