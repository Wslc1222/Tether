//! 将 `core.*` 全量内核 RPC 方法直接映射到 `TetherRuntime`。
use crate::{rpc::RpcError, ui::PromptImage};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tether_core::{
    AccessMode, ApprovalDecision, FollowUpMode, FollowUpOutcome, PermissionMode, PromptImageSource,
    SessionOrigin, SessionUpdate, StoreError, TetherRuntime, TitleGenerationRequest,
    UserQuestionAnswer, UserQuestionResponse,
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
        | RuntimeError::WorkspaceGroupNotFound(_)
        | RuntimeError::SessionNotFound(_)
        | RuntimeError::RunnerNotRegistered(_)
        | RuntimeError::Storage(StoreError::SessionEventCursorNotFound { .. })
        | RuntimeError::QuestionNotPending { .. }
        | RuntimeError::ApprovalNotPending { .. } => "not_found",
        RuntimeError::SessionBusy(_) | RuntimeError::WorkspaceBusy(_) => "busy",
        RuntimeError::NoAvailableRunner => "unavailable",
        RuntimeError::Storage(StoreError::InvalidSessionScope)
        | RuntimeError::EmptyPrompt
        | RuntimeError::EmptyWorkspaceGroupName
        | RuntimeError::InvalidWorkspaceOrder
        | RuntimeError::InvalidApprovalOption(_)
        | RuntimeError::NotDirectory(_)
        | RuntimeError::WorkspaceAlreadyAdded(_)
        | RuntimeError::WorkspacePathChanged(_)
        | RuntimeError::InvalidAttachment(_) => "invalid_params",
        RuntimeError::ImagesNotSupported(_) => "unsupported",
        RuntimeError::TitleGeneration(_)
        | RuntimeError::Storage(_)
        | RuntimeError::WorkspacePath { .. }
        | RuntimeError::SessionNotRunning(_)
        | RuntimeError::Worker(_)
        | RuntimeError::InvalidRunnerEvent => "internal_error",
    };
    RpcError::new(code, error.to_string())
}

fn prepare_prompt_images(images: Vec<Value>) -> Result<Vec<PromptImageSource>, RpcError> {
    images
        .into_iter()
        .map(|value| {
            if value.get("data_base64").is_none() {
                return Ok(PromptImageSource::Borrowed(parse(value)?));
            }
            let image: PromptImage = parse(value)?;
            if !matches!(
                image.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            ) {
                return Err(RpcError::invalid_params("不支持的图片 media_type"));
            }
            let bytes = STANDARD
                .decode(image.data_base64)
                .map_err(|_| RpcError::invalid_params("图片 data_base64 无效"))?;
            if bytes.is_empty() || bytes.len() > 20 * 1024 * 1024 {
                return Err(RpcError::invalid_params(
                    "图片大小必须在 1 字节至 20 MiB 之间",
                ));
            }
            Ok(PromptImageSource::Inline {
                bytes,
                mime_type: image.media_type,
                name: image.filename,
            })
        })
        .collect()
}

