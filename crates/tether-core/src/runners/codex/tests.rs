use super::{
    super::{request, RpcInput},
    *,
};
use crate::UserQuestionAnswer;

// 既有协议用例从 initialize 开始，连接器探测由下方独立子进程用例覆盖。
fn run_rpc(
    request: &RunnerRequest,
    mut input: impl Write,
    output: mpsc::Receiver<io::Result<String>>,
    control: &RunnerControl,
    emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
) -> Result<RunnerOutcome, RunnerError> {
    handshake(
        &mut input,
        &output,
        control.cancellation(),
        Instant::now() + PROBE_TIMEOUT,
    )?;
    super::run_rpc(request, &BTreeSet::new(), input, output, control, emit)
}

fn output_from(lines: &str) -> mpsc::Receiver<io::Result<String>> {
    let (send, output) = mpsc::channel();
    for line in lines.lines() {
        send.send(Ok(line.into())).unwrap();
    }
    output
}

#[test]
fn slash_commands_route_through_the_app_server_and_literal_slashes_stay_text() {
    let start = r#"{"id":"initialize","result":{}}
{"id":"thread","result":{"thread":{"id":"native"}}}"#;
    let completed = r#"{"method":"turn/completed","params":{"threadId":"native","turn":{"id":"turn","status":"completed"}}}"#;
    let cases = [
        (
            " /compact",
            format!("{start}\n{{\"id\":\"compact\",\"result\":{{}}}}\n{completed}"),
            "thread/compact/start",
            json!({"threadId": "native"}),
        ),
        (
            "帮忙 /review 检查边界",
            format!("{start}\n{{\"id\":\"turn\",\"result\":{{\"turn\":{{\"id\":\"turn\"}}}}}}\n{completed}"),
            "review/start",
            json!({"threadId": "native", "delivery": "inline", "target": {"type": "custom", "instructions": "帮忙 检查边界"}}),
        ),
        (
            " /undo",
            format!("{start}\n{{\"id\":\"undo_turns\",\"result\":{{\"data\":[{{\"id\":\"last\"}}]}}}}\n{{\"id\":\"undo\",\"result\":{{\"thread\":{{\"id\":\"native\"}}}}}}"),
            "thread/revert",
            json!({"threadId": "native", "beforeTurnId": "last"}),
        ),
        (
            " /fork earlier",
            start.into(),
            "thread/fork",
            json!({"threadId": "native", "lastTurnId": "earlier"}),
        ),
    ];
    let mut request = request();
    request.external_session_id = Some("native".into());
    let mut run = |prompt: &str, output: &str| {
        request.prompt = prompt.into();
        let mut messages = Vec::new();
        let result = run_rpc(
            &request,
            &mut messages,
            output_from(output),
            &RunnerControl::default(),
            &mut |_| Ok(()),
        );
        assert!(matches!(result.unwrap(), RunnerOutcome::Completed { .. }));
        messages
            .lines()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
            .collect::<Vec<_>>()
    };
    for (prompt, output, method, params) in cases {
        let messages = run(prompt, &output);
        let message = messages
            .iter()
            .find(|value| value["method"] == method)
            .unwrap();
        for (key, val) in params.as_object().unwrap() {
            assert_eq!(&message["params"][key], val);
        }
        assert!(messages.iter().all(|value| value["method"] != "turn/start"));
    }
    for literal in ["/compact", "/Users/example/file.txt", "src/main.rs"] {
        let messages = run(literal, &format!("{start}\n{completed}"));
        assert_eq!(messages[3]["method"], "turn/start");
        assert_eq!(messages[3]["params"]["input"][0]["text"], literal);
    }
}

#[test]
fn skill_discovery_produces_native_skill_input_with_prompt_context() {
    let mut request = request();
    request.prompt = "请帮我 /code-review --base main".into();
    let output = r#"{"id":"initialize","result":{}}
{"id":"thread","result":{"thread":{"id":"native"}}}
{"id":"skills","result":{"data":[{"skills":[{"name":"code-review","description":"审查改动","scope":"repo","enabled":true,"path":"/work/.agents/skills/code-review/SKILL.md"}]}]}}
{"method":"turn/completed","params":{"threadId":"native","turn":{"id":"turn","status":"completed"}}}"#;
    let mut messages = Vec::new();
    let mut events = Vec::new();
    run_rpc(
        &request,
        &mut messages,
        output_from(output),
        &RunnerControl::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    let messages: Vec<Value> = messages
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(messages[3]["method"], "skills/list");
    assert!(matches!(
        &events[..],
        [
            RunnerEvent::ExternalSessionId(_),
            RunnerEvent::TurnDispatched
        ]
    ));
    assert_eq!(
        messages[3]["params"]["cwds"],
        json!([request.workspace_path])
    );
    assert_eq!(
        messages[4]["params"]["input"],
        json!([
            {"type":"text","text":"请帮我 --base main","text_elements":[]},
            {"type":"skill","name":"code-review","path":"/work/.agents/skills/code-review/SKILL.md"}
        ])
    );
}

#[test]
fn turn_start_uses_native_local_images_with_or_without_text() {
    let mut request = request();
    request.images = vec![
        ImageAttachment {
            path: "/tmp/截图.png".into(),
            mime_type: "image/png".into(),
            name: None,
        },
        ImageAttachment {
            path: "/tmp/photo.jpg".into(),
            mime_type: "image/jpeg".into(),
            name: None,
        },
    ];
    let images = [
        json!({"type": "localImage", "path": "/tmp/截图.png"}),
        json!({"type": "localImage", "path": "/tmp/photo.jpg"}),
    ];
    let message = turn_request(&request, "/work", "thread");
    assert_eq!(message["method"], "turn/start");
    let input = message["params"]["input"].as_array().unwrap();
    assert_eq!(
        input[0],
        json!({"type": "text", "text": request.prompt, "text_elements": []})
    );
    assert_eq!(input[1..], images);
    request.prompt = " \n ".into();
    assert_eq!(
        turn_request(&request, "/work", "thread")["params"]["input"],
        json!(images)
    );
}

#[test]
fn streams_app_server_events_and_sends_read_only_turn_parameters() {
    // Codex 0.171.0 app-server 的 JSONL 消息结构。省略本测试无需读取的字段。
    let output = r#"
{"id":"initialize","result":{"userAgent":"codex/0.171.0"}}
{"method":"thread/started","params":{"thread":{"id":"codex-thread"}}}
{"id":"thread","result":{"thread":{"id":"codex-thread"},"model":"active-model","reasoningEffort":"xhigh"}}
{"id":"turn","result":{"turn":{"id":"current","status":"inProgress"}}}
{"method":"turn/started","params":{"threadId":"codex-thread","turn":{"id":"current","status":"inProgress"}}}
{"method":"item/agentMessage/delta","params":{"threadId":"codex-thread","turnId":"unrelated","itemId":"stale","delta":"跳过旧事件"}}
{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"codex-thread","turnId":"current","itemId":"r","delta":"先检查文件","summaryIndex":0}}
{"method":"item/completed","params":{"threadId":"codex-thread","turnId":"current","item":{"id":"r","type":"reasoning","summary":["先检查文件"],"content":[]}}}
{"method":"item/started","params":{"threadId":"codex-thread","turnId":"current","item":{"id":"c","type":"commandExecution","command":"pwd","status":"inProgress","exitCode":null}}}
{"method":"item/completed","params":{"threadId":"codex-thread","turnId":"current","item":{"id":"c","type":"commandExecution","command":"pwd","status":"completed","exitCode":0}}}
{"method":"item/agentMessage/delta","params":{"threadId":"codex-thread","turnId":"current","itemId":"a","delta":"已经"}}
{"method":"item/completed","params":{"threadId":"codex-thread","turnId":"current","item":{"id":"a","type":"agentMessage","text":"已经"}}}
{"method":"item/completed","params":{"threadId":"codex-thread","turnId":"current","item":{"id":"b","type":"agentMessage","text":"核对完成"}}}
{"method":"turn/completed","params":{"threadId":"codex-thread","turn":{"id":"current","status":"completed","error":null}}}
"#;
    let request = request();
    let mut messages = Vec::new();
    let mut events = Vec::new();
    let result = run_rpc(
        &request,
        &mut messages,
        output_from(output),
        &RunnerControl::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    assert!(
        matches!(result, RunnerOutcome::Completed { changed_files, .. } if changed_files.is_empty())
    );
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(id),
        RunnerEvent::ResolvedOptions { model: Some(model), thinking_level: Some(level), .. },
        RunnerEvent::TurnDispatched,
        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text: thought }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { ok: None, .. }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name, summary, ok: Some(true) , ..}),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: first }),
        RunnerEvent::Activity,
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: last }),
        RunnerEvent::Activity,
    ] if id == "codex-thread" && model == "active-model" && level == "xhigh"
        && thought == "先检查文件" && tool_name == "commandExecution"
        && summary == "pwd" && first == "已经" && last == "核对完成"));

    let rpc: Vec<Value> = messages
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(rpc[0]["method"], "initialize");
    assert_eq!(rpc[0]["params"]["capabilities"]["experimentalApi"], true);
    assert_eq!(rpc[1], json!({"method": "initialized"}));
    assert_eq!(rpc[2]["method"], "thread/start");
    let cwd = request.workspace_path.to_str().unwrap();
    assert_eq!(
        rpc[2]["params"],
        json!({
            "cwd": cwd, "sandbox": "read-only", "model": "test-model", "approvalPolicy": "never", "ephemeral": false,
            "config": {"features": {"default_mode_request_user_input": true}}
        })
    );
    assert_eq!(rpc[3]["method"], "turn/start");
    assert_eq!(
        rpc[3]["params"],
        json!({
            "threadId": "codex-thread", "cwd": cwd, "approvalPolicy": "never", "effort": "high",
            "input": [{"type": "text", "text": request.prompt, "text_elements": []}],
            "sandboxPolicy": {"type": "readOnly", "networkAccess": false}
        })
    );
}

