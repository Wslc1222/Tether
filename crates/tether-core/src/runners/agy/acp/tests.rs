use super::*;
use std::io::BufRead;
use crate::{
    runners::{request, RpcInput},
    ImageAttachment, UserQuestionAnswer,
};

fn image_request(directory: &Path) -> RunnerRequest {
    let mut request = request();
    request.workspace_path = directory.into();
    let path = directory.join("截图.png");
    fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
    request.images.push(ImageAttachment {
        path,
        mime_type: "image/png".into(),
        name: None,
    });
    request
}

fn scripted_rpc(
    request: &RunnerRequest,
    script: &str,
) -> (
    Result<RunnerOutcome, RunnerError>,
    Vec<Value>,
    Vec<RunnerEvent>,
) {
    scripted_rpc_with_models(request, script, &ModelOptions::default())
}

fn scripted_rpc_with_models(
    request: &RunnerRequest,
    script: &str,
    models: &ModelOptions,
) -> (
    Result<RunnerOutcome, RunnerError>,
    Vec<Value>,
    Vec<RunnerEvent>,
) {
    let (send, output) = mpsc::channel();
    for line in script.lines().filter(|line| !line.is_empty()) {
        send.send(Ok(line.into())).unwrap();
    }
    drop(send);
    let mut input = Vec::new();
    let mut events = Vec::new();
    let result = run_rpc(
        &AcpSession::new(request, models),
        &mut input,
        output,
        &RunnerControl::default(),
        &commands::AcpCatalog::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    );
    let result = result.map(|outcome| match outcome {
        RpcOutcome::Finished(outcome) => outcome,
        RpcOutcome::Retry(id, _) => panic!("意外请求重启会话 {id}"),
    });
    let messages = input
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    (result, messages, events)
}

#[test]
fn acp_routes_space_prefixed_commands_and_keeps_leading_slashes_literal() {
    let catalog = commands::AcpCatalog::default();
    let dir = Path::new("/work");
    catalog.update(
        dir,
        "native",
        &json!({"availableCommands": [
            {"name": "plugin:check", "description": "Workspace command"},
            {"name": "bad/path", "description": "Not a command"}
        ]}),
    );
    let mut reported = BTreeMap::new();
    catalog.merge(dir, Some("native"), &mut reported);
    assert_eq!(reported.len(), 1);
    assert_eq!(reported["plugin:check"].description, "Workspace command");
    assert_eq!(
        prompt_text("请检查 /plugin:check --base main", &reported),
        "/plugin:check --base main\n请检查"
    );
    assert_eq!(prompt_text(" /compact", &reported), "/compact");
    assert_eq!(prompt_text("/plan", &reported), "\u{200b}/plan");
    for path in ["/Users", "/Users/example/file.txt", "src/main.rs"] {
        assert_eq!(prompt_text(path, &reported), path);
    }
}

#[test]
fn new_session_sends_native_image_and_streams_text_thoughts_and_tool_results() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = image_request(directory.path());
    request.permission_mode = PermissionMode::AutoExecute;
    let (outcome, messages, events) = scripted_rpc(
        &request,
        r#"
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"native-acp"}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}
{"jsonrpc":"2.0","id":3,"result":{}}
{"jsonrpc":"2.0","id":4,"result":{}}
{"jsonrpc":"2.0","id":5,"result":{}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"查看截图"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"已看到"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","kind":"edit","title":"更新 README","locations":[{"path":"/work/README.md"}]}}}
{"jsonrpc":"2.0","id":"approval","method":"session/request_permission","params":{"sessionId":"native-acp","options":[{"optionId":"reject-once"},{"optionId":"allow-once"},{"optionId":"allow-always"}]}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed","content":[{"type":"diff","path":"/work/info.txt"}]}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"tool_call","toolCallId":"tool-2","kind":"edit","title":"更新失败的目标","locations":[{"path":"/work/failed.txt"}]}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"tool_call_update","toolCallId":"tool-2","status":"failed"}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"native-acp","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"图片。"}}}}
{"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}
"#,
    );
    assert!(
        matches!(outcome.unwrap(), RunnerOutcome::Completed { summary, changed_files }
        if summary == "已看到图片。" && changed_files == ["/work/README.md", "/work/info.txt"])
    );
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(id),
        RunnerEvent::Activity,
        RunnerEvent::TurnDispatched,
        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text: thought }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: first }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name: edit, summary: title, ok: None , ..}),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name: edited, summary: done, ok: Some(true) , ..}),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { summary: failing, ok: None, .. }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { summary: failed, ok: Some(false), .. }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: second }),
        RunnerEvent::Activity,
    ] if id == "native-acp" && thought == "查看截图" && first == "已看到" && second == "图片。"
        && edit == "edit" && edit == edited && title == "更新 README" && title == done
        && failing == "更新失败的目标" && failed == failing));
    assert_eq!(
        messages,
        [
            json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{
                "protocolVersion":1, "clientCapabilities":{"elicitation":{"form":{}}},
                "clientInfo":{"name":"tether","version":env!("CARGO_PKG_VERSION")}
            }}),
            json!({"jsonrpc":"2.0", "id":2, "method":"session/new", "params":{
                "cwd":directory.path(), "mcpServers":[]
            }}),
            json!({"jsonrpc":"2.0", "id":3, "method":"session/set_mode", "params":{
                "sessionId":"native-acp", "modeId":"auto"
            }}),
            json!({"jsonrpc":"2.0", "id":4, "method":"session/set_config_option", "params":{
                "sessionId":"native-acp", "configId":"model", "value":"test-model"
            }}),
            json!({"jsonrpc":"2.0", "id":5, "method":"session/set_config_option", "params":{
                "sessionId":"native-acp", "configId":"thought_level", "value":"high"
            }}),
            json!({"jsonrpc":"2.0", "id":6, "method":"session/prompt", "params":{
                "sessionId":"native-acp", "prompt":[
                    {"type":"text", "text":request.prompt},
                    {"type":"image", "data":"iVBORw0KGgo=", "mimeType":"image/png"}
                ]
            }}),
            json!({"jsonrpc":"2.0","id":"approval","result":{"outcome":{
                "outcome":"selected","optionId":"allow-once"
            }}}),
        ]
    );
}

