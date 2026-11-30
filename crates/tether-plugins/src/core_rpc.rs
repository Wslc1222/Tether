//! 将 `core.*` 全量内核 RPC 方法直接映射到 `TetherRuntime`。
use crate::rpc::RpcError;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use tether_core::{
    AccessMode, ApprovalDecision, FollowUpMode, ImageAttachment, PermissionMode, SessionOrigin,
    SessionUpdate, TetherRuntime, UserQuestionAnswer, UserQuestionResponse,
};

fn parse<T: for<'de> Deserialize<'de>>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| RpcError::invalid_params(error.to_string()))
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|error| RpcError::internal(error.to_string()))
}

fn runtime_err(error: tether_core::RuntimeError) -> RpcError {
    use tether_core::RuntimeError;
    let code = match &error {
        RuntimeError::WorkspaceNotFound(_)
        | RuntimeError::SessionNotFound(_)
        | RuntimeError::RunnerNotRegistered(_)
        | RuntimeError::QuestionNotPending { .. }
        | RuntimeError::ApprovalNotPending { .. } => "not_found",
        RuntimeError::SessionBusy(_) | RuntimeError::WorkspaceBusy(_) => "busy",
        RuntimeError::EmptyPrompt
        | RuntimeError::InvalidApprovalOption(_)
        | RuntimeError::NotDirectory(_)
        | RuntimeError::WorkspaceAlreadyAdded(_)
        | RuntimeError::WorkspacePathChanged(_)
        | RuntimeError::InvalidAttachment(_) => "invalid_params",
        RuntimeError::ImagesNotSupported(_) => "unsupported",
        _ => "internal_error",
    };
    RpcError::new(code, error.to_string())
}