#[test]
fn full_access_sends_danger_full_access_without_approval() {
    let mut request = request();
    request.permission_mode = PermissionMode::FullAccess;
    let thread = thread_request(&request, "/work", &BTreeSet::new());
    assert_eq!(thread["method"], "thread/start");
    assert_eq!(thread["params"]["sandbox"], "danger-full-access");
    assert_eq!(thread["params"]["approvalPolicy"], "never");

    let turn = turn_request(&request, "/work", "thread");
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(
        turn["params"]["sandboxPolicy"],
        json!({"type": "dangerFullAccess"})
    );
    assert_eq!(turn["params"]["approvalPolicy"], "never");
}

#[test]
fn resumes_existing_thread_without_history_payload_and_reports_file_changes() {
    let mut request = request();
    request.external_session_id = Some("existing".into());
    request.service_tier = Some("default".into());
    request.permission_mode = PermissionMode::AutoExecute;
    let output = r#"
{"id":"initialize","result":{}}
{"id":"thread","result":{"thread":{"id":"existing","turns":[]},"model":" ","reasoningEffort":"medium","serviceTier":"default"}}
{"id":"turn","result":{"turn":{"id":"t","status":"inProgress"}}}
{"id":7,"method":"item/fileChange/requestApproval","params":{"threadId":"existing","turnId":"t","itemId":"p"}}
{"method":"item/completed","params":{"threadId":"existing","turnId":"t","item":{"id":"p","type":"fileChange","status":"completed","changes":[{"path":"src/main.rs","diff":"+fn example() {}"}]}}}
{"method":"item/completed","params":{"threadId":"existing","turnId":"t","item":{"id":"p2","type":"fileChange","status":"declined","changes":[{"path":"other.rs"}]}}}
{"method":"turn/completed","params":{"threadId":"existing","turn":{"id":"t","status":"completed","error":null}}}
"#;
    let mut messages = Vec::new();
    let mut options = None;
    let outcome = run_rpc(
        &request,
        &mut messages,
        output_from(output),
        &RunnerControl::default(),
        &mut |event| {
            if let RunnerEvent::ResolvedOptions {
                model,
                thinking_level,
                service_tier,
            } = event
            {
                options = Some((model, thinking_level, service_tier));
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(
        matches!(outcome, RunnerOutcome::Completed { changed_files, .. }
        if changed_files == ["src/main.rs"])
    );
    assert_eq!(
        options,
        Some((None, Some("medium".into()), Some("default".into())))
    );
    let rpc: Vec<Value> = messages
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(rpc[2]["method"], "thread/resume");
    assert_eq!(rpc[2]["params"]["threadId"], "existing");
    assert_eq!(rpc[2]["params"]["excludeTurns"], true);
    assert_eq!(rpc[2]["params"]["serviceTier"], "default");
    assert_eq!(rpc[3]["params"]["serviceTier"], "default");
    assert_eq!(rpc[2]["params"]["sandbox"], "workspace-write");
    assert_eq!(
        rpc[2]["params"]["config"]["features"]["default_mode_request_user_input"],
        true
    );
    assert_eq!(
        rpc[3]["params"]["sandboxPolicy"],
        json!({
            "type": "workspaceWrite",
            "writableRoots": [],
            "networkAccess": true,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        })
    );
    assert_eq!(rpc[4], json!({"id": 7, "result": {"decision": "decline"}}));
    assert_eq!(
        CodexRunner.terminal_handoff_command("thread'1").unwrap(),
        "codex resume -- 'thread'\\''1'"
    );
}

#[test]
fn forks_a_thread_held_by_the_terminal_and_starts_the_turn_on_the_new_thread() {
    let mut request = request();
    request.external_session_id = Some("terminal-thread".into());
    request.permission_mode = PermissionMode::AutoExecute;
    let initialize = r#"{"id":"initialize","result":{}}
{"id":"thread","error":{"code":-32603,"message":"Thread terminal-thread ALREADY HAS AN ACTIVE WRITER"}}
"#;
    let complete = r#"{"id":"thread","result":{"thread":{"id":"forked-thread"}}}
{"id":"turn","result":{"turn":{"id":"next","status":"inProgress"}}}
{"method":"turn/completed","params":{"threadId":"forked-thread","turn":{"id":"next","status":"completed","error":null}}}
"#;
    let fail =
        r#"{"id":"thread","error":{"code":-32603,"message":"already has an active writer"}}"#;

    for (reply, expected_count) in [(complete, 5), (fail, 4)] {
        let mut messages = Vec::new();
        let mut events = Vec::new();
        let result = run_rpc(
            &request,
            &mut messages,
            output_from(&format!("{initialize}{reply}")),
            &RunnerControl::default(),
            &mut |event| {
                events.push(event);
                Ok(())
            },
        );
        let rpc: Vec<Value> = messages
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(rpc.len(), expected_count);
        assert_eq!(rpc[2]["method"], "thread/resume");
        assert_eq!(
            rpc[3],
            json!({"id": "thread", "method": "thread/fork", "params": {
                "threadId": "terminal-thread",
                "cwd": request.workspace_path,
                "model": request.model,
                "approvalPolicy": "never",
                "sandbox": "workspace-write",
                "config": {"features": {"default_mode_request_user_input": true}},
                "excludeTurns": true,
            }})
        );
        assert_eq!(rpc[3]["params"], rpc[2]["params"]);
        if reply == complete {
            assert!(matches!(result, Ok(RunnerOutcome::Completed { .. })));
            assert!(
                matches!(&events[..], [RunnerEvent::ExternalSessionId(id), RunnerEvent::TurnDispatched] if id == "forked-thread")
            );
            assert_eq!(rpc[4]["method"], "turn/start");
            assert_eq!(rpc[4]["params"]["threadId"], "forked-thread");
        } else {
            assert!(matches!(result, Err(RunnerError::Runtime(message))
                if message.contains("请先退出终端中的 Codex 会话后重试")));
            assert!(events.is_empty());
        }
    }
}

#[test]
fn handles_failed_or_interrupted_turns_and_rpc_errors() {
    let request = request();
    let control = RunnerControl::default();
    let prefix = r#"{"id":"initialize","result":{}}
{"id":"thread","result":{"thread":{"id":"thread"}}}
{"id":"turn","result":{"turn":{"id":"t","status":"inProgress"}}}
"#;
    let fail = format!(
        "{prefix}{}",
        r#"{"method":"error","params":{"threadId":"thread","turnId":"t","error":{"message":"模型不可用"},"willRetry":false}}
{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"t","status":"failed","error":null}}}
"#
    );
    assert!(matches!(
        run_rpc(&request, Vec::new(), output_from(&fail), &control, &mut |_| Ok(())),
        Err(RunnerError::Runtime(message)) if message == "模型不可用"
    ));
    let interrupted = format!(
        "{prefix}{}",
        r#"{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"t","status":"interrupted","error":null}}}"#
    );
    assert!(matches!(
        run_rpc(
            &request,
            Vec::new(),
            output_from(&interrupted),
            &control,
            &mut |_| Ok(())
        )
        .unwrap(),
        RunnerOutcome::Cancelled
    ));
    let rpc_error = r#"{"id":"initialize","error":{"code":-32603,"message":"bad config"}}"#;
    assert!(matches!(
        run_rpc(&request, Vec::new(), output_from(rpc_error), &control, &mut |_| Ok(())),
        Err(RunnerError::Runtime(message)) if message.contains("bad config")
    ));
    assert!(run_rpc(
        &request,
        Vec::new(),
        output_from(prefix),
        &control,
        &mut |_| Ok(())
    )
    .is_err());
}

#[test]
fn interrupts_active_turn_while_server_is_silent() {
    let token = CancellationToken::default();
    let control = RunnerControl::new(token.clone());
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_rpc(
            &request(),
            RpcInput::new(input),
            output,
            &control,
            &mut |_| Ok(()),
        )
    });
    let next_request = || outgoing.recv_timeout(Duration::from_secs(3)).unwrap();
    let respond = |message: Value| incoming.send(Ok(message.to_string())).unwrap();
    assert_eq!(next_request()["method"], "initialize");
    respond(json!({"id": "initialize", "result": {}}));
    assert_eq!(next_request()["method"], "initialized");
    assert_eq!(next_request()["method"], "thread/start");
    respond(json!({"id": "thread", "result": {"thread": {"id": "native-id"}}}));
    assert_eq!(next_request()["method"], "turn/start");
    respond(json!({"id": "turn", "result": {"turn": {"id": "active-turn"}}}));
    token.cancel();
    assert_eq!(
        next_request(),
        json!({
            "id": "interrupt", "method": "turn/interrupt",
            "params": {"threadId": "native-id", "turnId": "active-turn"},
        })
    );
    respond(json!({
        "method": "turn/completed",
        "params": {"threadId": "native-id", "turn": {"id": "active-turn", "status": "interrupted"}}
    }));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RunnerOutcome::Cancelled
    ));
}

