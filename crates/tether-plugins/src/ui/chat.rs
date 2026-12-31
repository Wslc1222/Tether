use super::{AvatarShape, AvatarVariant, CompletionTrigger, UiNode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tether_core::{ToolCallContent, ToolCallKind, ToolCallStatus, ToolLocation, UserQuestion};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatCardTint {
    Avatar,
    Accent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatComposerSurface {
    Elevated,
    Tinted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatActionsVisibility {
    Always,
    Hover,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatComposer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<ChatComposerSurface>,
    pub input_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub value: String,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_on_enter: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emit_on_change: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completions: Option<Vec<CompletionTrigger>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ChatReply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<ChatQueue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_control_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_control_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_control_payload: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<Box<UiNode>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<ChatControl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leading_actions: Vec<UiNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trailing_actions: Vec<UiNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatReply {
    pub label: String,
    pub cancel_action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatQueue {
    pub title: String,
    pub items: Vec<ChatQueueItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<ChatAction>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatQueueItem {
    pub id: String,
    pub preview: String,
    #[serde(default)]
    pub image_count: u32,
    pub remove_action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<ChatAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatAction {
    pub label: String,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatApprovalOption {
    pub id: String,
    pub label: String,
    pub allow: bool,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatControl {
    Approval {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        options: Vec<ChatApprovalOption>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extra_actions: Vec<UiNode>,
    },
    Question {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        questions: Vec<UserQuestion>,
        submit_action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit_payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skip_action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skip_payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extra_actions: Vec<UiNode>,
    },
}

impl ChatControl {
    pub(super) fn extra_actions(&self) -> &[UiNode] {
        match self {
            Self::Approval { extra_actions, .. } | Self::Question { extra_actions, .. } => {
                extra_actions
            }
        }
    }

    pub(super) fn extra_actions_mut(&mut self) -> &mut Vec<UiNode> {
        match self {
            Self::Approval { extra_actions, .. } | Self::Question { extra_actions, .. } => {
                extra_actions
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<ChatMessageSurface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<ChatMessageBlock>>,
    pub role: ChatMessageRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlighted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<ChatMessageAppearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_tone: Option<ChatMessageTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_tint: Option<ChatCardTint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_visibility: Option<ChatActionsVisibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<ChatMessageSender>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ChatMessageQuote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_format: Option<ChatContentFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_groups: Option<Vec<ChatProcessGroup>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_turn: Option<ChatSessionTurnRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collapsed_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_tone: Option<ChatMessageTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ChatMessageImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<UiNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<UiNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessageSender {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_tone: Option<ChatMessageTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_shape: Option<AvatarShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_src: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_variant: Option<AvatarVariant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<ChatMessageBadge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessageBadge {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<ChatMessageTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dot: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessageQuote {
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessageImage {
    pub path: std::path::PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSessionTurnRef {
    pub session_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatProcessGroup {
    pub id: String,
    pub items: Vec<ChatProcessItem>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub at_tail: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageRole {
    User,
    Assistant,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageAppearance {
    Plain,
    Compact,
    Danger,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatContentFormat {
    Plain,
    Markdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageTone {
    Muted,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    #[serde(alias = "brain")]
    Bot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatProcessItem {
    Thought {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        text: String,
    },
    ToolCall {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        tool_name: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(rename = "tool_kind")]
        kind: Option<ToolCallKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<ToolCallStatus>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        locations: Vec<ToolLocation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolCallContent>,
    },
}

impl ChatMessageTone {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Muted => "muted",
            Self::Accent => "accent",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Danger => "danger",
            Self::Info => "info",
            Self::Bot => "bot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatTimeline {
    /// 宿主按指针判断整页是否被替换，子节点 patch 保留此标识。
    #[serde(skip)]
    pub page_identity: std::sync::Arc<()>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_to_item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_to_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stick_to_bottom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<ChatTimelinePresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header: Vec<UiNode>,
    pub items: Vec<UiNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub footer: Vec<UiNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<Box<UiNode>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub minimap: Vec<ChatMinimapItem>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatTimelinePresentation {
    #[default]
    Structured,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMinimapItem {
    pub id: String,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substantial: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<ChatMessageRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_jump_unloaded_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_jump_unloaded_payload: Option<Value>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatMessageSurface {
    Elevated,
    Tinted,
    Subtle,
    Flat,
    Plain,
}

pub use tether_core::{
    PlanEntry as ChatPlanEntry, PlanPriority as ChatPlanPriority, PlanStatus as ChatPlanStatus,
};
#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStreamPart {
    Process,
    Content,
    Plan,
    ChangedFiles,
    Status,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatMessageBlock {
    Markdown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        text: String,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        text: String,
    },
    Quote {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
    },
    ProcessGroup {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        group: ChatProcessGroup,
    },
    Diff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        patch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collapsed: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_bytes: Option<usize>,
    },
    Terminal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        live: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        collapsed: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_bytes: Option<usize>,
    },
    Plan {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        entries: Vec<ChatPlanEntry>,
    },
    Images {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        items: Vec<ChatMessageImage>,
    },
    ChangedFiles {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        files: Vec<String>,
    },
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        detail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<ChatMessageTone>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking: Option<bool>,
    },
    TurnStream {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        session_id: String,
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segment: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include: Option<Vec<TurnStreamPart>>,
    },
    Custom {
        node: Box<UiNode>,
    },
}

impl ChatMessageBlock {
    pub fn kind_and_key(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Markdown { key, .. } => ("markdown", key.as_deref()),
            Self::Text { key, .. } => ("text", key.as_deref()),
            Self::Quote { key, .. } => ("quote", key.as_deref()),
            Self::ProcessGroup { key, .. } => ("process_group", key.as_deref()),
            Self::Diff { key, .. } => ("diff", key.as_deref()),
            Self::Terminal { key, .. } => ("terminal", key.as_deref()),
            Self::Plan { key, .. } => ("plan", key.as_deref()),
            Self::Images { key, .. } => ("images", key.as_deref()),
            Self::ChangedFiles { key, .. } => ("changed_files", key.as_deref()),
            Self::Status { key, .. } => ("status", key.as_deref()),
            Self::TurnStream { key, .. } => ("turn_stream", key.as_deref()),
            Self::Custom { node } => ("custom", node.key()),
        }
    }
}

#[cfg(test)]
#[test]
fn turn_segments_match_wire_schema_and_omit_null_on_serialization() {
    use serde_json::json;

    let schema = serde_json::from_str(include_str!(
        "../../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame =
        |root| json!({"id":"1","method":"ui.render","params":{"slot":"main_view","root":root}});
    let message = json!({
        "kind":"chat_message","role":"assistant",
        "source_turn":{"session_id":"s","request_id":"r"},
        "blocks":[{"kind":"turn_stream","session_id":"s","request_id":"r"}]
    });
    validator.validate(&frame(message.clone())).unwrap();
    let original: UiNode = serde_json::from_value(message.clone()).unwrap();
    assert_eq!(serde_json::to_value(original).unwrap(), message);
    for path in ["/source_turn", "/blocks/0"] {
        for segment in [
            json!(0),
            json!(2),
            json!(null),
            json!(-1),
            json!(1.5),
            json!("1"),
        ] {
            let mut wire = message.clone();
            wire.pointer_mut(path).unwrap()["segment"] = segment.clone();
            let parsed = serde_json::from_value::<UiNode>(wire.clone());
            if segment.is_null() || segment.is_u64() {
                validator.validate(&frame(wire.clone())).unwrap();
                let expected = if segment.is_null() { &message } else { &wire };
                assert_eq!(&serde_json::to_value(parsed.unwrap()).unwrap(), expected);
            } else {
                assert!(parsed.is_err());
                assert!(!validator.is_valid(&frame(wire)));
            }
        }
    }
}
