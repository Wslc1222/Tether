//! Tether 纯内核：统一会话模型、工作区策略、事件流与可插拔 CLI 执行器契约。
//!
//! 约束：零 UI 依赖、零特定云端大脑依赖。

pub mod event;
pub mod runner;
pub mod session;
pub mod workspace;

pub use event::{SessionEvent, SessionEventKind};
pub use runner::{AgentRunner, RunnerInfo, RunnerRequest, RunnerStartResult};
pub use session::{Session, SessionOrigin, SessionStatus};
pub use workspace::{AccessMode, Workspace};