#[test]
fn steers_a_silent_active_turn_and_returns_unaccepted_prompts() {
    let control = std::sync::Arc::new(RunnerControl::default());
    let worker_control = control.clone();
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let (events, received_events) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_rpc(
            &request(),
            RpcInput::new(input),
            output,
            &worker_control,
            &mut |event| {
                events.send(event).unwrap();
                Ok(())
            },
        )
    });
    let next_request = || outgoing.recv_timeout(Duration::from_secs(3)).unwrap();
    let respond = |message: Value| incoming.send(Ok(message.to_string())).unwrap();
    assert_eq!(next_request()["method"], "initialize");
    respond(json!({"id": "initialize", "result": {}}));
    assert_eq!(next_request()["method"], "initialized");
    assert_eq!(next_request()["method"], "thread/start");
    respond(json!({"id": "thread", "result": {"thread": {"id": "native-id"}}}));
    assert_eq!(next_request()["method"], "turn/start");
    respond(json!({"id": "turn", "result": {"turn": {"id": "active-turn"}}}));
    respond(json!({
        "method": "turn/started",
        "params": {"threadId": "native-id", "turn": {"id": "active-turn", "status": "inProgress"}}
    }));
    let image = ImageAttachment {
        path: "/tmp/截图.png".into(),
        mime_type: "image/png".into(),
        name: None,
    };
    for (prompt, images) in [
        ("按截图纠正", vec![image.clone()]),
        ("压缩中拒绝", vec![]),
        ("未收到响应", vec![]),
        ("尚未发送", vec![]),
    ] {
        control.push_steer(RunnerSteer {
            sender: "你".into(),
            prompt: prompt.into(),
            images,
        });
    }
    assert_eq!(
        next_request(),
        json!({
            "id": "steer-1",
            "method": "turn/steer",
            "params": {
                "threadId": "native-id",
                "expectedTurnId": "active-turn",
                "input": [
                    {"type": "text", "text": "按截图纠正", "text_elements": []},
                    {"type": "localImage", "path": "/tmp/截图.png"}
                ]
            }
        })
    );
    assert!(outgoing.try_recv().is_err());
    respond(json!({"id": "steer-1", "result": {"turnId": "active-turn"}}));
    assert_eq!(next_request()["id"], "steer-2");
    respond(json!({"id": "steer-2", "error": {"code": -32600, "message": "当前轮次正在压缩"}}));
    assert_eq!(next_request()["id"], "steer-3");
    respond(json!({
        "method": "item/agentMessage/delta",
        "params": {"threadId": "native-id", "turnId": "active-turn", "itemId": "reply", "delta": "继续回复"}
    }));
    respond(json!({
        "method": "turn/completed",
        "params": {"threadId": "native-id", "turn": {"id": "active-turn", "status": "completed"}}
    }));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RunnerOutcome::Completed { .. }
    ));
    let events: Vec<_> = received_events.into_iter().collect();
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(_),
        RunnerEvent::TurnDispatched,
        RunnerEvent::SteerAccepted(accepted),
        RunnerEvent::SteerRejected(rejected),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text }),
        RunnerEvent::SteerRejected(unanswered),
        RunnerEvent::SteerRejected(pending),
    ] if accepted.sender == "你" && accepted.prompt == "按截图纠正" && accepted.images == [image]
        && rejected.prompt == "压缩中拒绝" && text == "继续回复"
        && unanswered.prompt == "未收到响应" && pending.prompt == "尚未发送"));
    assert!(outgoing.try_recv().is_err());
}

