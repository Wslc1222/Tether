use super::{super::request, *};

#[test]
fn falls_back_to_default_efforts_only_when_no_models_were_detected() {
    let options = model_options(&[], None);
    assert!(options.detected_models.is_empty());
    assert!(options.model_thinking_levels.is_empty());
    assert_eq!(options.thinking_levels, EFFORTS);

    let options = model_options(&["fixed-max".into(), "fixed-max".into()], None);
    assert_eq!(options.detected_models, ["fixed-max"]);
    assert!(options.model_thinking_levels["fixed-max"].is_empty());
    assert!(options.thinking_levels.is_empty());
    assert_eq!(options.default_model.as_deref(), Some("fixed-max"));
    assert_eq!(options.default_thinking_level, None);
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
        AgyRunner::default()
            .terminal_handoff_command("id's")
            .unwrap(),
        "agy --conversation 'id'\\''s'"
    );
}

#[test]
fn omits_effort_for_model_ids_with_an_embedded_effort() {
    let mut request = request();
    request.thinking_level = Some("low".into());
    for effort in EFFORTS {
        let model = format!("gemini-3.8-flash-{effort}");
        request.model = Some(model.clone());
        let command = prompt_command(Path::new("/bin/agy"), &request);
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(&args[args.len() - 2..], ["--model", model.as_str()]);
        assert!(!command.get_args().any(|arg| arg == "--effort"));
    }
}

#[test]
fn decodes_streamed_response_thoughts_and_tool_lifecycle() {
    // init、step_update 与 result 的封装来自 headless 协议。
    let stream = r#"
{"event":"init","conversation_id":"agy-session","init":{"cwd":"/work","permission_mode":"request-review","model":"active-model-high"}}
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
        &BTreeMap::new(),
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
        RunnerEvent::ResolvedOptions { model: Some(model), thinking_level: Some(level) },
        RunnerEvent::Progress(SessionEventKind::ThoughtDelta { text: thought }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { ok: None, .. }),
        RunnerEvent::Progress(SessionEventKind::ToolCall { tool_name, summary, ok: Some(true) }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: first }),
        RunnerEvent::Progress(SessionEventKind::AssistantDelta { text: second }),
    ] if id == "agy-session" && model == "active-model" && level == "high"
        && thought == "先检查文件" && tool_name == "run_command"
        && summary == "pwd" && first == "核对" && second == "完成。"));
}

#[test]
fn consumes_final_only_text_and_handles_failure_cancellation_and_missing_result() {
    let output = br#"{"event":"result","result":{"session_id":"alternate","status":"SUCCESS","response":"final only"}}"#;
    let mut events = Vec::new();
    let token = CancellationToken::default();
    read_stream(&output[..], &BTreeMap::new(), &token, &mut |event| {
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
        read_stream(error.as_bytes(), &BTreeMap::new(), &token, &mut |_| Ok(())),
        Err(RunnerError::Runtime(message)) if message == "模型不可用"
    ));
    let interrupted =
        br#"{"event":"result","result":{"status":"ERROR","finished_reason":"interrupted"}}"#;
    assert!(matches!(
        read_stream(&interrupted[..], &BTreeMap::new(), &token, &mut |_| Ok(())).unwrap(),
        RunnerOutcome::Cancelled
    ));
    assert!(read_stream(
        &b"{\"event\":\"init\"}"[..],
        &BTreeMap::new(),
        &token,
        &mut |_| Ok(())
    )
    .is_err());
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

#[test]
fn groups_twenty_three_flat_model_entries_into_nine_choices() {
    // 用已知模型和展平结构构造目录，覆盖交错排列和不同的档位集合。
    let output = br#"{"command":{"data":{"models":[
        {"id":"gemini-4-neon-high"},
        {"id":"gemini-4-argon-medium"},
        {"id":"gemini-4-neon-xhigh"},
        {"id":"gemini-4-neon-medium"},
        {"id":"gemini-4-neon-low"},
        {"id":"gemini-4-argon-high"},
        {"id":"gemini-4-argon-low"},
        {"id":"gemini-4-argon-xhigh"},
        {"id":"gemini-4-hydrogen-high"},
        {"id":"gemini-4-hydrogen-low"},
        {"id":"gemini-4-hydrogen-medium"},
        {"id":"gemini-pro-orchestrator-neon"},
        {"id":"gemini-pro-orchestrator-g1-pro"},
        {"id":"gemini-3.8-flash-high"},
        {"id":"gemini-3.8-flash-low"},
        {"id":"gemini-3.8-flash-medium"},
        {"id":"claude-opus-5-5-low"},
        {"id":"claude-opus-5-5-medium"},
        {"id":"claude-opus-5-5-high"},
        {"id":"claude-sonnet-5-5-high"},
        {"id":"claude-sonnet-5-5-medium"},
        {"id":"claude-sonnet-5-5-low"},
        {"id":"gpt-oss-120b-medium"}
    ]}}}"#;
    let models = parse_model_output(output).unwrap();
    assert_eq!(models.len(), 23);
    let options = model_options(&models, None);
    assert_eq!(options.default_model.as_deref(), Some("gemini-4-neon"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("high"));
    let standard = ["low", "medium", "high"].as_slice();
    let extended = ["low", "medium", "high", "xhigh"].as_slice();
    let expected = [
        ("gemini-4-neon", extended),
        ("gemini-4-argon", extended),
        ("gemini-4-hydrogen", standard),
        ("gemini-pro-orchestrator-neon", &[]),
        ("gemini-pro-orchestrator-g1-pro", &[]),
        ("gemini-3.8-flash", standard),
        ("claude-opus-5-5", standard),
        ("claude-sonnet-5-5", standard),
        ("gpt-oss-120b-medium", &[]),
    ];
    assert_eq!(options.detected_models, expected.map(|(model, _)| model));
    assert_eq!(options.model_thinking_levels.len(), 9);
    for (model, levels) in expected {
        assert_eq!(options.model_thinking_levels[model], levels, "{model}");
    }
    assert_eq!(options.thinking_levels, extended);
}

#[test]
fn configured_model_takes_precedence_over_the_first_catalog_entry() {
    let directory = tempfile::tempdir().unwrap();
    let settings = directory.path().join("settings.json");
    fs::write(&settings, r#"{"model":"active-model-low"}"#).unwrap();
    let ids = ["active-model-high".into(), "active-model-low".into()];
    let options = model_options(&ids, Some(&settings));
    assert_eq!(options.default_model.as_deref(), Some("active-model"));
    assert_eq!(options.default_thinking_level.as_deref(), Some("low"));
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
        read_stream(output, &BTreeMap::new(), &token, &mut |_| Ok(())).unwrap(),
        RunnerOutcome::Completed { .. }
    ));
    assert!(process
        .wait_for_exit(Duration::from_secs(1))
        .unwrap()
        .unwrap()
        .success());
}