pub(crate) fn dispatch_core(
    runtime: &TetherRuntime,
    plugin_id: &str,
    _data_dir: &Path,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        // ---- 工作区 ----
        "core.list_workspaces" => to_value(runtime.list_workspaces().map_err(runtime_err)?),
        "core.list_workspace_groups" => {
            to_value(runtime.list_workspace_groups().map_err(runtime_err)?)
        }
        "core.create_workspace_group" => {
            #[derive(Deserialize)]
            struct Params {
                name: String,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .create_workspace_group(&p.name)
                    .map_err(runtime_err)?,
            )
        }
        "core.rename_workspace_group" => {
            #[derive(Deserialize)]
            struct Params {
                group_id: String,
                name: String,
            }
            let p: Params = parse(params)?;
            runtime
                .rename_workspace_group(&p.group_id, &p.name)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.delete_workspace_group" => {
            #[derive(Deserialize)]
            struct Params {
                group_id: String,
            }
            let p: Params = parse(params)?;
            runtime
                .delete_workspace_group(&p.group_id)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.move_workspace" => {
            #[derive(Deserialize)]
            struct Params {
                workspace_id: String,
                group_id: Option<String>,
                before_workspace_id: Option<String>,
            }
            let p: Params = parse(params)?;
            runtime
                .move_workspace(
                    &p.workspace_id,
                    p.group_id.as_deref(),
                    p.before_workspace_id.as_deref(),
                )
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.reorder_workspaces" => {
            #[derive(Deserialize)]
            struct Params {
                group_id: Option<String>,
                workspace_ids: Vec<String>,
            }
            let p: Params = parse(params)?;
            runtime
                .reorder_workspaces(p.group_id.as_deref(), &p.workspace_ids)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
        "core.reorder_workspace_groups" => {
            #[derive(Deserialize)]
            struct Params {
                group_ids: Vec<String>,
            }
            let p: Params = parse(params)?;
            runtime
                .reorder_workspace_groups(&p.group_ids)
                .map_err(runtime_err)?;
            Ok(json!({ "ok": true }))
        }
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
        "core.get_title_generation_config" => to_value(runtime.title_generation_config()),
        "core.set_title_generation_config" => {
            // 持久化配置允许缺省字段，RPC 整体替换配置时必须显式指定开关。
            if params.get("enabled").is_none() {
                return Err(RpcError::invalid_params("缺少 enabled"));
            }
            to_value(
                runtime
                    .set_title_generation_config(parse(params)?)
                    .map_err(runtime_err)?,
            )
        }
        "core.generate_session_title" => {
            let request: TitleGenerationRequest = parse(params)?;
            if request.max_chars == Some(0) {
                return Err(RpcError::invalid_params("max_chars 必须大于 0"));
            }
            to_value(
                runtime
                    .generate_session_title(request)
                    .map_err(runtime_err)?,
            )
        }
        "core.list_sessions" | "core.list_session_changes" => {
            #[derive(Default, Deserialize)]
            struct Params {
                #[serde(default)]
                cursor: Option<u64>,
                scope: Option<tether_core::SessionScope>,
                owner_plugin: Option<String>,
                #[serde(default)]
                limit: Option<usize>,
                #[serde(default)]
                workspace_id: Option<String>,
            }
            let p: Params = if params.is_null() {
                Params::default()
            } else {
                parse(params)?
            };
            let scope = p.scope.unwrap_or_default();
            if method == "core.list_sessions" {
                return to_value(
                    runtime
                        .list_sessions_scoped(
                            p.workspace_id.as_deref(),
                            scope,
                            p.owner_plugin.as_deref(),
                        )
                        .map_err(runtime_err)?,
                );
            }
            to_value(
                runtime
                    .list_session_changes_scoped(
                        p.cursor.unwrap_or(0),
                        p.limit.unwrap_or(50),
                        p.workspace_id.as_deref(),
                        scope,
                        p.owner_plugin.as_deref(),
                    )
                    .map_err(runtime_err)?,
            )
        }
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
                #[serde(default)]
                managed: bool,
                title: String,
                #[serde(default)]
                external_session_id: Option<String>,
                #[serde(default)]
                model: Option<String>,
                #[serde(default)]
                thinking_level: Option<String>,
                #[serde(default)]
                service_tier: Option<String>,
                #[serde(default)]
                permission_mode: Option<PermissionMode>,
            }
            fn default_origin() -> SessionOrigin {
                SessionOrigin::Local
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .create_session_with_options(
                        &p.workspace_id,
                        &p.runner_id,
                        p.origin,
                        p.title,
                        p.external_session_id,
                        p.model,
                        p.thinking_level,
                        p.service_tier,
                        p.permission_mode,
                        p.managed.then(|| plugin_id.to_owned()),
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
        // 历史与 core.session_event 共用落盘的预算化快照，不拼接 Runner 原包、环境或凭据。
        "core.list_session_events" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                before_id: Option<String>,
                limit: Option<usize>,
            }
            let p: Params = parse(params)?;
            if p.before_id.is_none() && p.limit.is_none() {
                to_value(
                    runtime
                        .list_session_events(&p.session_id)
                        .map_err(runtime_err)?,
                )
            } else {
                to_value(
                    runtime
                        .list_session_events_page(
                            &p.session_id,
                            p.before_id.as_deref(),
                            p.limit.unwrap_or(50),
                        )
                        .map_err(runtime_err)?,
                )
            }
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
        "core.scan_orphan_attachments" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Scan {}
            // serde 的空结构体也接受空序列，协议这里只允许对象。
            if !params.is_object() {
                return Err(RpcError::invalid_params("扫描参数必须为空对象"));
            }
            let _: Scan = parse(params)?;
            to_value(
                runtime
                    .scan_orphan_attachments()
                    .map_err(|e| runtime_err(e.into()))?,
            )
        }
        "core.cleanup_orphan_attachments" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Cleanup {
                token: String,
            }
            let p: Cleanup = parse(params)?;
            to_value(
                runtime
                    .cleanup_orphan_attachments(&p.token)
                    .map_err(|e| runtime_err(e.into()))?,
            )
        }
        "core.send_prompt" | "core.submit_follow_up" => {
            #[derive(Deserialize)]
            struct Params {
                session_id: String,
                prompt: String,
                sender: Option<String>,
                #[serde(default)]
                images: Vec<Value>,
                #[serde(default)]
                mode: FollowUpMode,
                thinking_level: Option<String>,
                service_tier: Option<String>,
            }
            let p: Params = parse(params)?;
            let mode = (method == "core.submit_follow_up").then_some(p.mode);
            let outcome = runtime
                .submit_image_sources(
                    &p.session_id,
                    p.sender.unwrap_or_else(|| format!("plugin:{plugin_id}")),
                    p.prompt,
                    prepare_prompt_images(p.images)?,
                    mode,
                    p.thinking_level,
                    p.service_tier,
                )
                .map_err(runtime_err)?;
            if mode.is_none() {
                let FollowUpOutcome::Started { request_id } = outcome else {
                    unreachable!()
                };
                Ok(json!({"request_id": request_id}))
            } else {
                to_value(outcome)
            }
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
        "core.list_runner_commands" => {
            #[derive(Deserialize)]
            struct Params {
                runner_id: String,
                workspace_id: String,
                session_id: Option<String>,
            }
            let p: Params = parse(params)?;
            to_value(
                runtime
                    .list_runner_commands(&p.runner_id, &p.workspace_id, p.session_id.as_deref())
                    .map_err(runtime_err)?,
            )
        }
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

#[cfg(test)]
mod tests {
    use super::dispatch_core;
    use serde_json::{json, Value};
    use tether_core::{
        AccessMode, RuntimeEvent, SessionEvent, SessionEventKind, SessionOrigin, SqliteStore,
        TetherRuntime,
    };

    #[test]
    fn session_permission_rpcs_preserve_omitted_overrides_and_clear_on_null() {
        let dir = tempfile::tempdir().unwrap();
        let runtime =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let workspace = runtime
            .add_workspace(dir.path(), AccessMode::ReadOnly)
            .unwrap();
        let call =
            |method, params| dispatch_core(&runtime, "test-plugin", dir.path(), method, params);
        let created = call(
            "core.create_session",
            json!({
                "workspace_id": workspace.id, "runner_id": "agy", "title": "权限",
                "permission_mode": "full_access"
            }),
        )
        .unwrap();
        let session_id = created["id"].as_str().unwrap();
        assert_eq!(created["permission_mode"], "full_access");
        let summary = crate::PluginSessionSummary::new(
            runtime.get_session(session_id).unwrap().unwrap(),
            None,
        );
        assert_eq!(
            serde_json::to_value(summary).unwrap()["permission_mode"],
            "full_access"
        );
        for (params, expected) in [
            (
                json!({"session_id": session_id, "title": "改名"}),
                json!("full_access"),
            ),
            (
                json!({"session_id": session_id, "permission_mode": "cli_default"}),
                json!("cli_default"),
            ),
            (
                json!({"session_id": session_id, "permission_mode": null}),
                Value::Null,
            ),
        ] {
            let updated = call("core.update_session", params).unwrap();
            assert_eq!(updated["permission_mode"], expected);
        }
    }

    #[test]
    fn unread_rpc_is_scoped_to_the_latest_request() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tether.db");
        let store = SqliteStore::open(&db).unwrap();
        let runtime = TetherRuntime::with_default_runners(SqliteStore::open(&db).unwrap()).unwrap();
        let workspace = runtime
            .add_workspace(dir.path(), AccessMode::ReadOnly)
            .unwrap();
        let session = runtime
            .create_session(
                &workspace.id,
                "agy",
                SessionOrigin::Local,
                "群聊",
                None,
                None,
            )
            .unwrap();
        let call = |params| {
            dispatch_core(
                &runtime,
                "test-plugin",
                dir.path(),
                "core.update_session",
                params,
            )
        };
        let append_completed = |request_id: &str, timestamp_ms| {
            store
                .append_event(&SessionEvent {
                    id: format!("{request_id}-done"),
                    session_id: session.id.clone(),
                    request_id: Some(request_id.into()),
                    timestamp_ms,
                    kind: SessionEventKind::Completed {
                        summary: "完成".into(),
                        changed_files: vec![],
                    },
                })
                .unwrap();
        };
        let set_unread = || {
            call(json!({"session_id": session.id, "unread": true})).unwrap();
        };
        let clear_unread = |request_id: Value| {
            call(json!({
                "session_id": session.id, "unread": false, "unread_request_id": request_id,
            }))
            .unwrap()
        };

        append_completed("req-A", 2);
        set_unread();
        let events = runtime.subscribe();
        assert_eq!(clear_unread(json!("req-A"))["unread"], false);
        assert!(events.try_iter().any(|event| matches!(
            event, RuntimeEvent::SessionUnreadUpdated { session_id, unread: false }
                if session_id == session.id
        )));

        append_completed("req-B", 1);
        store
            .append_event(&SessionEvent {
                id: "without-request".into(),
                session_id: session.id.clone(),
                request_id: None,
                timestamp_ms: 3,
                kind: SessionEventKind::AssistantDelta {
                    text: "独立事件".into(),
                },
            })
            .unwrap();
        set_unread();
        for stale_or_blank in ["req-A", "", " \t "] {
            let events = runtime.subscribe();
            assert_eq!(clear_unread(json!(stale_or_blank))["unread"], true);
            assert!(!events
                .try_iter()
                .any(|event| matches!(event, RuntimeEvent::SessionUnreadUpdated { .. })));
        }
        let invalid = call(json!({
            "session_id": session.id, "unread": false, "unread_request_id": 42,
        }))
        .unwrap_err();
        assert_eq!(invalid.code, "invalid_params");
        assert_eq!(clear_unread(json!("req-B"))["unread"], false);
        set_unread();
        assert_eq!(clear_unread(Value::Null)["unread"], false);
    }

    #[test]
    fn list_session_events_keeps_legacy_array_and_returns_sequence_pages_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tether.db");
        let store = SqliteStore::open(&db).unwrap();
        let runtime = TetherRuntime::with_default_runners(SqliteStore::open(&db).unwrap()).unwrap();
        let workspace = runtime
            .add_workspace(dir.path(), AccessMode::ReadOnly)
            .unwrap();
        let session = runtime
            .create_session(
                &workspace.id,
                "agy",
                SessionOrigin::Local,
                "时间线",
                None,
                None,
            )
            .unwrap();
        for (id, timestamp_ms) in [("a", 3), ("b", 1), ("c", 1)] {
            store
                .append_event(&SessionEvent {
                    id: id.into(),
                    session_id: session.id.clone(),
                    request_id: None,
                    timestamp_ms,
                    kind: SessionEventKind::AssistantDelta { text: id.into() },
                })
                .unwrap();
        }

        let call = |params| {
            dispatch_core(
                &runtime,
                "test-plugin",
                dir.path(),
                "core.list_session_events",
                params,
            )
        };
        let legacy = call(json!({"session_id": session.id})).unwrap();
        let events = legacy.as_array().unwrap();
        assert_eq!(
            events
                .iter()
                .map(|event| event["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(
            call(json!({"session_id":session.id,"before_id":null,"limit":null})).unwrap(),
            legacy
        );
        let page = call(json!({"session_id":session.id,"limit":2})).unwrap();
        assert_eq!(
            page,
            json!({
                "events": &events[1..], "has_older": true, "has_newer": false
            })
        );
        let schema: Value = serde_json::from_str(include_str!(
            "../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        let page_schema = jsonschema::draft202012::new(&json!({
            "$defs": schema["$defs"],
            "$ref": "#/$defs/SessionEventsPage"
        }))
        .unwrap();
        page_schema.validate(&page).unwrap();
        assert_eq!(
            call(json!({"session_id":session.id,"before_id":"b"})).unwrap(),
            json!({
                "events": &events[..1], "has_older": false, "has_newer": true
            })
        );
        let error = call(json!({"session_id":session.id,"before_id":"missing"})).unwrap_err();
        assert_eq!(error.code, "not_found");
        assert!(error.message.contains("missing"));
    }

    #[test]
    fn prompt_images_ignore_inline_paths_and_borrow_legacy_files() {
        use super::{prepare_prompt_images, PromptImageSource};
        let images = prepare_prompt_images(vec![
            json!({"path":"/shared.png","mime_type":"image/png"}),
            json!({"path":"/shared.png","media_type":"image/png","data_base64":"aW5saW5l"}),
        ])
        .unwrap();
        assert!(
            matches!(&images[0], PromptImageSource::Borrowed(i) if i.path.to_str()==Some("/shared.png"))
        );
        assert!(matches!(&images[1], PromptImageSource::Inline{bytes,..} if bytes==b"inline"));
        assert!(prepare_prompt_images(vec![
            json!({"path":"/x","mime_type":"image/png","data_base64":null})
        ])
        .is_err());
    }

    #[test]
    fn cleanup_rpc_requires_a_current_scan() {
        let dir = tempfile::tempdir().unwrap();
        let runtime =
            TetherRuntime::new(SqliteStore::open_in_memory_with_attachments(dir.path()).unwrap())
                .unwrap();
        let call = |method, params| dispatch_core(&runtime, "test", dir.path(), method, params);
        let file = dir.path().join("7aa17d80-67c7-4baf-8479-5916f9a95513.png");
        std::fs::write(&file, b"image").unwrap();
        let scan = call("core.scan_orphan_attachments", json!({})).unwrap();
        assert_eq!(scan["bytes"], 5);
        assert!(call("core.scan_orphan_attachments", json!([])).is_err());
        let err = call("core.scan_orphan_attachments", json!({"path":"/tmp"})).unwrap_err();
        assert_eq!(err.code, "invalid_params");
        assert!(call("core.cleanup_orphan_attachments", json!({"token":"forged"})).is_err());
        assert!(file.exists());
        let params = json!({"token":scan["token"]});
        let result = call("core.cleanup_orphan_attachments", params.clone()).unwrap();
        assert_eq!(result["count"], 1);
        assert!(!file.exists());
        assert!(call("core.cleanup_orphan_attachments", params).is_err());
    }

    #[test]
    fn workspace_group_rpcs_persist_moves_order_and_sessions_after_group_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tether.db");
        let runtime = TetherRuntime::with_default_runners(SqliteStore::open(&db).unwrap()).unwrap();
        let workspaces = ["first", "second", "third"].map(|name| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            runtime.add_workspace(path, AccessMode::ReadOnly).unwrap()
        });
        let [first, second, third] = workspaces.each_ref().map(|workspace| workspace.id.as_str());
        let session = runtime
            .create_session(second, "agy", SessionOrigin::Local, "保留", None, None)
            .unwrap();

        let call =
            |method, params| dispatch_core(&runtime, "test-plugin", dir.path(), method, params);
        let group = call("core.create_workspace_group", json!({"name": " 分组 " })).unwrap();
        let other = call("core.create_workspace_group", json!({"name": "另一个"})).unwrap();
        let group_id = group["id"].as_str().unwrap();
        let other_id = other["id"].as_str().unwrap();
        assert_eq!(group["name"], "分组");
        call(
            "core.rename_workspace_group",
            json!({"group_id": group_id, "name": "重命名"}),
        )
        .unwrap();
        call(
            "core.reorder_workspace_groups",
            json!({"group_ids": [other_id, group_id]}),
        )
        .unwrap();
        let groups = call("core.list_workspace_groups", json!({})).unwrap();
        assert_eq!(groups[0]["id"], other_id);
        assert_eq!(groups[1]["name"], "重命名");

        call(
            "core.move_workspace",
            json!({"workspace_id": second, "group_id": group_id}),
        )
        .unwrap();
        call(
            "core.move_workspace",
            json!({
                "workspace_id": third, "group_id": group_id, "before_workspace_id": second,
            }),
        )
        .unwrap();
        let rows = call("core.list_workspaces", json!({})).unwrap();
        assert_eq!(rows[1]["id"], third);
        assert_eq!(rows[2]["id"], second);
        assert_eq!(rows[1]["group_id"], group_id);
        assert_eq!(rows[1]["sort_order"], 0);
        let error = call(
            "core.reorder_workspaces",
            json!({
                "group_id": group_id, "workspace_ids": [second, second],
            }),
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_params");
        call(
            "core.reorder_workspaces",
            json!({
                "group_id": group_id, "workspace_ids": [second, third],
            }),
        )
        .unwrap();
        drop(runtime);

        let runtime = TetherRuntime::new(SqliteStore::open(&db).unwrap()).unwrap();
        assert_eq!(runtime.list_workspace_groups().unwrap()[0].id, other_id);
        let call =
            |method, params| dispatch_core(&runtime, "test-plugin", dir.path(), method, params);
        call("core.delete_workspace_group", json!({"group_id": group_id})).unwrap();
        let workspaces = runtime.list_workspaces().unwrap();
        assert_eq!(
            workspaces
                .iter()
                .map(|ws| (ws.id.as_str(), ws.group_id.as_deref(), ws.sort_order))
                .collect::<Vec<_>>(),
            [(first, None, 0), (second, None, 1), (third, None, 2)]
        );
        assert_eq!(
            runtime
                .get_session(&session.id)
                .unwrap()
                .unwrap()
                .workspace_id,
            second
        );
    }

    #[test]
    fn managed_sessions_use_the_authenticated_plugin_and_keep_all_as_default() {
        let dir = tempfile::tempdir().unwrap();
        let runtime =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let ws = runtime
            .add_workspace(dir.path(), AccessMode::ReadOnly)
            .unwrap();
        let call = |method, params| dispatch_core(&runtime, "owner", dir.path(), method, params);
        for managed in [false, true] {
            let created=call("core.create_session",json!({"workspace_id":ws.id,"runner_id":"agy","title":"test","owner_plugin":"spoof","managed":managed})).unwrap();
            assert_eq!(created["owner_plugin"], json!(managed.then_some("owner")));
        }
        for method in ["core.list_sessions", "core.list_session_changes"] {
            for (params, count) in [
                (Value::Null, 2),
                (json!({"scope":"main"}), 1),
                (json!({"owner_plugin":"owner"}), 1),
                (json!({"owner_plugin":"spoof"}), 0),
            ] {
                let result = call(method, params).unwrap();
                assert_eq!(
                    result
                        .as_array()
                        .or_else(|| result["changes"].as_array())
                        .unwrap()
                        .len(),
                    count
                );
            }
            assert_eq!(
                call(method, json!({"scope":"main","owner_plugin":"owner"}))
                    .unwrap_err()
                    .code,
                "invalid_params"
            );
        }
    }

    #[test]
    fn list_session_changes_supports_defaults_pagination_and_workspace_filter() {
        let dir = tempfile::tempdir().unwrap();
        let ws_a_dir = dir.path().join("ws-a");
        let ws_b_dir = dir.path().join("ws-b");
        std::fs::create_dir_all(&ws_a_dir).unwrap();
        std::fs::create_dir_all(&ws_b_dir).unwrap();

        let runtime =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let ws_a = runtime
            .add_workspace(&ws_a_dir, AccessMode::ReadOnly)
            .unwrap();
        let ws_b = runtime
            .add_workspace(&ws_b_dir, AccessMode::ReadOnly)
            .unwrap();

        let s1 = runtime
            .create_session(&ws_a.id, "agy", SessionOrigin::Local, "会话一", None, None)
            .unwrap();
        let s2 = runtime
            .create_session(
                &ws_b.id,
                "codex",
                SessionOrigin::Local,
                "会话二",
                None,
                None,
            )
            .unwrap();
        runtime.delete_session(&s1.id).unwrap();

        let first = dispatch_core(
            &runtime,
            "test-plugin",
            dir.path(),
            "core.list_session_changes",
            Value::Null,
        )
        .unwrap();
        assert_eq!(first["cursor"], 0);
        assert_eq!(first["has_more"], false);
        assert_eq!(first["changes"].as_array().unwrap().len(), 2);

        let filtered = dispatch_core(
            &runtime,
            "test-plugin",
            dir.path(),
            "core.list_session_changes",
            json!({ "cursor": 0, "limit": 1, "workspace_id": ws_b.id }),
        )
        .unwrap();
        let changes = filtered["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["session_id"], s2.id);
        assert_eq!(changes[0]["kind"], "created");
        assert_eq!(filtered["has_more"], false);

        let next_cursor = first["next_cursor"].as_u64().unwrap();
        let empty = dispatch_core(
            &runtime,
            "test-plugin",
            dir.path(),
            "core.list_session_changes",
            json!({ "cursor": next_cursor }),
        )
        .unwrap();
        assert!(empty["changes"].as_array().unwrap().is_empty());
    }
}