#[test]
fn exchanges_user_input_without_blocking_output_and_replies_before_interrupt() {
    let control = std::sync::Arc::new(RunnerControl::default());
    let worker_control = control.clone();
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let (events, received_events) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_rpc(
            &request(),
            RpcInput::new(input),
            output,
            &worker_control,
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
    assert_eq!(next_rpc()["method"], "initialize");
    respond(json!({"id": "initialize", "result": {}}));
    assert_eq!(next_rpc()["method"], "initialized");
    assert_eq!(next_rpc()["method"], "thread/start");
    respond(json!({"id": "thread", "result": {"thread": {"id": "native-id"}}}));
    assert!(matches!(next_event(), RunnerEvent::ExternalSessionId(_)));
    assert_eq!(next_rpc()["method"], "turn/start");
    assert!(matches!(next_event(), RunnerEvent::TurnDispatched));
    respond(json!({"id": "turn", "result": {"turn": {"id": "active-turn"}}}));

    respond(json!({
        "id": 10, "method": "item/tool/requestUserInput",
        "params": {"questions": [{"id": " ", "question": "缺少标识"}, {"id": "empty", "question": ""}]}
    }));
    assert_eq!(next_rpc(), json!({"id": 10, "result": {"answers": {}}}));
    let ask = |id| {
        respond(json!({
            "id": id, "method": "item/tool/requestUserInput",
            "params": {"questions": [
                {"id": "mode", "header": "执行模式", "question": "选择执行模式", "options": [
                    {"label": "预览", "description": "仅预览改动"}, {"label": ""}
                ]},
                {"id": "note", "header": " ", "question": "补充说明", "isSecret": true}
            ]}
        }));
        let RunnerEvent::QuestionRequested(request) = next_event() else {
            panic!("未收到问答请求");
        };
        assert!(Uuid::parse_str(&request.question_id).is_ok());
        request
    };
    let first = ask(11);
    assert_eq!(
        first.questions,
        [
            UserQuestion {
                id: "mode".into(),
                header: Some("执行模式".into()),
                prompt: "选择执行模式".into(),
                options: vec![UserQuestionOption {
                    value: "预览".into(),
                    label: "预览".into(),
                    description: Some("仅预览改动".into()),
                }],
                multi_select: false,
                allow_custom: true,
                secret: false,
            },
            UserQuestion {
                id: "note".into(),
                header: None,
                prompt: "补充说明".into(),
                options: vec![],
                multi_select: false,
                allow_custom: true,
                secret: true,
            }
        ]
    );
    respond(json!({
        "method": "item/agentMessage/delta",
        "params": {"threadId": "native-id", "turnId": "active-turn", "itemId": "reply", "delta": "等待选择"}
    }));
    assert!(matches!(
        next_event(),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text }) if text == "等待选择"
    ));
    assert!(control.resolve_question(
        &first.question_id,
        UserQuestionResponse::Submitted(vec![
            UserQuestionAnswer {
                id: "mode".into(),
                selected: vec!["预览".into(), "".into(), "预览".into()],
                custom_text: Some(" 预览 ".into()),
            },
            UserQuestionAnswer {
                id: "note".into(),
                selected: vec![],
                custom_text: Some(" 自行补充 \n".into()),
            },
        ]),
    ));
    assert_eq!(
        next_rpc(),
        json!({"id": 11, "result": {"answers": {
            "mode": {"answers": ["预览"]}, "note": {"answers": ["自行补充"]}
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
    assert_eq!(next_rpc(), json!({"id": 12, "result": {"answers": {}}}));
    expect_resolved(skipped.question_id);

    let cancelled = ask(13);
    control.cancellation().cancel();
    assert_eq!(next_rpc(), json!({"id": 13, "result": {"answers": {}}}));
    expect_resolved(cancelled.question_id.clone());
    assert!(!control.resolve_question(&cancelled.question_id, UserQuestionResponse::Dismissed));
    assert_eq!(
        next_rpc(),
        json!({"id": "interrupt", "method": "turn/interrupt",
            "params": {"threadId": "native-id", "turnId": "active-turn"}})
    );
    respond(json!({
        "method": "turn/completed",
        "params": {"threadId": "native-id", "turn": {"id": "active-turn", "status": "interrupted"}}
    }));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RunnerOutcome::Cancelled
    ));
}

#[test]
fn detects_cached_models_and_their_reasoning_levels() {
    let directory = tempfile::tempdir().unwrap();
    let path = Some(directory.path());
    let fallback = ["low", "medium", "high", "xhigh"];
    assert_eq!(detect_options(None, None).thinking_levels, fallback);
    let options = detect_options(path, None);
    assert!(options.detected_models.is_empty());
    assert!(options.model_thinking_levels.is_empty());
    assert_eq!(options.thinking_levels, fallback);
    let config = directory.path().join("config.toml");
    let cache = directory.path().join("models_cache.json");
    fs::write(
        &config,
        "model = 'config-model' # local default\n[profiles.other]\nmodel = 'ignored'",
    )
    .unwrap();
    assert_eq!(detect_options(path, None).detected_models, ["config-model"]);
    fs::write(
        &cache,
        r#"{"models":[{"slug":"cached-one","display_name":"Test"},{"slug":"cached-two","supported_reasoning_levels":null}]}"#,
    )
    .unwrap();
    let options = detect_options(path, None);
    assert_eq!(options.detected_models, ["cached-one", "cached-two"]);
    assert!(options.model_thinking_levels["cached-one"].is_empty());
    assert!(options.model_thinking_levels["cached-two"].is_empty());
    assert!(options.thinking_levels.is_empty());
    fs::write(&cache, r#"{"models":[
        {"slug":"cached-one","supported_reasoning_levels":[{"effort":"high"},{"effort":"low"},{"effort":"high"}]},
        {"slug":"cached-two","supported_reasoning_levels":[{"effort":"low"},{"effort":"ultra"},{"effort":""}]},
        {"slug":"fixed","supported_reasoning_levels":[]}
    ]}"#).unwrap();
    let options = detect_options(path, None);
    assert_eq!(
        options.detected_models,
        ["cached-one", "cached-two", "fixed"]
    );
    assert_eq!(options.model_thinking_levels["cached-one"], ["high", "low"]);
    assert_eq!(
        options.model_thinking_levels["cached-two"],
        ["low", "ultra"]
    );
    assert!(options.model_thinking_levels["fixed"].is_empty());
    assert_eq!(options.thinking_levels, ["high", "low", "ultra"]);
    fs::write(&cache, "invalid JSON").unwrap();
    let options = detect_options(path, None);
    assert_eq!(options.detected_models, ["config-model"]);
    assert!(options.model_thinking_levels.is_empty());
    assert_eq!(options.thinking_levels, fallback);
}

#[test]
fn detects_configured_defaults_and_falls_back_to_the_matching_cached_model() {
    let directory = tempfile::tempdir().unwrap();
    let path = Some(directory.path());
    let config = directory.path().join("config.toml");
    fs::write(
        directory.path().join("models_cache.json"),
        r#"{"models":[
            {"slug":"first","default_reasoning_level":"medium"},
            {"slug":"second","default_reasoning_level":"high","display_name":"第二个模型",
             "additional_speed_tiers":["fast","ultrafast"],
             "service_tiers":[{"id":"priority","name":"Fast","description":"更快"}],
             "default_service_tier":"ultrafast"}
        ]}"#,
    )
    .unwrap();
    let options = detect_options(path, None);
    assert_eq!(options.default_model.as_deref(), Some("first"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("medium"));

    fs::write(&config, "model = 'second'").unwrap();
    let options = detect_options(path, None);
    assert_eq!(options.default_model.as_deref(), Some("second"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("high"));
    assert_eq!(options.model_display_name("second"), "第二个模型");
    assert_eq!(options.default_service_tier_for(None), Some("ultrafast"));
    assert!(options.service_tiers_for(Some("first")).is_empty());
    let [standard, fast, ultrafast] = options.service_tiers_for(None) else {
        panic!("标准档位在前，缓存提供的档位按 ID 去重");
    };
    assert_eq!(standard.id, "default");
    assert_eq!(fast.id, "priority");
    assert_eq!(fast.description.as_deref(), Some("更快"));
    assert_eq!(ultrafast.id, "ultrafast");

    fs::write(
        &config,
        "model = 'second'\nmodel_reasoning_effort = 'xhigh'\nservice_tier = 'fast'",
    )
    .unwrap();
    let options = detect_options(path, None);
    assert_eq!(options.default_model.as_deref(), Some("second"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("xhigh"));
    assert_eq!(options.default_service_tier_for(None), Some("priority"));
}

#[test]
fn app_server_catalog_replaces_stale_cache_and_keeps_config_defaults() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("config.toml"),
        "service_tier = 'default'",
    )
    .unwrap();
    fs::write(
        directory.path().join("models_cache.json"),
        r#"{"models":[{"slug":"stale"},{"slug":"cached-default","is_default":true}]}"#,
    )
    .unwrap();
    // Codex 0.172.0 model/list 的本机响应，保留与目录解析有关的字段及档位。
    let response = r#"{"id":"models","result":{"data":[
        {"id":"gpt-6-sol","model":"gpt-6-sol","displayName":"GPT-6-Sol","isDefault":false,
         "defaultReasoningEffort":"medium","supportedReasoningEfforts":[
             {"reasoningEffort":"low","description":"Fast responses with lighter reasoning"},
             {"reasoningEffort":"medium","description":"Balances speed and reasoning depth for everyday tasks"}],
         "additionalSpeedTiers":["fast"],"serviceTiers":[{"id":"priority","name":"Fast","description":"1.5x speed"}],
         "defaultServiceTier":"priority"},
        {"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","isDefault":true,
         "defaultReasoningEffort":"low","supportedReasoningEfforts":[
             {"reasoningEffort":"low","description":"Fast responses with lighter reasoning"}],
         "additionalSpeedTiers":["fast"],"serviceTiers":[{"id":"priority","name":"Fast","description":"2x speed, increased usage"}],
         "defaultServiceTier":null}
    ],"nextCursor":null}}"#;
    let live = || {
        let frame: RpcMessage = serde_json::from_str(response).unwrap();
        serde_json::from_value::<ModelPage>(frame.result)
            .unwrap()
            .data
    };
    let path = Some(directory.path());
    let from_catalog = detect_options(None, Some(live()));
    assert_eq!(
        from_catalog.default_service_tier_for(Some("gpt-6-sol")),
        Some("priority")
    );
    let options = detect_options(path, Some(live()));
    assert_eq!(options.detected_models, ["gpt-6-sol", "gpt-6.2-sol"]);
    assert_eq!(options.default_model.as_deref(), Some("gpt-6.2-sol"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("low"));
    assert_eq!(
        options.thinking_levels_for(Some("gpt-6-sol")),
        ["low", "medium"]
    );
    assert_eq!(
        options.default_service_tier_for(Some("gpt-6-sol")),
        Some("default")
    );
    assert_eq!(options.model_display_name("gpt-6.2-sol"), "GPT-6.2-Sol");
    let [standard, fast] = options.service_tiers_for(None) else {
        panic!("目录中两个 Fast 字段应合并为一项");
    };
    assert_eq!(standard.id, "default");
    assert_eq!(fast.id, "priority");
    assert_eq!(
        fast.description.as_deref(),
        Some("2x speed, increased usage")
    );
    let fallback = detect_options(path, None);
    assert_eq!(fallback.default_model.as_deref(), Some("cached-default"));
}