#[test]
fn text_session_handles_elicitation_answers_dismissal_and_cancellation() {
    let control = std::sync::Arc::new(RunnerControl::default());
    let worker_control = control.clone();
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let (events, received_events) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut request = request();
        request.model = None;
        request.thinking_level = None;
        run_rpc(
            &AcpSession::new(&request, &ModelOptions::default()),
            RpcInput::new(input),
            output,
            &worker_control,
            &commands::AcpCatalog::default(),
            &mut |event| {
                events.send(event).unwrap();
                Ok(())
            },
        )
    });
    let next_rpc = || outgoing.recv_timeout(Duration::from_secs(3)).unwrap();
    let next_event = || {
        received_events
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
    };
    let respond = |message: Value| incoming.send(Ok(message.to_string())).unwrap();
    assert_eq!(
        next_rpc()["params"]["clientCapabilities"],
        json!({"elicitation":{"form":{}}})
    );
    respond(json!({"id": 1, "result": {}}));
    assert_eq!(next_rpc()["method"], "session/new");
    respond(json!({"id": 2, "result": {"sessionId": "native-acp"}}));
    assert!(matches!(next_event(), RunnerEvent::ExternalSessionId(_)));
    assert_eq!(next_rpc()["params"]["modeId"], "plan");
    respond(json!({"id": 3, "result": {}}));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 6, "method": "session/prompt", "params": {
            "sessionId": "native-acp", "prompt": [{"type": "text", "text": request().prompt}]
        }})
    );
    assert!(matches!(next_event(), RunnerEvent::TurnDispatched));

    respond(json!({
        "id": 10, "method": "elicitation/create",
        "params": {"requestedSchema": {"properties": {"orphan_other": {"type": "string"}, "unsupported": {"type": "boolean"}}}}
    }));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 10, "result": {"action": "decline"}})
    );

    let ask = |id| {
        respond(json!({"id": id, "method": "elicitation/create", "params": {
            "message": "请确认发布参数",
            "requestedSchema": {"properties": {
                "q10": {"type": "string", "enum": ["自动", "手动"]},
                "note": {"type": "string", "description": "发布备注"},
                "q2_other": {"type": "string"},
                "q2": {"type": "array", "title": "发布目标", "items": {"anyOf": [
                    {"const": "us", "title": "美国"}, {"const": "cn"}
                ]}},
                "q1_other": {"type": "string"},
                "q1": {"type": "string", "title": "发布模式", "oneOf": [
                    {"const": "1", "title": "预览"}
                ]}
            }}
        }}));
        let RunnerEvent::QuestionRequested(request) = next_event() else {
            panic!("未收到 ACP 问答请求");
        };
        request
    };
    let first = ask(11);
    assert_eq!(first.message.as_deref(), Some("请确认发布参数"));
    assert_eq!(
        first
            .questions
            .iter()
            .map(|question| question.id.as_str())
            .collect::<Vec<_>>(),
        ["q1", "q2", "q10", "note"]
    );
    let [single, multi, enumeration, free_text] = first.questions.as_slice() else {
        panic!("问答题数错误");
    };
    assert!(!single.multi_select && single.allow_custom);
    assert_eq!(single.prompt, "发布模式");
    assert_eq!(
        single.options,
        [UserQuestionOption {
            value: "1".into(),
            label: "预览".into(),
            description: None,
        }]
    );
    assert!(multi.multi_select && multi.allow_custom);
    assert_eq!(
        multi
            .options
            .iter()
            .map(|option| (option.value.as_str(), option.label.as_str()))
            .collect::<Vec<_>>(),
        [("us", "美国"), ("cn", "cn")]
    );
    assert!(!enumeration.multi_select && !enumeration.allow_custom);
    assert_eq!(enumeration.prompt, "q10");
    assert_eq!(enumeration.options[0].value, "自动");
    assert!(free_text.allow_custom && free_text.options.is_empty());
    assert_eq!(free_text.prompt, "发布备注");

    respond(json!({"method": "session/update", "params": {"update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "等待确认"}
    }}}));
    assert!(matches!(
        next_event(), RunnerEvent::Progress(SessionEventKind::AssistantDelta { text }) if text == "等待确认"
    ));
    assert!(matches!(next_event(), RunnerEvent::Activity));
    let answers = [
        ("q1", vec!["1", "2"], Some(" 只发布预览 ")),
        ("q2", vec!["cn", "us"], None),
        ("q10", vec!["自动"], None),
        ("note", vec![], Some(" 备注 \n")),
    ]
    .map(|(id, selected, custom_text)| UserQuestionAnswer {
        id: id.into(),
        selected: selected.into_iter().map(str::to_owned).collect(),
        custom_text: custom_text.map(str::to_owned),
    });
    assert!(control.resolve_question(
        &first.question_id,
        UserQuestionResponse::Submitted(answers.into())
    ));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 11, "result": {"action": "accept", "content": {
            "q1": "1", "q1_other": "只发布预览", "q2": ["cn", "us"], "q2_other": "", "q10": "自动", "note": "备注"
        }}})
    );
    let expect_resolved = |id| {
        assert!(matches!(
            next_event(),
            RunnerEvent::QuestionResolved { question_id } if question_id == id
        ));
    };
    expect_resolved(first.question_id);

    let skipped = ask(12);
    assert!(control.resolve_question(&skipped.question_id, UserQuestionResponse::Dismissed));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 12, "result": {"action": "decline"}})
    );
    expect_resolved(skipped.question_id);

    let cancelled = ask(13);
    control.cancellation().cancel();
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 13, "result": {"action": "cancel"}})
    );
    expect_resolved(cancelled.question_id.clone());
    assert!(!control.resolve_question(&cancelled.question_id, UserQuestionResponse::Dismissed));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "native-acp"}})
    );
    respond(json!({"id": 6, "result": {"stopReason": "cancelled"}}));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RpcOutcome::Finished(RunnerOutcome::Cancelled)
    ));
}

