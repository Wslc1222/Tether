use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub path: PathBuf,
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// 单条会话事件（持久化至本地 SQLite 并实时广播给 GPUI 与 Bot 适配器）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEvent {
    pub id: String,
    pub session_id: String,
    pub request_id: Option<String>,
    pub timestamp_ms: i64,
    pub kind: SessionEventKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEventsPage {
    pub events: Vec<SessionEvent>,
    pub has_older: bool,
    pub has_newer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEventKind {
    /// 用户或远程 Bot 发送的原始指令
    Prompt {
        sender: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageAttachment>,
    },
    /// 模型思考摘要（默认折叠展示）
    ThoughtDelta {
        text: String,
    },
    /// 正文流式回复
    AssistantDelta {
        text: String,
    },
    /// 工具调用步骤（文件读写、命令执行等）
    ToolCall {
        tool_name: String,
        summary: String,
        ok: Option<bool>,
    },
    /// 本轮请求完成
    Completed {
        summary: String,
        changed_files: Vec<String>,
    },
    /// 请求失败或被取消
    Failed {
        message: String,
    },
    Cancelled,
}

#[cfg(test)]
#[test]
fn prompt_json_remains_compatible_with_existing_events() {
    let old = serde_json::json!({"type": "prompt", "sender": "你", "text": "继续"});
    let event: SessionEventKind = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(&event, SessionEventKind::Prompt { images, .. } if images.is_empty()));
    assert_eq!(serde_json::to_value(event).unwrap(), old);

    let with_image = serde_json::json!({
        "type": "prompt", "sender": "你", "text": "",
        "images": [{"path": "/tmp/screenshot.png", "mime_type": "image/png"}]
    });
    let event: SessionEventKind = serde_json::from_value(with_image.clone()).unwrap();
    assert!(matches!(
        &event, SessionEventKind::Prompt { images, .. }
            if matches!(images.as_slice(), [image] if image.path == std::path::Path::new("/tmp/screenshot.png")
                && image.mime_type == "image/png" && image.name.is_none())
    ));
    assert_eq!(serde_json::to_value(event).unwrap(), with_image);
}
