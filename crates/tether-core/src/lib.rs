//! Tether 纯内核：统一会话模型、工作区策略、事件流与可插拔 CLI 执行器契约。
//!
//! 约束：零 UI、特定云端大脑与 HTTP 框架依赖。

pub mod bus;
pub mod event;
mod process;
pub mod proxy;
pub mod runner;
pub mod runners;
pub mod runtime;
pub mod session;
pub mod storage;
pub mod workspace;

pub use bus::{EventBus, RuntimeEvent};
pub use event::{ImageAttachment, SessionEvent, SessionEventKind};
pub use runner::{
    AgentRunner, CancellationToken, RunnerBrand, RunnerControl, RunnerError, RunnerEvent,
    RunnerInfo, RunnerOutcome, RunnerRequest, RunnerSteer,
};
pub use runtime::{FollowUpMode, FollowUpOutcome, QueuedPrompt, RuntimeError, TetherRuntime};
pub use session::{is_local_prompt_sender, Session, SessionOrigin, SessionStatus};
pub use storage::{SqliteStore, StoreError};
pub use workspace::{AccessMode, Workspace};