#[test]
fn prompt_response_classifies_stop_reason_and_preserves_error_details() {
    let request = request();
    let prefix = r#"
{"id":1,"result":{}}
{"id":2,"result":{"sessionId":"native"}}
{"id":3,"result":{}}
{"id":4,"result":{}}
{"id":5,"result":{}}
"#;
    for (result, expected_error) in [
        (json!({"stopReason": "end_turn"}), None),
        (json!({}), None),
        (json!({"stopReason": ""}), None),
        (json!({"stopReason": "cancelled"}), None),
        (
            json!({"stopReason": "refusal", "error": {"message": "请求遭拒"}, "reason": "命中内容策略"}),
            Some("Antigravity ACP 安全策略拒绝（stopReason: refusal）；请求遭拒；命中内容策略"),
        ),
        (
            json!({"stopReason": "max_tokens", "message": "已达到输出上限"}),
            Some("Antigravity ACP 非正常结束（stopReason: max_tokens）；已达到输出上限"),
        ),
    ] {
        let response = json!({"id": 6, "result": result});
        let (outcome, messages, _) = scripted_rpc(&request, &format!("{prefix}{response}"));
        assert_eq!(messages.last().unwrap()["method"], "session/prompt");
        match expected_error {
            Some(expected) => {
                assert!(
                    matches!(outcome, Err(RunnerError::Runtime(message)) if message == expected)
                );
            }
            None if result["stopReason"] == "cancelled" => {
                assert!(
                    matches!(outcome, Ok(RunnerOutcome::Cancelled)),
                    "{outcome:?}"
                );
            }
            None => {
                assert!(
                    matches!(outcome, Ok(RunnerOutcome::Completed { .. })),
                    "{outcome:?}"
                );
            }
        }
    }
}

#[test]
fn reports_effective_options_from_new_resume_and_model_selection() {
    let mut request = request();
    request.model = None;
    request.thinking_level = None;
    let prefix = r#"{"id":1,"result":{}}"#;
    let suffix = r#"{"id":6,"result":{"stopReason":"end_turn"}}"#;
    for (session_id, response, method, effort) in [
        (
            None,
            r#"{"id":2,"result":{"sessionId":"native","configOptions":[{"id":"model","currentValue":"active-model"},{"id":"thought_level","currentValue":"xhigh"}],"models":{"currentModelId":"other"}}}"#,
            "session/new",
            "xhigh",
        ),
        (
            Some("native".into()),
            r#"{"id":2,"result":{"models":{"currentModelId":"active-model-high"}}}"#,
            "session/resume",
            "high",
        ),
    ] {
        request.external_session_id = session_id;
        let script = format!("{prefix}\n{response}\n{{\"id\":3,\"result\":{{}}}}\n{suffix}");
        let (outcome, messages, events) = scripted_rpc(&request, &script);
        assert!(matches!(outcome.unwrap(), RunnerOutcome::Completed { .. }));
        assert_eq!(messages[1]["method"], method);
        assert!(matches!(&events[..], [
            RunnerEvent::ExternalSessionId(id),
            RunnerEvent::ResolvedOptions {model: Some(model), thinking_level: Some(level), ..},
            RunnerEvent::TurnDispatched,
        ] if id == "native" && model == "active-model" && level == effort));
    }

    request.model = Some("new-model".into());
    let script = format!(
        "{prefix}\n{}\n{suffix}",
        r#"{"id":2,"result":{"models":{"currentModelId":"active-model-high"}}}
{"id":3,"result":{}}
{"id":4,"result":{"configOptions":[{"id":"model","currentValue":"new-model"},{"id":"thought_level","currentValue":"low"}]}}"#
    );
    let (outcome, _, events) = scripted_rpc(&request, &script);
    assert!(matches!(outcome.unwrap(), RunnerOutcome::Completed { .. }));
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(_),
        RunnerEvent::ResolvedOptions {model: Some(model), thinking_level: Some(level), ..},
        RunnerEvent::TurnDispatched,
    ] if model == "new-model" && level == "low"));
}

