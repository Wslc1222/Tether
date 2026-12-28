//! Tether 纯内核：统一会话模型、工作区策略、事件流与可插拔 CLI 执行器契约。
//!
//! 约束：零 UI、特定云端 Bot 与 HTTP 框架依赖。

mod attachments;
mod budget;
pub use attachments::{AttachmentCleanup, AttachmentScan, ManagedDraftFile, PromptImageSource};
pub mod bot_tools;
pub mod bus;
pub mod event;
mod process;
pub mod proxy;
pub mod runner;
pub mod runners;
pub mod runtime;
pub mod session;
pub mod storage;
mod usage;
pub mod workspace;

pub use bus::{EventBus, RuntimeEvent};
pub use event::{
    ImageAttachment, PlanEntry, PlanPriority, PlanStatus, SessionEvent, SessionEventKind,
    SessionEventsPage, ToolCallContent, ToolCallKind, ToolCallStatus, ToolLocation,
};
pub use runner::{
    slash_completion_range, AgentRunner, ApprovalDecision, ApprovalOption, CancellationToken,
    PendingApproval, PendingUserQuestion, PermissionMode, RunnerApprovalRequest, RunnerBrand,
    RunnerControl, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome, RunnerQuestionRequest,
    RunnerRequest, RunnerSlashCommand, RunnerSlashCommandKind, RunnerSlashInvocation, RunnerSteer,
    ServiceTierOption, TextCompletionRequest, TextCompletionResult, UserQuestion,
    UserQuestionAnswer, UserQuestionOption, UserQuestionResponse,
};
pub use runtime::{
    FollowUpMode, FollowUpOutcome, GeneratedTitle, QueuedPrompt, RuntimeError, SessionUpdate,
    TetherRuntime, TitleGenerationConfig, TitleGenerationMessage, TitleGenerationRequest,
};
pub use session::{
    is_bot_prompt_sender, is_local_prompt_sender, Session, SessionChange, SessionChangeKind,
    SessionChangesPage, SessionOrigin, SessionScope, SessionStatus,
};
pub use storage::{SqliteStore, StoreError};
pub use usage::{
    AccountLimit, AccountPlan, AccountState, ContextUsage, RunnerAccountInfo, SessionUsage,
    TokenBreakdown, TurnMetrics,
};
pub use workspace::{AccessMode, Workspace, WorkspaceGroup};