#[test]
fn app_server_catalog_accepts_legacy_additional_speed_tiers() {
    let page: ModelPage = serde_json::from_str(
        r#"{"data":[
        {"model":"legacy","additionalSpeedTiers":["fast"],"defaultServiceTier":"priority"}
    ]}"#,
    )
    .unwrap();
    let options = detect_options(None, Some(page.data));
    let [standard, fast] = options.service_tiers_for(None) else {
        panic!("只提供旧档位字段时也应启用标准和 Fast");
    };
    assert_eq!(standard.id, "default");
    assert_eq!(fast.id, "priority");
    assert_eq!(fast.label, "Fast");
    assert_eq!(options.default_service_tier_for(None), Some("priority"));
}

#[test]
fn live_catalog_includes_configured_custom_model_with_or_without_cached_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let path = Some(directory.path());
    fs::write(directory.path().join("config.toml"), "model = 'custom'").unwrap();
    let live = || {
        serde_json::from_str(
            r#"[
        {"model":"live","isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"medium"}]}
    ]"#,
        )
        .unwrap()
    };
    let cache = directory.path().join("models_cache.json");
    fs::write(
        &cache,
        r#"{"models":[
            {"slug":"stale"},
            {"slug":"custom","display_name":"本地模型","default_reasoning_level":"high",
             "supported_reasoning_levels":[{"effort":"high"}],"additional_speed_tiers":["fast"]}
        ]}"#,
    )
    .unwrap();
    let options = detect_options(path, Some(live()));
    assert_eq!(options.detected_models, ["live", "custom"]);
    assert_eq!(options.default_model.as_deref(), Some("custom"));
    assert_eq!(options.model_display_name("custom"), "本地模型");
    assert_eq!(options.thinking_levels_for(None), ["high"]);
    assert_eq!(options.default_thinking_level_for(None), Some("high"));
    assert_eq!(options.service_tiers_for(None)[1].id, "priority");

    fs::remove_file(cache).unwrap();
    let options = detect_options(path, Some(live()));
    assert_eq!(options.detected_models, ["live", "custom"]);
    assert_eq!(options.default_model.as_deref(), Some("custom"));
    assert_eq!(options.thinking_levels_for(None), ["medium"]);
    assert!(options.service_tiers_for(None).is_empty());
}