#[test]
fn resumes_with_the_discovered_default_instead_of_the_previous_override() {
    let mut request = request();
    request.external_session_id = Some("native".into());
    request.permission_mode = PermissionMode::CliDefault;
    let models = super::super::model_options(
        &["test-model-medium".into(), "test-model-high".into()],
        None,
    );
    request.thinking_level = None;
    let script = r#"
{"id":1,"result":{}}
{"id":2,"result":{"configOptions":[{"id":"model","currentValue":"test-model"},{"id":"thought_level","currentValue":"high"}]}}
{"id":5,"result":{}}
{"id":6,"result":{"stopReason":"end_turn"}}
"#;
    let (outcome, messages, events) = scripted_rpc_with_models(&request, script, &models);
    assert!(matches!(outcome.unwrap(), RunnerOutcome::Completed { .. }));
    assert_eq!(messages[1]["method"], "session/resume");
    assert_eq!(messages[2]["method"], "session/set_config_option");
    assert_eq!(
        messages[2]["params"],
        json!({"sessionId":"native", "configId":"thought_level", "value":"medium"})
    );
    assert_eq!(messages[3]["method"], "session/prompt");
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(_),
        RunnerEvent::ResolvedOptions { thinking_level: None, .. },
        RunnerEvent::ResolvedOptions { thinking_level: Some(level), .. },
        RunnerEvent::TurnDispatched,
    ] if level == "medium"));
}

#[test]
fn falls_back_to_legacy_model_and_preserves_effort_only_for_base_ids() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = image_request(directory.path());
    request.external_session_id = Some("existing".into());
    request.thinking_level = Some("low".into());
    let prefix = r#"
{"id":1,"result":{}}
{"id":2,"result":{}}
{"id":3,"result":{}}
"#;
    for (model, error, thought_response) in [
        (
            "gemini-3.8-flash-high",
            r#"{"id":4,"error":{"code":-32603,"message":"Invalid model"}}"#,
            None,
        ),
        (
            "gemini-3.8-flash",
            r#"{"id":4,"error":{"code":-32601,"message":"Method not found"}}"#,
            Some(r#"{"id":5,"error":{"code":-32602,"message":"thought_level is not supported"}}"#),
        ),
    ] {
        request.model = Some(model.into());
        let script = format!(
            "{prefix}{error}\n{}\n{}\n{}",
            r#"{"id":7,"result":{}}"#,
            thought_response.unwrap_or_default(),
            r#"{"id":6,"result":{"stopReason":"end_turn"}}"#,
        );
        let (result, messages, _) = scripted_rpc(&request, &script);
        assert!(matches!(result.unwrap(), RunnerOutcome::Completed { .. }));
        assert_eq!(messages[1]["method"], "session/resume");
        assert_eq!(
            messages[3],
            json!({
                "jsonrpc":"2.0", "id":4, "method":"session/set_config_option",
                "params":{"sessionId":"existing", "configId":"model", "value":model}
            })
        );
        assert_eq!(
            messages[4],
            json!({
                "jsonrpc":"2.0", "id":7, "method":"session/set_model",
                "params":{"sessionId":"existing", "modelId":model}
            })
        );
        if thought_response.is_some() {
            assert_eq!(
                messages[5],
                json!({
                    "jsonrpc":"2.0", "id":5, "method":"session/set_config_option",
                    "params":{"sessionId":"existing", "configId":"thought_level", "value":"low"}
                })
            );
        }
        assert_eq!(messages.last().unwrap()["method"], "session/prompt");
        assert_eq!(messages.len(), 6 + usize::from(thought_response.is_some()));
    }

    let script = format!(
        "{prefix}{}",
        r#"{"id":4,"error":{"code":-32603,"message":"连接中断"}}"#
    );
    let (result, messages, _) = scripted_rpc(&request, &script);
    assert!(matches!(result, Err(RunnerError::Runtime(message)) if message.contains("连接中断")));
    assert_eq!(messages.len(), 4);
}

#[test]
fn resumes_existing_session_with_an_image_only_prompt_and_read_only_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = image_request(directory.path());
    request.external_session_id = Some("existing".into());
    request.prompt = " \n ".into();
    request.model = None;
    request.thinking_level = None;
    let script = r#"
{"id":1,"result":{}}
{"id":2,"result":{}}
{"id":3,"result":{}}
{"id":7,"method":"session/request_permission","params":{"options":[{"optionId":"allow-once"},{"optionId":"deny-once"}]}}
{"id":8,"method":"session/request_permission","params":{"options":[{"optionId":"allow-always"}]}}
"#;
    let (result, messages, events) = scripted_rpc(
        &request,
        &format!(
            "{script}{}",
            r#"{"id":6,"result":{"stopReason":"cancelled"}}"#
        ),
    );
    assert!(matches!(result.unwrap(), RunnerOutcome::Cancelled));
    assert!(
        matches!(&events[..], [RunnerEvent::ExternalSessionId(id), RunnerEvent::TurnDispatched] if id == "existing")
    );
    assert_eq!(messages[1]["method"], "session/resume");
    assert_eq!(
        messages[1]["params"],
        json!({
            "cwd":directory.path(),"sessionId":"existing","mcpServers":[]
        })
    );
    assert_eq!(messages[2]["params"]["modeId"], "plan");
    assert_eq!(
        messages[3]["params"]["prompt"],
        json!([
            {"type":"image","data":"iVBORw0KGgo=","mimeType":"image/png"}
        ])
    );
    assert_eq!(
        messages[4]["result"],
        json!({"outcome":{"outcome":"selected","optionId":"deny-once"}})
    );
    assert_eq!(
        messages[5]["result"],
        json!({"outcome":{"outcome":"cancelled"}})
    );

    let (result, _, _) = scripted_rpc(
        &request,
        &format!(
            "{script}{}",
            r#"{"id":6,"error":{"code":-32603,"message":"模型离线"}}"#
        ),
    );
    assert!(matches!(result, Err(RunnerError::Runtime(message)) if message.contains("模型离线")));
}

