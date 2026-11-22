use super::*;
use crate::{runners::request, ImageAttachment};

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
    let (send, output) = mpsc::channel();
    for line in script.lines().filter(|line| !line.is_empty()) {
        send.send(Ok(line.into())).unwrap();
    }
    drop(send);
    let mut input = Vec::new();
    let mut events = Vec::new();
    let result = run_rpc(
        request,
        &BTreeMap::new(),
        &mut input,
        output,
        &CancellationToken::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    );
    let messages = input
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    (result, messages, events)
}

#[test]
fn new_session_sends_native_image_and_streams_text_thoughts_and_tool_results() {
    let directory = tempfile::tempdir().unwrap();
    let mut request = image_request(directory.path());
    request.access_mode = AccessMode::AutoExecute;
    let (outcome, messages, events) = scripted_rpc(
        &request,
        r#"
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"native-acp"}}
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
        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text: thought }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: first }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name: edit, summary: title, ok: None }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name: edited, summary: done, ok: Some(true) }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { summary: failing, ok: None, .. }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { summary: failed, ok: Some(false), .. }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: second }),
    ] if id == "native-acp" && thought == "查看截图" && first == "已看到" && second == "图片。"
        && edit == "edit" && edit == edited && title == "更新 README" && title == done
        && failing == "更新失败的目标" && failed == failing));
    assert_eq!(
        messages,
        [
            json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{
                "protocolVersion":1, "clientCapabilities":{},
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
            RunnerEvent::ResolvedOptions {model: Some(model), thinking_level: Some(level)}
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
        RunnerEvent::ResolvedOptions {model: Some(previous), thinking_level: None},
        RunnerEvent::ResolvedOptions {model: Some(model), thinking_level: Some(level)}
    ] if previous == "active-model" && model == "new-model" && level == "low"));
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
    assert!(matches!(&events[..], [RunnerEvent::ExternalSessionId(id)] if id == "existing"));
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
fn sends_cancel_notification_and_waits_for_the_cli_to_finish() {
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
[ "$*" = 'acp --stdio --sandbox' ]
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
printf '%s\n' '{"id":6,"result":{"stopReason":"cancelled"}}'
"#,
    );
    let token = CancellationToken::default();
    let result = run(&binary, &request, &BTreeMap::new(), &token, &mut |event| {
        if matches!(
            event,
            RunnerEvent::Progress(SessionEventKind::ThoughtDelta { .. })
        ) {
            token.cancel();
        }
        Ok(())
    })
    .unwrap();
    assert!(matches!(result, RunnerOutcome::Cancelled));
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