pub(crate) fn dispatch_core(
    runtime: &TetherRuntime,
    plugin_id: &str,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        // ---- 工作区 ----
        "core.list_workspaces" => to_value(runtime.list_workspaces().map_err(runtime_err)?),
        "core.add_workspace" => {
            #[derive(Deserialize)]
            struct Params {
                path: PathBuf,
                #[serde(default = "default_access_mode")]
                access_mode: AccessMode,
            }
            fn default_access_mode() -> AccessMode {
                AccessMode::ReadOnly
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .add_workspace(p.path, p.access_mode)
                    .map_err(runtime_err)?,
            )
        }
        "core.remove_workspace" => {
            #[derive(Deserialize)]
            struct Params {
                workspace_id: String,
            }
            let p: Params = parse(params)?;
            runtime
                .remove_workspace(&p.workspace_id)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.set_workspace_access_mode" => {
            #[derive(Deserialize)]
            struct Params {
                workspace_id: String,
                access_mode: AccessMode,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .set_workspace_access_mode(&p.workspace_id, p.access_mode)
                    .map_err(runtime_err)?,
            )
        }
        "core.set_workspace_default_runner" => {
            #[derive(Deserialize)]
            struct Params {
                workspace_id: String,
                runner_id: Option<String>,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .update_workspace_default_runner(&p.workspace_id, p.runner_id.as_deref())
                    .map_err(runtime_err)?,
            )
        }

        // ---- 会话 ----
        "core.list_sessions" => to_value(runtime.list_sessions().map_err(runtime_err)?),
        "core.get_session" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            to_value(runtime.get_session(&p.session_id).map_err(runtime_err)?)
        }
        "core.create_session" => {
            #[derive(Deserialize)]
            struct Params {
                workspace_id: String,
                runner_id: String,
                #[serde(default = "default_origin")]
                origin: SessionOrigin,
                title: String,
                #[serde(default)]
                external_session_id: Option<String>,
                #[serde(default)]
                model: Option<String>,
                #[serde(default)]
                thinking_level: Option<String>,
            }
            fn default_origin() -> SessionOrigin {
                SessionOrigin::Local
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .create_session_with_external_id(
                        &p.workspace_id,
                        &p.runner_id,
                        p.origin,
                        p.title,
                        p.external_session_id,
                        p.model,
                        p.thinking_level,
                    )
                    .map_err(runtime_err)?,
            )
        }
        "core.update_session" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                #[serde(flatten)]
                update: SessionUpdate,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .update_session(&p.session_id, p.update)
                    .map_err(runtime_err)?,
            )
        }
        "core.delete_session" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            runtime.delete_session(&p.session_id).map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.list_session_events" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .list_session_events(&p.session_id)
                    .map_err(runtime_err)?,
            )
        }
        "core.session_timeline" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            let (session, events) = runtime
                .session_timeline(&p.session_id)
                .map_err(runtime_err)?;
            Ok(json!({ "session": session, "events": events }))
        }
        "core.session_usage" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            to_value(runtime.session_usage(&p.session_id))
        }
        "core.all_session_usages" => to_value(runtime.all_session_usages()),

        // ---- 会话驱动与队列 ----
        "core.send_prompt" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                prompt: String,
                #[serde(default)]
                sender: Option<String>,
                #[serde(default)]
                images: Vec<ImageAttachment>,
            }
            let p: Params = parse(params)?;
            let sender = p.sender.unwrap_or_else(|| format!("plugin:{plugin_id}"));
            let request_id = runtime
                .send_prompt_with_images(&p.session_id, sender, p.prompt, p.images)
                .map_err(runtime_err)?;
            Ok(json!({ "request_id": request_id }))
        }
        "core.submit_follow_up" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                prompt: String,
                #[serde(default)]
                sender: Option<String>,
                #[serde(default)]
                images: Vec<ImageAttachment>,
                #[serde(default)]
                mode: FollowUpMode,
            }
            let p: Params = parse(params)?;
            let sender = p.sender.unwrap_or_else(|| format!("plugin:{plugin_id}"));
            to_value(
                runtime
                    .submit_follow_up(&p.session_id, sender, p.prompt, p.images, p.mode)
                    .map_err(runtime_err)?,
            )
        }
        "core.list_queue" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            to_value(runtime.list_queued_prompts(&p.session_id))
        }
        "core.remove_queued" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                queued_id: String,
            }
            let p: Params = parse(params)?;
            let removed = runtime.remove_queued_prompt(&p.session_id, &p.queued_id);
            Ok(json!({ "removed": removed }))
        }
        "core.resume_queue" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            let request_id = runtime
                .resume_queued_prompt(&p.session_id)
                .map_err(runtime_err)?;
            Ok(json!({ "request_id": request_id }))
        }
        "core.cancel_session" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            Ok(json!({ "cancelled": runtime.cancel_session(&p.session_id) }))
        }
        "core.cancel_request" => {
            #[derive(Deserialize)]
            struct Params {
                request_id: String,
            }
            let p: Params = parse(params)?;
            Ok(json!({ "cancelled": runtime.cancel_request(&p.request_id) }))
        }

        // ---- 问答与审批控制面 ----
        "core.list_pending_questions" => to_value(runtime.pending_questions()),
        "core.answer_question" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                question_id: String,
                answers: Option<Vec<UserQuestionAnswer>>,
            }
            let p: Params = parse(params)?;
            let response = match p.answers {
                Some(answers) => UserQuestionResponse::Submitted(answers),
                None => UserQuestionResponse::Dismissed,
            };
            runtime
                .answer_question(&p.session_id, &p.question_id, response)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.list_pending_approvals" => to_value(runtime.pending_approvals()),
        "core.respond_approval" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                approval_id: String,
                option_id: Option<String>,
            }
            let p: Params = parse(params)?;
            let decision = match p.option_id {
                Some(id) => ApprovalDecision::Selected(id),
                None => ApprovalDecision::Denied,
            };
            runtime
                .respond_approval(&p.session_id, &p.approval_id, decision)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }

        // ---- 全局设置、执行器、账号与终端接管 ----
        "core.get_permission_mode" => to_value(runtime.permission_mode()),
        "core.set_permission_mode" => {
            #[derive(Deserialize)]
            struct Params {
                mode: PermissionMode,
            }
            let p: Params = parse(params)?;
            runtime.set_permission_mode(p.mode);
            Ok(json!({ "mode": p.mode }))
        }
        "core.terminal_handoff_command" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
            }
            let p: Params = parse(params)?;
            Ok(json!({ "command": runtime.terminal_handoff_command(&p.session_id) }))
        }
        "core.list_runners" => to_value(runtime.runners()),
        "core.detect_runners" => to_value(runtime.detect_runners()),
        "core.list_accounts" => to_value(runtime.accounts()),
        "core.refresh_account" => {
            #[derive(Deserialize)]
            struct Params {
                runner_id: String,
            }
            let p: Params = parse(params)?;
            to_value(runtime.refresh_account(&p.runner_id))
        }
        _ => Err(RpcError::not_found(format!("未知的内核方法 {method}"))),
    }
}