#[cfg(unix)]
#[test]
fn launches_with_sandbox_only_in_read_only_mode() {
    use crate::runners::executable;

    let directory = tempfile::tempdir().unwrap();
    let binary = executable(
        directory.path(),
        "agy-acp-test",
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > launch-args.txt
read -r initialize
printf '%s\n' '{"id":1,"result":{}}'
read -r session
printf '%s\n' '{"id":2,"result":{"sessionId":"native-acp"}}'
read -r next
case "$next" in
    *'"method":"session/set_mode"'*) printf '%s\n' '{"id":3,"result":{}}'; read -r prompt ;;
    *'"method":"session/prompt"'*) ;;
    *) exit 1 ;;
esac
printf '%s' "$next" > first-after-session.json
printf '%s\n' '{"id":6,"result":{"stopReason":"end_turn"}}'
"#,
    );
    let mut request = request();
    request.workspace_path = directory.path().into();
    request.model = None;
    request.thinking_level = None;
    for (mode, expected_args, method, mode_id) in [
        (
            PermissionMode::ReadOnly,
            "acp\n--stdio\n--sandbox\n",
            "session/set_mode",
            Some("plan"),
        ),
        (
            PermissionMode::AutoExecute,
            "acp\n--stdio\n",
            "session/set_mode",
            Some("auto"),
        ),
        (
            PermissionMode::FullAccess,
            "acp\n--stdio\n",
            "session/set_mode",
            Some("auto"),
        ),
        (
            PermissionMode::CliDefault,
            "acp\n--stdio\n",
            "session/prompt",
            None,
        ),
    ] {
        request.permission_mode = mode;
        let outcome = run_with_control(
            &binary,
            &request,
            &ModelOptions::default(),
            &commands::AcpCatalog::default(),
            &RunnerControl::default(),
            &mut |_| Ok(()),
        )
        .unwrap();
        assert!(matches!(outcome, RunnerOutcome::Completed { .. }));
        let args = fs::read_to_string(directory.path().join("launch-args.txt")).unwrap();
        assert_eq!(args, expected_args, "{mode:?}");
        let rpc: Value = serde_json::from_slice(
            &fs::read(directory.path().join("first-after-session.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rpc["method"], method);
        assert_eq!(rpc["params"]["modeId"].as_str(), mode_id);
    }
}

#[test]
fn full_access_automatically_selects_the_allow_option() {
    let mut request = request();
    request.model = None;
    request.thinking_level = None;
    request.permission_mode = PermissionMode::FullAccess;
    let (outcome, messages, _) = scripted_rpc(
        &request,
        r#"
{"id":1,"result":{}}
{"id":2,"result":{"sessionId":"native-acp"}}
{"id":3,"result":{}}
{"id":"permission","method":"session/request_permission","params":{"sessionId":"native-acp","options":[{"optionId":"reject-once"},{"optionId":"allow-once"}]}}
{"id":6,"result":{"stopReason":"end_turn"}}
"#,
    );
    assert!(matches!(outcome.unwrap(), RunnerOutcome::Completed { .. }));
    assert_eq!(
        messages.last().unwrap(),
        &json!({"jsonrpc":"2.0","id":"permission","result":{"outcome":{
            "outcome":"selected","optionId":"allow-once"
        }}})
    );
}

#[cfg(unix)]
#[test]
fn sends_cancel_notification_and_marks_end_without_a_prompt_response() {
    use crate::runners::executable;

    let directory = tempfile::tempdir().unwrap();
    let mut request = image_request(directory.path());
    request.model = None;
    request.thinking_level = None;
    let binary = executable(
        directory.path(),
        "agy-acp-test",
        r#"#!/bin/sh
set -eu
read -r initialize
printf '%s\n' '{"id":1,"result":{}}'
read -r session
printf '%s\n' '{"id":2,"result":{"sessionId":"native-acp"}}'
read -r mode
printf '%s\n' '{"id":3,"result":{}}'
read -r prompt
printf '%s\n' '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_thought_chunk","content":{"text":"准备发送"}}}}'
read -r cancel
case "$cancel" in
    *'"method":"session/cancel"'*'"sessionId":"native-acp"'*) printf '%s' "$cancel" > cancellation.json ;;
    *) exit 2 ;;
esac
"#,
    );
    let control = RunnerControl::default();
    let result = run_with_control(
        &binary,
        &request,
        &ModelOptions::default(),
        &commands::AcpCatalog::default(),
        &control,
        &mut |event| {
            if matches!(
                event,
                RunnerEvent::Progress(SessionEventKind::ThoughtDelta { .. })
            ) {
                control.cancellation().cancel();
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(matches!(result, RunnerOutcome::Cancelled));
    assert!(control.turn_ended_at.get().is_some());
    let notification: Value =
        serde_json::from_slice(&fs::read(directory.path().join("cancellation.json")).unwrap())
            .unwrap();
    assert_eq!(
        notification,
        json!({
            "jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"native-acp"}
        })
    );
}

#[test]
fn cli_default_preserves_the_session_mode_and_waits_for_permission_choices() {
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    let control = std::sync::Arc::new(RunnerControl::default());
    let worker_control = control.clone();
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let (events, received) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        run_rpc(
            &AcpSession::new(&request, &ModelOptions::default()),
            RpcInput::new(input),
            output,
            &worker_control,
            &commands::AcpCatalog::default(),
            &mut |event| {
                events.send(event).unwrap();
                Ok(())
            },
        )
    });
    let next_rpc = || outgoing.recv_timeout(Duration::from_secs(3)).unwrap();
    let next_event = || received.recv_timeout(Duration::from_secs(3)).unwrap();
    let respond = |message: Value| incoming.send(Ok(message.to_string())).unwrap();
    assert_eq!(next_rpc()["method"], "initialize");
    respond(json!({"id": 1, "result": {}}));
    assert_eq!(next_rpc()["method"], "session/new");
    respond(json!({"id": 2, "result": {"sessionId": "native-acp"}}));
    assert!(matches!(next_event(), RunnerEvent::ExternalSessionId(_)));
    assert_eq!(next_rpc()["params"]["configId"], "model");
    respond(json!({"id": 4, "result": {}}));
    assert_eq!(next_rpc()["params"]["configId"], "thought_level");
    respond(json!({"id": 5, "result": {}}));
    assert_eq!(next_rpc()["method"], "session/prompt");
    assert!(matches!(next_event(), RunnerEvent::TurnDispatched));

    let ask = |id| {
        respond(
            json!({"id": id, "method": "session/request_permission", "params": {
                "toolCall": {"title": "修改文件", "locations": [{"path": "/work/readme"}]},
                "options": [
                    {"optionId": "choice-39", "kind": "allow_once", "name": "Allow once"},
                    {"optionId": "choice-40", "kind": "reject_once", "name": "Deny"}
                ]
            }}),
        );
        let RunnerEvent::ApprovalRequested(approval) = next_event() else {
            panic!("未收到 ACP 审批");
        };
        assert_eq!(approval.title, "修改文件");
        assert_eq!(approval.detail.as_deref(), Some("/work/readme"));
        assert!(approval.options[0].allow);
        assert!(!approval.options[1].allow);
        assert!(matches!(
            outgoing.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        approval.approval_id
    };
    let first = ask(21);
    assert!(control.resolve_approval(&first, ApprovalDecision::Selected("choice-39".into())));
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 21, "result": {
            "outcome": {"outcome": "selected", "optionId": "choice-39"}
        }})
    );
    assert!(
        matches!(next_event(), RunnerEvent::ApprovalResolved { approval_id } if approval_id == first)
    );

    let second = ask(22);
    control.cancellation().cancel();
    assert_eq!(
        next_rpc(),
        json!({"jsonrpc": "2.0", "id": 22, "result": {
            "outcome": {"outcome": "cancelled"}
        }})
    );
    assert!(
        matches!(next_event(), RunnerEvent::ApprovalResolved { approval_id } if approval_id == second)
    );
    assert_eq!(next_rpc()["method"], "session/cancel");
    respond(json!({"id": 6, "result": {"stopReason": "cancelled"}}));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RpcOutcome::Finished(RunnerOutcome::Cancelled)
    ));
}

