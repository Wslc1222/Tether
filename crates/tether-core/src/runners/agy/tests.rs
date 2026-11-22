use super::{super::request, *};

#[test]
fn reports_supported_thinking_levels() {
    assert_eq!(
        AgyRunner.detect().thinking_levels,
        ["low", "medium", "high", "xhigh", "max"]
    );
}

#[test]
fn supplies_prompt_mode_model_effort_and_native_resume_arguments() {
    let mut request = request();
    let binary = Path::new("/bin/agy");
    let initial = prompt_command(binary, &request);
    assert_eq!(
        initial.get_current_dir(),
        Some(request.workspace_path.as_path())
    );
    assert_eq!(
        initial.get_args().collect::<Vec<_>>(),
        [
            "-p",
            &request.prompt,
            "--output-format",
            "stream-json",
            "--mode",
            "plan",
            "--sandbox",
            "--model",
            "test-model",
            "--effort",
            "high"
        ]
    );
    request.access_mode = AccessMode::AutoExecute;
    request.external_session_id = Some("cli-session".into());
    request.model = None;
    request.thinking_level = None;
    assert_eq!(
        prompt_command(binary, &request)
            .get_args()
            .collect::<Vec<_>>(),
        [
            "-p",
            &request.prompt,
            "--output-format",
            "stream-json",
            "--mode",
            "auto",
            "--sandbox",
            "--conversation",
            "cli-session"
        ]
    );
    assert_eq!(
        AgyRunner.terminal_handoff_command("id's").unwrap(),
        "agy --conversation 'id'\\''s'"
    );
}

#[test]
fn decodes_streamed_response_thoughts_and_tool_lifecycle() {
    // init、step_update 与 result 的封装来自 headless 协议。
    let stream = r#"
{"event":"init","conversation_id":"agy-session","init":{"cwd":"/work","permission_mode":"request-review"}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":0,"state":"DONE","step_type":"user_input"}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":1,"state":"ACTIVE","step_type":"thinking","text_delta":"先检查文件"}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"pwd"}}}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command"}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"pwd"},"output":"/work\n"}}}
future CLI banner
{"event":"future","data":{"example":true}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"核对"}}
{"event":"step_update","step_update":{"conversation_id":"agy-session","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"完成。"}}
{"event":"result","result":{"conversation_id":"agy-session","status":"SUCCESS","response":"核对完成。","num_turns":1}}
"#;
    let mut events = Vec::new();
    let result = read_stream(
        stream.as_bytes(),
        &CancellationToken::default(),
        &mut |event| {
            events.push(event);
            Ok(())
        },
    )
    .unwrap();
    assert!(matches!(result, RunnerOutcome::Completed { .. }));
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(id),
        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text: thought }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { ok: None, .. }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name, summary, ok: Some(true) }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: first }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: second }),
    ] if id == "agy-session" && thought == "先检查文件" && tool_name == "run_command"
        && summary == "pwd" && first == "核对" && second == "完成。"));
}

#[test]
fn consumes_final_only_text_and_handles_failure_cancellation_and_missing_result() {
    let output = br#"{"event":"result","result":{"session_id":"alternate","status":"SUCCESS","response":"final only"}}"#;
    let mut events = Vec::new();
    let token = CancellationToken::default();
    read_stream(&output[..], &token, &mut |event| {
        events.push(event);
        Ok(())
    })
    .unwrap();
    assert!(matches!(&events[..], [
        RunnerEvent::ExternalSessionId(id),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text }),
    ] if id == "alternate" && text == "final only"));

    let error = r#"{"event":"result","result":{"status":"ERROR","error":"模型不可用"}}"#;
    assert!(matches!(
        read_stream(error.as_bytes(), &token, &mut |_| Ok(())),
        Err(RunnerError::Runtime(message)) if message == "模型不可用"
    ));
    let interrupted =
        br#"{"event":"result","result":{"status":"ERROR","finished_reason":"interrupted"}}"#;
    assert!(matches!(
        read_stream(&interrupted[..], &token, &mut |_| Ok(())).unwrap(),
        RunnerOutcome::Cancelled
    ));
    assert!(read_stream(&b"{\"event\":\"init\"}"[..], &token, &mut |_| Ok(())).is_err());
}

#[test]
fn parses_model_ids_from_json_and_tab_separated_response() {
    let structured = br#"{
        "command": {"data": {"models": [{"id": "flash"}, {"id": ""}, {"label": "Unknown"}, {"id": "pro"}]}},
        "response": "fallback\tFallback"
    }"#;
    assert_eq!(parse_model_output(structured).unwrap(), ["flash", "pro"]);

    let prefixed = br#"Loading model catalog...
{"status":"loading"}
{"response":"flash\tGemini Flash\n\npro\tGemini Pro"}
"#;
    assert_eq!(parse_model_output(prefixed).unwrap(), ["flash", "pro"]);
    assert!(parse_model_output(b"Loading model catalog...").is_none());
}

#[cfg(unix)]
#[test]
fn model_probe_allows_a_response_after_two_seconds() {
    use super::super::executable;

    let directory = tempfile::tempdir().unwrap();
    let binary = executable(
        directory.path(),
        "slow-models-agy",
        r#"#!/bin/sh
sleep 3
printf '%s\n' '{"command":{"data":{"models":[{"id":"slow-model"}]}}}'
"#,
    );
    assert_eq!(
        probe_models(&binary, MODEL_PROBE_TIMEOUT).unwrap(),
        ["slow-model"]
    );
}

#[cfg(unix)]
#[test]
fn uses_null_stdin_for_print_and_bounds_model_detection() {
    use super::super::executable;

    let directory = tempfile::tempdir().unwrap();
    let binary = executable(
        directory.path(),
        "agy-fixture",
        r#"#!/bin/sh
if IFS= read -r input; then exit 9; fi
[ "$NO_PROXY" = "$no_proxy" ] || exit 6
for host in 127.0.0.1 localhost ::1; do
    case ",$NO_PROXY," in
        *,"$host",*) ;;
        *) exit 6 ;;
    esac
done
case "$1" in
    --output-format)
        [ "$2" = json ] && [ "$3" = models ] && [ "$AGY_CLI_DISABLE_AUTO_UPDATE" = true ] || exit 8
        printf '%s\n' '{"status":"SUCCESS","command":{"name":"models","data":{"models":[{"id":"gemini-3.8-flash","label":"Gemini Flash"}]}}}'
        ;;
    -p)
        printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"test result"}}'
        ;;
    *)
        exit 7
        ;;
esac
"#,
    );
    assert_eq!(
        probe_models(&binary, Duration::from_secs(2)).unwrap(),
        ["gemini-3.8-flash"]
    );
    let slow = executable(directory.path(), "slow-agy", "#!/bin/sh\nsleep 10 & wait\n");
    let now = Instant::now();
    assert!(probe_models(&slow, Duration::from_millis(30)).is_none());
    assert!(now.elapsed() < Duration::from_secs(2));

    let mut request = request();
    request.workspace_path = directory.path().to_owned();
    let token = CancellationToken::default();
    let mut process = CliProcess::spawn(prompt_command(&binary, &request), &token, Duration::ZERO)
        .unwrap()
        .unwrap();
    let output = BufReader::new(process.stdout.as_mut().unwrap());
    assert!(matches!(
        read_stream(output, &token, &mut |_| Ok(())).unwrap(),
        RunnerOutcome::Completed { .. }
    ));
    assert!(process
        .wait_for_exit(Duration::from_secs(1))
        .unwrap()
        .unwrap()
        .success());
}