#[test]
fn cli_default_waits_for_native_approvals_and_declines_before_interrupting() {
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    let control = std::sync::Arc::new(RunnerControl::default());
    let worker_control = control.clone();
    let (incoming, output) = control.event_channel();
    let (input, outgoing) = mpsc::channel();
    let (events, received) = mpsc::channel();
    let worker = thread::spawn(move || {
        run_rpc(
            &request,
            RpcInput::new(input),
            output,
            &worker_control,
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
    respond(json!({"id": "initialize", "result": {}}));
    assert_eq!(next_rpc()["method"], "initialized");
    let thread = next_rpc();
    assert_eq!(thread["method"], "thread/start");
    assert!(thread["params"].get("approvalPolicy").is_none());
    assert!(thread["params"].get("sandbox").is_none());
    assert_eq!(
        thread["params"]["config"]["features"]["default_mode_request_user_input"],
        true
    );
    respond(json!({"id": "thread", "result": {"thread": {"id": "native"}}}));
    assert!(matches!(next_event(), RunnerEvent::ExternalSessionId(_)));
    let turn = next_rpc();
    assert_eq!(turn["method"], "turn/start");
    assert!(matches!(next_event(), RunnerEvent::TurnDispatched));
    assert!(turn["params"].get("approvalPolicy").is_none());
    assert!(turn["params"].get("sandboxPolicy").is_none());
    respond(json!({"id": "turn", "result": {"turn": {"id": "active"}}}));

    let ask = |id, method, params| {
        respond(json!({"id": id, "method": method, "params": params}));
        let RunnerEvent::ApprovalRequested(approval) = next_event() else {
            panic!("未收到 Codex 审批");
        };
        assert!(matches!(
            outgoing.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        approval
    };
    let command = ask(
        11,
        "item/commandExecution/requestApproval",
        json!({
            "command": "touch example.txt", "cwd": "/work", "availableDecisions": ["acceptForSession", "decline"]
        }),
    );
    assert!(command.detail.unwrap().contains("touch example.txt"));
    assert_eq!(
        command
            .options
            .iter()
            .map(|option| option.id.as_str())
            .collect::<Vec<_>>(),
        ["acceptForSession", "decline"]
    );
    assert!(control.resolve_approval(
        &command.approval_id,
        ApprovalDecision::Selected("acceptForSession".into())
    ));
    assert_eq!(
        next_rpc(),
        json!({"id": 11, "result": {"decision": "acceptForSession"}})
    );
    let expect_resolved = |id| {
        assert!(matches!(next_event(),
        RunnerEvent::ApprovalResolved { approval_id } if approval_id == id))
    };

    expect_resolved(command.approval_id);
    respond(json!({"method": "item/started", "params": {
        "threadId": "native", "turnId": "active", "item": {
            "id": "edit", "type": "fileChange", "status": "inProgress",
            "changes": [{"path": "src/main.rs"}]
        }
    }}));
    assert!(matches!(
        next_event(),
        RunnerEvent::Progress(SessionEventKind::ToolCall { .. })
    ));
    assert!(matches!(next_event(), RunnerEvent::Activity));
    let files = ask(
        12,
        "item/fileChange/requestApproval",
        json!({"itemId": "edit"}),
    );
    assert_eq!(files.detail.as_deref(), Some("src/main.rs"));
    assert!(control.resolve_approval(&files.approval_id, ApprovalDecision::Denied));
    assert_eq!(
        next_rpc(),
        json!({"id": 12, "result": {"decision": "decline"}})
    );
    expect_resolved(files.approval_id);

    let requested = json!({"fileSystem": {"read": ["/work/docs"]}, "network": {"enabled": true}});
    let permissions = ask(
        13,
        "item/permissions/requestApproval",
        json!({"permissions": requested}),
    );
    assert!(permissions.detail.unwrap().contains("/work/docs"));
    assert!(control.resolve_approval(
        &permissions.approval_id,
        ApprovalDecision::Selected("session".into())
    ));
    assert_eq!(
        next_rpc(),
        json!({"id": 13, "result": {"permissions": requested, "scope": "session"}})
    );
    expect_resolved(permissions.approval_id);

    let withdrawn = ask(
        14,
        "item/fileChange/requestApproval",
        json!({"grantRoot": "/work"}),
    );
    respond(
        json!({"method": "serverRequest/resolved", "params": {"threadId": "native", "requestId": 14}}),
    );
    expect_resolved(withdrawn.approval_id.clone());
    assert!(!control.resolve_approval(&withdrawn.approval_id, ApprovalDecision::Denied));
    assert!(outgoing.try_recv().is_err());

    let cancelled = ask(
        15,
        "item/permissions/requestApproval",
        json!({"permissions": requested}),
    );
    control.cancellation().cancel();
    assert_eq!(
        next_rpc(),
        json!({"id": 15, "result": {"permissions": {}, "scope": "turn"}})
    );
    expect_resolved(cancelled.approval_id);
    assert_eq!(next_rpc()["method"], "turn/interrupt");
    respond(json!({"method": "turn/completed", "params": {
        "threadId": "native", "turn": {"id": "active", "status": "interrupted"}
    }}));
    assert!(matches!(
        worker.join().unwrap().unwrap(),
        RunnerOutcome::Cancelled
    ));
}

#[test]
fn cli_default_resume_and_fork_inherit_native_configuration() {
    let mut request = request();
    request.permission_mode = PermissionMode::CliDefault;
    request.external_session_id = Some("terminal-thread".into());
    let output = r#"{"id":"initialize","result":{}}
{"id":"thread","error":{"code":-32603,"message":"already has an active writer"}}
{"id":"thread","result":{"thread":{"id":"forked-thread"}}}
{"method":"turn/completed","params":{"threadId":"forked-thread","turn":{"id":"next","status":"completed"}}}"#;
    let mut messages = Vec::new();
    run_rpc(
        &request,
        &mut messages,
        output_from(output),
        &RunnerControl::default(),
        &mut |_| Ok(()),
    )
    .unwrap();
    let rpc: Vec<Value> = messages
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(rpc[2]["method"], "thread/resume");
    assert_eq!(rpc[3]["method"], "thread/fork");
    assert_eq!(rpc[2]["params"], rpc[3]["params"]);
    assert!(rpc[3]["params"].get("approvalPolicy").is_none());
    assert!(rpc[3]["params"].get("sandbox").is_none());
    assert_eq!(
        rpc[3]["params"]["config"]["features"]["default_mode_request_user_input"],
        true
    );
}

#[test]
fn maps_thread_usage_and_account_notifications_before_thread_start() {
    let output = r#"
{"id":"initialize","result":{}}
{"method":"account/rateLimits/updated","params":{"rateLimits":{"planType":"plus","primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1800000000},"secondary":{"usedPercent":9,"windowDurationMins":10080}}}}
{"id":"thread","result":{"thread":{"id":"t"},"model":"actual-model"}}
{"id":"turn","result":{"turn":{"id":"active"}}}
{"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"active","tokenUsage":{"modelContextWindow":128000,"last":{"inputTokens":290,"cachedInputTokens":10,"outputTokens":8,"reasoningOutputTokens":2,"totalTokens":298},"total":{"inputTokens":290,"cachedInputTokens":10,"cacheWriteInputTokens":3,"outputTokens":8,"reasoningOutputTokens":2,"totalTokens":298}}}}
{"method":"item/started","params":{"threadId":"t","turnId":"active","item":{"id":"c","type":"commandExecution","command":"pwd","status":"inProgress"}}}
{"method":"item/completed","params":{"threadId":"t","turnId":"active","item":{"id":"c","type":"commandExecution","command":"pwd","status":"completed","exitCode":0}}}
{"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"active","tokenUsage":{"modelContextWindow":128000,"last":{"inputTokens":110,"cachedInputTokens":80,"outputTokens":12,"reasoningOutputTokens":4,"totalTokens":122},"total":{"inputTokens":400,"cachedInputTokens":90,"cacheWriteInputTokens":3,"outputTokens":20,"reasoningOutputTokens":6,"totalTokens":420}}}}
{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"active","status":"completed"}}}
"#.trim();
    let mut events = Vec::new();
    let control = RunnerControl::default();
    run_rpc(
        &request(),
        Vec::new(),
        output_from(output),
        &control,
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    let RunnerEvent::AccountUpdated(account) = &events[0] else {
        panic!("会话未建立时也应收到额度通知");
    };
    assert_eq!(account.plan.as_ref().unwrap().id, "plus");
    assert_eq!(account.limits[0].used_percent, Some(100.0));
    assert_eq!(account.limits[0].window_minutes, Some(300));
    assert_eq!(account.limits[0].resets_at_ms, Some(1_800_000_000_000));
    assert!(account.limits[0].reached);
    assert_eq!(account.limits[1].id, "secondary");
    assert!(control.turn_ended_at.get().is_some());
    assert!(matches!(
        &events[4..],
        [
            RunnerEvent::UsageUpdated(first),
            RunnerEvent::Progress(SessionEventKind::ToolCall { ok: None, .. }),
            RunnerEvent::Activity,
            RunnerEvent::Progress(SessionEventKind::ToolCall { ok: Some(true), .. }),
            RunnerEvent::Activity,
            RunnerEvent::UsageUpdated(_)
        ] if first.session_total.as_ref().unwrap().output_tokens == Some(8)
    ));
    assert!(!account.limits[1].reached);
    let RunnerEvent::UsageUpdated(usage) = events.last().unwrap() else {
        panic!("应收到线程用量");
    };
    assert_eq!(usage.model.as_deref(), Some("actual-model"));
    assert_eq!(
        usage.context,
        Some(ContextUsage {
            used_tokens: 122,
            window_tokens: Some(128000)
        })
    );
    let last = usage.last_turn.as_ref().unwrap();
    assert_eq!(last.input_tokens, Some(110));
    assert_eq!(last.cached_input_tokens, Some(80));
    assert_eq!(last.cache_write_tokens, None);
    assert_eq!(
        usage.session_total.as_ref().unwrap().total_tokens,
        Some(420)
    );
    assert_eq!(
        usage.session_total.as_ref().unwrap().cache_write_tokens,
        Some(3)
    );
}

#[cfg(unix)]
#[test]
fn ephemeral_exec_reads_only_the_last_message_and_removes_output_file() {
    let directory = tempfile::tempdir().unwrap();
    let binary = super::super::executable(
        directory.path(),
        "codex",
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > args
while [ "$1" != "-o" ]; do shift; done
printf '%s' "$2" > path
cat > prompt
printf '%s' "$TEST_MARK" > "$2"
echo "unrelated stdout"
"#,
    );
    let request = super::super::completion_request(directory.path());
    let result =
        complete_text_with_binary(&binary, request.clone(), &CancellationToken::default()).unwrap();
    assert_eq!(result.text, "ok");
    assert_eq!(result.model, request.model);
    let read = |file| fs::read_to_string(directory.path().join(file)).unwrap();
    assert_eq!(read("prompt"), request.prompt);
    let path = read("path");
    assert!(!Path::new(&path).exists());
    assert_eq!(
        read("args").lines().collect::<Vec<_>>(),
        [
            "exec",
            "-c",
            "features.apps=false",
            "--ephemeral",
            "--sandbox",
            "read-only",
            "--skip-git-repo-check",
            "--color",
            "never",
            "--model",
            "test-model",
            "-c",
            r#"model_reasoning_effort="low""#,
            "-c",
            r#"service_tier="priority""#,
            "-o",
            &path,
            "-",
        ]
    );
}

#[cfg(unix)]
mod isolation {
    use super::*;

    fn fixture(mode: &str) -> (tempfile::TempDir, PathBuf, RunnerRequest) {
        let dir = tempfile::tempdir().unwrap();
        let binary = super::super::super::executable(
            dir.path(),
            "codex",
            r#"#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
mode = os.environ['MODE']
def log(**fields):
    with open('log', 'a') as out:
        out.write(json.dumps(dict(pid=os.getpid(), **fields))+'\n')
def send(**fields):
    print(json.dumps(fields), flush=True)
def tool(id, title):
    return {'_meta':{'connector_id':id},'title':title}
bearer = os.getenv('TETHER_MCP_BEARER_TOKEN')
log(argv=sys.argv[1:], has_bearer=bearer is not None, bearer_matches=bearer=='synthetic-runner-token')
disabled = 'apps.renamed-1.enabled=false' in sys.argv
late = mode in ('restart','cancel') and not Path('scanned').exists()
if mode == 'restart' and disabled:
    try:
        os.kill(int(Path('prior').read_text()),0)
        sys.exit(1)
    except ProcessLookupError:
        pass
for line in sys.stdin:
    msg = json.loads(line)
    log(**msg)
    method = msg['method']
    if method == 'initialized':
        continue
    def reply(**fields):
        send(id=msg['id'],result=fields)
    def error(code, message):
        send(id=msg['id'],error=dict(code=code,message=message))
    if method == 'initialize':
        reply()
    elif method in ('app/installed','mcpServerStatus/list') and mode == 'legacy':
        error(-32601,'unsupported')
    elif method == 'app/installed':
        assert msg['params'] == {}
        if mode == 'half':
            error(-32601,'unsupported')
            continue
        if disabled and mode == 'error':
            error(-32603,'recheck failed')
            continue
        if disabled and mode in ('timeout','cancel'):
            Path('waiting').touch()
            time.sleep(60)
        if mode == 'restart' and not late and not disabled:
            Path('prior').write_text(str(os.getpid()))
        if mode in ('_default', 'bad.key', 'bad=1', 'empty'):
            reply(apps=[dict(id='' if mode=='empty' else mode, runtimeName=' TethEr ', enabled=True, callable=True)])
            continue
        apps = [dict(id='exa',runtimeName='Exa',enabled=True,callable=True),
                dict(id='other',runtimeName='Tether',enabled=True,callable=True)]
        if not late:
            apps.append(dict(id='renamed-1',runtimeName=None,enabled=not disabled,callable=not disabled or mode=='stuck'))
        reply(apps=apps)
    elif method == 'mcpServerStatus/list':
        if mode == 'tools-error':
            reply(data=[dict(name='codex_apps',tools={},toolsError='inventory unavailable')])
            continue
        if 'cursor' not in msg['params']:
            if mode == 'concurrent':
                time.sleep(0.15)
            tools = {'other.search':tool('other','search'),'exa.start_session':tool('exa','start_session')}
            if not late:
                tools.update({'old.start_session':tool('renamed-1',None)})
            reply(data=[dict(name='codex_apps',tools=tools)],nextCursor='second')
        else:
            assert msg['params']['cursor']=='second'
            if mode == 'partial':
                error(-32601,'page failed')
                continue
            Path('scanned').touch()
            tools = {} if late else {'a':tool('renamed-1','agent-group.list_groups'),'b':tool('renamed-1','list_sessions')}
            meta = {}
            if mode == 'multi':
                for name in ['start_session','list_workspaces','list_session_changes','get_request_result']:
                    tools['xyz.'+name] = tool('quartet',None)
                tools['z'] = tool('by_meta','list_sessions')
                meta = {'connectors':[dict(connectorId='by_meta',connectorName=' T eTHER ')]}
            servers = [dict(name='codex_apps',tools=tools,toolListMeta=meta,
                            toolsError='' if mode=='empty-error' else None)]
            if mode=='restart':
                local = {name:tool('local',name) for name in ['start_session','list_workspaces','list_session_changes','get_request_result']}
                servers.append(dict(name='tether',tools=local,toolsError='not a cloud connector'))
            reply(data=servers,nextCursor=None)
    elif method == 'thread/resume' and mode == 'conflict':
        error(-32000,'already has an active writer')
    elif method.startswith('thread/'):
        reply(thread=dict(id='native'))
    elif method in ('turn/start','turn/steer'):
        if method == 'turn/start':
            reply(turn=dict(id='t'))
            if mode == 'restart':
                send(method='turn/started',params=dict(threadId='native',turn=dict(id='t',status='inProgress')))
                continue
        else:
            reply(turnId='t')
        send(method='turn/completed',params=dict(threadId='native',turn=dict(id='t',status='completed')))
    else:
        raise AssertionError(method)
"#,
        );
        let mut req = request();
        req.workspace_path = dir.path().into();
        req.env
            .insert("CODEX_HOME".into(), dir.path().to_str().unwrap().into());
        req.env.insert("MODE".into(), mode.into());
        (dir, binary, req)
    }

    fn log(dir: &Path) -> Vec<Value> {
        fs::read_to_string(dir.join("log"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn run(binary: &Path, req: &RunnerRequest) -> Result<RunnerOutcome, RunnerError> {
        run_with_binary(binary, req, &RunnerControl::default(), &mut |_| Ok(()))
    }

    #[test]
    fn paginated_renamed_connector_is_disabled_on_all_thread_paths() {
        for (mode, expected) in [
            ("start", vec!["thread/start"]),
            ("resume", vec!["thread/resume"]),
            ("fork", vec!["thread/fork"]),
            ("conflict", vec!["thread/resume", "thread/fork"]),
        ] {
            let (dir, binary, mut req) = fixture(mode);
            if mode != "start" {
                req.external_session_id = Some("old".into());
            }
            if mode == "fork" {
                req.prompt = " /fork".into();
            }
            assert!(matches!(
                run(&binary, &req).unwrap(),
                RunnerOutcome::Completed { .. }
            ));
            let trace = log(dir.path());
            let processes: Vec<_> = trace.iter().filter(|m| m["argv"].is_array()).collect();
            assert_eq!(processes.len(), 2);
            assert_eq!(
                processes[1]["argv"],
                json!([
                    "app-server",
                    "--listen",
                    "stdio://",
                    "-c",
                    "apps.renamed-1.enabled=false"
                ])
            );
            let mut methods = vec![];
            for message in &trace {
                if let Some(method) = message["method"]
                    .as_str()
                    .filter(|m| m.starts_with("thread/"))
                {
                    methods.push(method);
                    assert_eq!(
                        message["params"]["config"]["apps"],
                        json!({"renamed-1":{"enabled":false,"omit_tools_from":["direct","deferred","code_mode"]}})
                    );
                }
            }
            assert_eq!(methods, expected);
        }
    }

    #[test]
    fn merges_connector_signatures_and_supports_legacy_only_when_both_methods_are_missing() {
        for mode in ["multi", "legacy"] {
            let (dir, binary, req) = fixture(mode);
            run(&binary, &req).unwrap();
            let trace = log(dir.path());
            let apps = &trace
                .iter()
                .find(|m| m["method"] == "thread/start")
                .unwrap()["params"]["config"]["apps"];
            if mode == "legacy" {
                assert!(apps.is_null());
            } else {
                assert_eq!(
                    apps.as_object().unwrap().keys().collect::<Vec<_>>(),
                    ["by_meta", "quartet", "renamed-1"]
                );
            }
        }
    }

    #[test]
    fn concurrent_cold_start_shares_one_probe_and_invalidates_on_home_changes() {
        let (dir, binary, req) = fixture("concurrent");
        let gate = std::sync::Barrier::new(4);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    gate.wait();
                    run(&binary, &req).unwrap();
                });
            }
        });
        let scans = || {
            log(dir.path())
                .iter()
                .filter(|m| m["method"] == "mcpServerStatus/list" && m["params"] == json!({}))
                .count()
        };
        assert_eq!(scans(), 1);
        for (index, file) in ["config.toml", "auth.json"].into_iter().enumerate() {
            fs::write(dir.path().join(file), "").unwrap();
            run(&binary, &req).unwrap();
            assert_eq!(scans(), index + 2);
        }
    }

    #[test]
    fn tools_error_blocks_dispatch_and_retries_after_recovery_without_a_new_stamp() {
        let (dir, binary, mut req) = fixture("start");
        run(&binary, &req).unwrap();
        let first = log(dir.path());
        assert!(first.iter().any(|msg| msg["method"] == "thread/start"
            && msg["params"]["config"]["apps"]["renamed-1"]["enabled"] == false));
        fs::write(dir.path().join("config.toml"), "# changed").unwrap();
        req.env.insert("MODE".into(), "tools-error".into());
        assert!(
            matches!(run(&binary, &req), Err(RunnerError::Runtime(msg)) if msg.contains("codex_apps.toolsError"))
        );
        let failed = log(dir.path());
        let attempt = &failed[first.len()..];
        assert!(attempt
            .iter()
            .any(|m| m["method"] == "mcpServerStatus/list"));
        assert!(!attempt
            .iter()
            .any(|m| matches!(m["method"].as_str(), Some("thread/start" | "turn/start"))));
        req.env.insert("MODE".into(), "start".into());
        run(&binary, &req).unwrap();
        let trace = log(dir.path());
        let recovery = &trace[failed.len()..];
        assert!(recovery
            .iter()
            .any(|m| m["method"] == "mcpServerStatus/list"));
        let thread = recovery
            .iter()
            .find(|m| m["method"] == "thread/start")
            .unwrap();
        assert_eq!(
            thread["params"]["config"]["apps"],
            json!({"renamed-1":{"enabled":false,"omit_tools_from":["direct","deferred","code_mode"]}})
        );
    }

    fn attach_config(req: &mut RunnerRequest, url: &str, authorization: &str) {
        let path = req.workspace_path.join("mcp.json");
        fs::write(
            &path,
            json!({"mcpServers":{"tether":{"url":url,"headers":{"Authorization":authorization}}}})
                .to_string(),
        )
        .unwrap();
        req.env
            .insert("TETHER_MCP_CONFIG".into(), path.to_str().unwrap().into());
    }

    #[test]
    fn invalid_runner_mcp_configs_do_not_mount_or_pass_a_bearer() {
        let (dir, binary, mut req) = fixture("start");
        for url in [
            "https://example.com/mcp",
            "http://example.com:123/mcp",
            "http://localhost:80@example.com:123/mcp",
            "http://127.0.0.1.evil:123/mcp",
            "http://[::1]:65536/mcp",
            "http://localhost/mcp",
        ] {
            attach_config(&mut req, url, "Bearer synthetic-runner-token");
            run(&binary, &req).unwrap();
        }
        attach_config(&mut req, "http://127.0.0.1:123/mcp", "Bearer ");
        run(&binary, &req).unwrap();
        for process in log(dir.path()).iter().filter(|m| m["argv"].is_array()) {
            assert!(!process["argv"].to_string().contains("mcp_servers"));
            assert_eq!(process["has_bearer"], false);
        }
    }

    #[test]
    fn restart_reaps_old_child_and_preserves_steer_until_real_turn() {
        let (dir, binary, mut req) = fixture("restart");
        attach_config(
            &mut req,
            "http://127.0.0.1:3456/mcp",
            "Bearer synthetic-runner-token",
        );
        let control = RunnerControl::default();
        control.push_steer(RunnerSteer {
            sender: "user".into(),
            prompt: "继续".into(),
            images: vec![],
        });
        let mut accepted = 0;
        run_with_binary(&binary, &req, &control, &mut |event| {
            assert!(control.turn_ended_at.get().is_none());
            if let RunnerEvent::SteerAccepted(steer) = event {
                assert_eq!(steer.prompt, "继续");
                accepted += 1;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(accepted, 1);
        assert!(control.turn_ended_at.get().is_some());
        let trace = log(dir.path());
        let processes: Vec<_> = trace.iter().filter(|m| m["argv"].is_array()).collect();
        assert_eq!(processes.len(), 3);
        assert!(!trace
            .iter()
            .any(|m| m.to_string().contains("synthetic-runner-token")));
        assert!(!processes[0]["argv"].to_string().contains("mcp_servers"));
        assert_eq!(processes[0]["has_bearer"], false);
        for process in &processes[1..] {
            assert_eq!(process["bearer_matches"], true);
            let args = process["argv"].as_array().unwrap();
            for arg in [
                r#"mcp_servers.tether.url="http://127.0.0.1:3456/mcp""#,
                r#"mcp_servers.tether.bearer_token_env_var="TETHER_MCP_BEARER_TOKEN""#,
                "mcp_servers.tether.enabled=true",
            ] {
                assert!(args
                    .windows(2)
                    .any(|pair| pair[0] == "-c" && pair[1] == arg));
            }
            assert!(!args.iter().any(|arg| arg == "apps.local.enabled=false"));
        }
        assert_eq!(
            trace.iter().filter(|m| m["method"] == "initialize").count(),
            3
        );
        assert_eq!(
            trace
                .iter()
                .filter(|m| m["method"] == "thread/start")
                .count(),
            1
        );
    }

    #[test]
    fn cancelling_restart_does_not_consume_pending_steer_or_end_a_turn() {
        let (dir, binary, req) = fixture("cancel");
        let control = RunnerControl::default();
        control.push_steer(RunnerSteer {
            sender: "user".into(),
            prompt: "继续".into(),
            images: vec![],
        });
        thread::scope(|scope| {
            let worker = scope.spawn(|| run_with_binary(&binary, &req, &control, &mut |_| Ok(())));
            let start = Instant::now();
            while !dir.path().join("waiting").exists() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            }
            control.cancellation().cancel();
            assert!(matches!(
                worker.join().unwrap().unwrap(),
                RunnerOutcome::Cancelled
            ));
        });
        assert_eq!(control.try_pop_steer().unwrap().prompt, "继续");
        assert!(control.turn_ended_at.get().is_none());
    }

    #[test]
    fn rejects_incomplete_or_unsafe_discovery_without_dispatching_threads() {
        for (mode, diagnostic) in [
            ("empty-error", "codex_apps.toolsError"),
            ("half", "app/installed"),
            ("partial", "mcpServerStatus/list"),
            ("stuck", "仍可调用"),
            ("error", "recheck failed"),
            ("_default", "配置键"),
            ("bad.key", "配置键"),
            ("bad=1", "配置键"),
            ("empty", "配置键"),
            ("timeout", "超时"),
        ] {
            let (dir, binary, req) = fixture(mode);
            let result = run(&binary, &req);
            assert!(
                matches!(&result, Err(RunnerError::Runtime(msg)) if msg.contains(diagnostic)),
                "{mode}: {result:?}"
            );
            for line in log(dir.path()) {
                assert!(!line["method"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("thread/")));
                if let Some(argv) = line["argv"].as_array() {
                    assert!(argv
                        .iter()
                        .skip(3)
                        .all(|arg| arg == "-c" || arg == "apps.renamed-1.enabled=false"));
                }
            }
        }
    }
}

#[test]
fn codex_structured_items_and_legacy_fallback() {
    let mut turn = CodexTurn {
        thread_id: "t".into(),
        ..Default::default()
    };
    let mut events = vec![];
    for (method, mut params) in [
        (
            "item/completed",
            json!({"item":{"type":"commandExecution","id":"c","command":"test","aggregatedOutput":"日志","exitCode":1,"env":{"key":"secret"}}}),
        ),
        (
            "item/completed",
            json!({"item":{"type":"fileChange","id":"e","changes":[{"path":"x","kind":{"type":"update"},"diff":"+x"}]}}),
        ),
        (
            "turn/plan/updated",
            json!({"plan":[{"step":"检查","status":"inProgress"}]}),
        ),
        (
            "item/started",
            json!({"item":{"type":"webSearch","query":"查询"}}),
        ),
        (
            "item/completed",
            json!({"item":{"type":"dynamicToolCall","id":"d","tool":"测试","kind":"future"}}),
        ),
    ] {
        params["threadId"] = json!("t");
        turn.on_notification(method, params, &mut |e| {
            if let RunnerEvent::Progress(k) = e {
                events.push(serde_json::to_value(k).unwrap());
            }
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(events[0]["call_id"], "c");
    assert_eq!(events[0]["content"][0]["output"], "日志");
    assert_eq!(events[0]["ok"], false);
    assert_eq!(events[1]["content"][0]["patch"], "+x");
    assert_eq!(events[1]["locations"][0]["path"], "x");
    assert_eq!(events[2]["entries"][0]["status"], "in_progress");
    assert_eq!(events[3]["kind"], "search");
    assert_eq!(events[4]["kind"], "other");
    assert!(!json!(events).to_string().contains("secret"));
}

#[test]
fn activity_from_tool_deltas_is_scoped_to_the_current_turn() {
    let mut turn = CodexTurn {
        thread_id: "thread".into(),
        turn_id: Some("active".into()),
        ..Default::default()
    };
    for (method, thread_id, turn_id, expected) in [
        (
            "item/commandExecution/outputDelta",
            "thread",
            "active",
            true,
        ),
        ("item/fileChange/outputDelta", "thread", "active", true),
        ("item/mcpToolCall/progress", "thread", "active", true),
        ("item/commandExecution/outputDelta", "thread", "old", false),
        ("item/fileChange/outputDelta", "other", "active", false),
        ("unrelated", "thread", "active", false),
    ] {
        let mut events = vec![];
        turn.on_notification(method,json!({"threadId":thread_id,"turnId":turn_id,"itemId":"i","delta":"输出","message":"检查中"}),&mut |event| {
            events.push(event);
            Ok(())
        }).unwrap();
        assert_eq!(events.len(), usize::from(expected));
        assert!(events.iter().all(|e| matches!(e, RunnerEvent::Activity)));
    }
}