#[test]
fn uses_live_context_and_accumulates_only_reported_prompt_usage() {
    let previous = SessionUsage {
        last_turn: Some(TokenBreakdown {
            input_tokens: Some(100),
            total_tokens: Some(105),
            ..Default::default()
        }),
        session_total: Some(TokenBreakdown {
            input_tokens: Some(100),
            total_tokens: Some(105),
            ..Default::default()
        }),
        ..Default::default()
    };
    let control = RunnerControl::with_previous_usage(Some(previous));
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    request.model = None;
    request.thinking_level = None;
    let (send, output) = mpsc::channel();
    for line in [
        r#"{"id":1,"result":{}}"#,
        r#"{"id":2,"result":{"sessionId":"agy-session"}}"#,
        r#"{"method":"session/update","params":{"sessionId":"agy-session","update":{"sessionUpdate":"usage_update","used":344,"size":131072}}}"#,
        r#"{"id":6,"result":{"stopReason":"end_turn","usage":{"inputTokens":40,"cachedReadTokens":80,"outputTokens":8,"totalTokens":128}}}"#,
    ] {
        send.send(Ok(line.into())).unwrap();
    }
    drop(send);
    let mut updates = Vec::new();
    run_rpc(
        &AcpSession::new(&request, &ModelOptions::default()),
        Vec::new(),
        output,
        &control,
        &commands::AcpCatalog::default(),
        &mut |event| {
            if let RunnerEvent::UsageUpdated(usage) = event {
                updates.push(usage);
            }
            Ok(())
        },
    )
    .unwrap();
    let [live, completed] = &updates[..] else {
        panic!("应上报上下文和本轮用量");
    };
    assert!(control.turn_ended_at.get().is_some());
    assert_eq!(
        live.context,
        Some(ContextUsage {
            used_tokens: 344,
            window_tokens: Some(131072)
        })
    );
    assert_eq!(live.context, completed.context);
    assert!(live.last_turn.is_none());
    let last = completed.last_turn.as_ref().unwrap();
    assert_eq!(last.input_tokens, Some(120));
    assert_eq!(last.cached_input_tokens, Some(80));
    assert_eq!(last.reasoning_tokens, None);
    let total = completed.session_total.as_ref().unwrap();
    assert_eq!(total.cached_input_tokens, None);
    assert_eq!(total.input_tokens, Some(220));
    assert_eq!(total.total_tokens, Some(233));
}

#[test]
fn normalizes_agy_input_tokens_for_both_split_and_inclusive_reports() {
    // 实测 agy 口径：inputTokens 不含 cachedReadTokens（即使 cached <= input，低命中率也需还原总输入）。
    assert_eq!(
        normalize_input_tokens(Some(60_000), Some(40_000), None, Some(5_000), Some(105_000)),
        Some(100_000)
    );
    assert_eq!(
        normalize_input_tokens(
            Some(216_892),
            Some(2_360_262),
            None,
            Some(28_383),
            Some(2_605_537)
        ),
        Some(2_577_154)
    );
    assert_eq!(
        normalize_input_tokens(
            Some(20_000),
            Some(50_000),
            Some(10_000),
            Some(5_000),
            Some(85_000)
        ),
        Some(80_000)
    );
    // 若上游改为 inputTokens 已包含 cachedReadTokens，不应重复叠加。
    assert_eq!(
        normalize_input_tokens(Some(120), Some(80), None, Some(8), Some(128)),
        Some(120)
    );
    assert_eq!(
        normalize_input_tokens(Some(120), Some(0), None, Some(8), Some(128)),
        Some(120)
    );
}

#[cfg(unix)]
#[test]
fn missing_model_list_restarts_once_and_resumes_before_dispatch() {
    for scenario in ["success", "missing", "legacy", "cancel"] {
        let directory = tempfile::tempdir().unwrap();
        let binary = crate::runners::executable(
            directory.path(),
            "agy-recover",
            r#"#!/bin/sh
set -eu
receive() {
    read -r rpc || return 1
    printf '%s\n' "$rpc" >> requests
}
receive
printf '%s\n' '{"id":1,"result":{}}'
receive
if [ ! -f closed ] || [ "$SCENARIO" = missing ]; then
    printf '%s\n' '{"id":2,"result":{"sessionId":"native","models":{"currentModelId":"other-low","availableModels":[]},"configOptions":[{"id":"model","options":[]}]}}'
    receive
    if [ "$SCENARIO" = legacy ]; then
        printf '%s\n' '{"id":4,"error":{"code":-32601,"message":"Method not found"}}'
        receive
        printf '%s\n' '{"id":7,"error":{"code":-32602,"message":"Unknown model ID: test-model"}}'
    else
        printf '%s\n' '{"id":4,"error":{"code":-32602,"message":"Unknown model ID: test-model"}}'
    fi
    # 等待宿主关闭 stdin 后才允许恢复。
    while receive; do :; done
    touch closed
elif [ "$SCENARIO" = legacy ]; then
    printf '%s\n' '{"id":2,"error":{"code":-32603,"message":"Resume failed"}}'
else
    printf '%s\n' '{"id":2,"result":{"models":{"currentModelId":"test-model-high","availableModels":[{"modelId":"test-model-high"}]}}}'
    receive
    printf '%s\n' '{"id":6,"result":{"stopReason":"end_turn","usage":{"inputTokens":10}}}'
fi
"#,
        );
        let mut request = request();
        request.workspace_path = directory.path().into();
        request.permission_mode = PermissionMode::CliDefault;
        request.env.insert("SCENARIO".into(), scenario.into());
        if scenario == "missing" {
            request.external_session_id = Some("native".into());
        }
        let control = RunnerControl::default();
        let mut events = Vec::new();
        let result = run_with_control(
            &binary,
            &request,
            &ModelOptions::default(),
            &commands::AcpCatalog::default(),
            &control,
            &mut |event| {
                if scenario == "cancel" && matches!(event, RunnerEvent::ResolvedOptions { .. }) {
                    control.cancellation().cancel();
                }
                events.push(event);
                Ok(())
            },
        );
        let requests: Vec<Value> = fs::read_to_string(directory.path().join("requests"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(requests.len(), 6, "{scenario}: {requests:?}");
        assert_eq!(
            requests[1]["method"],
            if scenario == "missing" {
                "session/resume"
            } else {
                "session/new"
            }
        );
        assert_eq!(requests[2]["params"]["configId"], "model");
        let restart = if scenario == "legacy" { 4 } else { 3 };
        assert_eq!(requests[restart]["method"], "initialize");
        assert_eq!(requests[restart + 1]["method"], "session/resume");
        assert_eq!(requests[restart + 1]["params"]["sessionId"], "native");
        assert!(matches!(&events[0], RunnerEvent::ExternalSessionId(id) if id == "native"));
        assert!(control.turn_ended_at.get().is_some());
        match scenario {
            "success" => {
                assert!(matches!(result.unwrap(), RunnerOutcome::Completed { .. }));
                assert_eq!(requests[5]["method"], "session/prompt");
                assert!(matches!(&events[1..], [
                    RunnerEvent::ResolvedOptions { model: Some(model), thinking_level: Some(level), .. },
                    RunnerEvent::TurnDispatched,
                    RunnerEvent::UsageUpdated(usage)
                ] if model == "test-model" && level == "high" && usage.model.as_ref() == Some(model)));
            }
            "legacy" => {
                assert_eq!(requests[3]["method"], "session/set_model");
                assert!(matches!(result, Err(RunnerError::Runtime(message)) if
                    message.contains("Method not found") && message.contains("Unknown model ID") && message.contains("Resume failed")));
            }
            "missing" => {
                assert!(
                    matches!(result, Err(RunnerError::Runtime(message)) if message ==
                    "Antigravity 未能获取可用模型列表，暂时无法选择 test-model。请稍后重试。")
                );
                assert_eq!(requests[5]["params"]["configId"], "model");
                assert_eq!(events.len(), 1);
            }
            _ => {
                assert!(matches!(result.unwrap(), RunnerOutcome::Cancelled));
                assert_eq!(requests[5]["method"], "session/cancel");
                assert!(matches!(
                    &events[1..],
                    [RunnerEvent::ResolvedOptions { .. }]
                ));
            }
        }
    }
}

#[test]
fn model_errors_with_a_catalog_or_after_dispatch_never_restart() {
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    request.external_session_id = Some("native".into());
    for catalog in [
        json!({"models":{"availableModels":[{"modelId":"other-high"}]}}),
        json!({"configOptions":[{"id":"model","options":[{"value":"other"}]}]}),
        json!({"configOptions":[{"id":"model","options":[{"group":"group","options":[{"value":"other"}]}]}]}),
    ] {
        let script = format!(
            "{}\n{}\n{}",
            json!({"id":1,"result":{}}),
            json!({"id":2,"result":catalog}),
            json!({"id":4,"error":{"code":-32602,"message":"Unknown model ID: test-model"}})
        );
        let (result, messages, _) = scripted_rpc(&request, &script);
        assert!(
            matches!(result, Err(RunnerError::Runtime(message)) if message == "Antigravity ACP: Unknown model ID: test-model")
        );
        assert_eq!(messages.len(), 3);
    }
    let (result, messages, _) = scripted_rpc(
        &request,
        r#"
{"id":1,"result":{}}
{"id":2,"result":{}}
{"id":4,"result":{"configOptions":[{"id":"model","currentValue":"test-model"},{"id":"thought_level","currentValue":"high"}]}}
{"id":6,"error":{"code":-32602,"message":"Unknown model ID: test-model"}}
"#,
    );
    assert!(
        matches!(result, Err(RunnerError::Runtime(message)) if message == "Antigravity ACP: Unknown model ID: test-model")
    );
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[3]["method"], "session/prompt");
}

#[test]
fn legacy_fallback_preserves_both_errors_and_rejects_unrelated_invalid_params() {
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    let prefix = r#"
{"id":1,"result":{}}
{"id":2,"result":{"sessionId":"native"}}
"#;
    let (result, messages, _) = scripted_rpc(
        &request,
        &format!(
            r#"{prefix}
{{"id":4,"error":{{"code":-32602,"message":"Unknown config option: model"}}}}
{{"id":7,"error":{{"code":-32603,"message":"Model disabled"}}}}
"#
        ),
    );
    assert_eq!(messages[3]["method"], "session/set_model");
    assert!(
        matches!(result, Err(RunnerError::Runtime(message)) if message.contains("Unknown config option: model") && message.contains("Model disabled"))
    );
    for error in [
        "Invalid model",
        "Unknown session",
        "session/set_config_option: Unknown session",
        "Invalid params",
        "Model not found",
    ] {
        let (result, messages, _) = scripted_rpc(
            &request,
            &format!(
                "{prefix}{}",
                json!({"id":4,"error":{"code":-32602,"message":error}})
            ),
        );
        assert_eq!(messages.len(), 3);
        assert!(matches!(result, Err(RunnerError::Runtime(message)) if message.contains(error)));
    }
}

#[test]
fn acp_partial_updates_emit_complete_safe_snapshots_and_plans() {
    let mut turn = Turn::default();
    let mut events = vec![];
    for update in [
        json!({"sessionUpdate":"tool_call","toolCallId":"a","title":"写入","kind":"edit","locations":[{"path":"x","line":8}],"rawInput":{"password":"secret"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"in_progress","content":[{"type":"content","content":{"type":"text","text":"检查"}},{"type":"diff","path":"x","oldText":"旧","newText":"新"},{"type":"terminal","terminalId":"t","command":"test","output":"通过","exitCode":0}]}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"in_progress"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"pending"}),
        json!({"sessionUpdate":"plan","entries":[{"content":"交付","status":"in_progress","priority":"high"}]}),
        json!({"sessionUpdate":"tool_call","toolCallId":"b","kind":"future"}),
    ] {
        turn.update(&update, &mut |event| {
            if let RunnerEvent::Progress(kind) = event {
                events.push(serde_json::to_value(kind).unwrap());
            }
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(events.len(), 5);
    let done = &events[2];
    assert_eq!(done["ok"], true);
    assert_eq!(done["locations"][0]["line"], 8);
    assert_eq!(done["content"][0]["text"], "检查");
    assert_eq!(done["content"][1]["new_text"], "新");
    assert_eq!(done["content"][2]["output"], "通过");
    assert_eq!(events[3]["entries"][0]["priority"], "high");
    assert_eq!(events[4]["kind"], "other");
    assert!(!json!(events).to_string().contains("secret"));
}

#[test]
fn activity_survives_raw_output_and_exhausted_tool_budget() {
    let mut turn = Turn::default();
    let mut update = |frame: Value| {
        let mut events = vec![];
        turn.update(&frame, &mut |event| {
            events.push(event);
            Ok(())
        })
        .unwrap();
        events
    };
    update(json!({"sessionUpdate":"tool_call","toolCallId":"build","title":"构建"}));
    for frame in [
        json!({"sessionUpdate":"tool_call_update","toolCallId":"build","rawOutput":{"delta":"进度"}}),
        json!({"sessionUpdate":"available_commands_update","availableCommands":[]}),
    ] {
        assert!(matches!(update(frame).as_slice(), [RunnerEvent::Activity]));
    }
    for i in 0..20 {
        let events = update(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"build",
            "content":[{"type":"content","content":{"type":"text","text":format!("{i}{}","a".repeat(65536))}}]}),
        );
        if i == 0 {
            assert!(matches!(
                &events[..],
                [RunnerEvent::Progress(_), RunnerEvent::Activity]
            ));
        } else if i >= 17 {
            assert!(matches!(&events[..], [RunnerEvent::Activity]));
        }
    }
    assert!(matches!(
        update(json!({"sessionUpdate":"usage_update","used":10,"size":100})).as_slice(),
        [RunnerEvent::UsageUpdated(_), RunnerEvent::Activity]
    ));
}
