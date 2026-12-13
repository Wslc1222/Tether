use super::*;

#[test]
fn model_probe_retries_and_atomically_replaces_the_previous_cache() {
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("agy");
    let cache = directory.path().join("agy-models.json");
    fs::write(&cache, r#"["old"]"#).unwrap();

    for first in [None, Some(Vec::new())] {
        let mut replies = [first, Some(vec!["flash".into(), "pro".into()])].into_iter();
        let ids = detect_model_ids(Some(&binary), Some(&cache), |path| {
            assert_eq!(path, binary);
            replies.next().expect("最多探测两次")
        });
        assert!(replies.next().is_none());
        assert_eq!(ids, ["flash", "pro"]);
        assert_eq!(fs::read_to_string(&cache).unwrap(), r#"["flash","pro"]"#);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}

#[test]
fn model_probe_uses_cache_only_when_the_binary_is_available_and_both_attempts_fail() {
    let directory = tempfile::tempdir().unwrap();
    let binary = directory.path().join("agy");
    let cache = directory.path().join("agy-models.json");
    fs::write(&cache, r#"["cached"]"#).unwrap();
    let mut calls = 0;
    let ids = detect_model_ids(Some(&binary), Some(&cache), |_| {
        calls += 1;
        None
    });
    assert_eq!(calls, 2);
    assert_eq!(ids, ["cached"]);
    assert_eq!(fs::read_to_string(&cache).unwrap(), r#"["cached"]"#);

    let ids = detect_model_ids(None, Some(&cache), |_| panic!("没有 CLI 时不得探测"));
    assert!(ids.is_empty());
}

#[test]
fn model_output_accepts_a_pretty_printed_json_payload_after_prologue() {
    let output = br#"Fetching available models...
{
  "command": {
    "data": { "models": [{ "id": "flash" }, { "id": "pro" }] }
  }
}
Done."#;
    assert_eq!(parse_model_output(output).unwrap(), ["flash", "pro"]);
}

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
fn terminal_handoff_quotes_the_native_session_id() {
    assert_eq!(
        AgyRunner::default()
            .terminal_handoff_command("id's")
            .unwrap(),
        "agy --conversation 'id'\\''s'"
    );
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
fn model_probe_uses_null_stdin_and_bounds_detection_time() {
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
}

#[test]
fn account_usage_parses_grouped_buckets_orders_short_window_first_and_ignores_epoch_reset() {
    let output = br#"Fetching usage...
{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t85%\t2026-12-07T06:41:12Z\n","command":{"name":"usage","data":{"groups":[
  {"name":"Gemini Models","buckets":[
    {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.85,"reset_time":"2026-12-07T06:41:12Z"},
    {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.95,"reset_time":"2026-12-01T07:34:17Z"}
  ]},
  {"name":"Claude and GPT models","buckets":[
    {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.0,"reset_time":"2026-12-07T06:41:12Z"},
    {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1.0,"reset_time":"1970-01-01T00:00:00Z"}
  ]}
]}}}"#;

    let info = account::parse_usage_output(output).unwrap();
    assert_eq!(info.runner_id, "agy");
    assert_eq!(info.state, crate::AccountState::Ok);
    assert!(info.plan.is_none());
    assert_eq!(info.limits.len(), 4);

    assert_eq!(info.limits[0].id, "gemini-5h");
    assert_eq!(info.limits[0].label, "Gemini · 5 小时");
    assert_eq!(info.limits[0].window_minutes, Some(300));
    assert!((info.limits[0].used_percent.unwrap() - 5.0).abs() < 1e-6);
    assert_eq!(
        info.limits[0].resets_at_ms,
        account::parse_rfc3339_utc_ms("2026-12-01T07:34:17Z")
    );
    assert!(!info.limits[0].reached);

    assert_eq!(info.limits[1].id, "gemini-weekly");
    assert_eq!(info.limits[1].label, "Gemini · 7 天");
    assert_eq!(info.limits[1].window_minutes, Some(10_080));
    assert!((info.limits[1].used_percent.unwrap() - 15.0).abs() < 1e-6);

    assert_eq!(info.limits[2].id, "3p-5h");
    assert_eq!(info.limits[2].label, "Claude / GPT · 5 小时");
    assert!((info.limits[2].used_percent.unwrap() - 0.0).abs() < 1e-6);
    assert_eq!(info.limits[2].resets_at_ms, None);
    assert!(!info.limits[2].reached);

    assert_eq!(info.limits[3].id, "3p-weekly");
    assert_eq!(info.limits[3].label, "Claude / GPT · 7 天");
    assert!((info.limits[3].used_percent.unwrap() - 100.0).abs() < 1e-6);
    assert!(info.limits[3].reached);
}

#[test]
fn account_usage_falls_back_to_tab_separated_response_and_detects_signed_out() {
    let tsv = br#"{"status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t80%\t2026-12-07T06:41:12Z\nGemini Models\tFive Hour Limit Remaining\t60%\t2026-12-01T07:34:17Z\n"}"#;
    let info = account::parse_usage_output(tsv).unwrap();
    assert_eq!(info.state, crate::AccountState::Ok);
    assert_eq!(info.limits.len(), 2);
    assert_eq!(info.limits[0].label, "5 小时");
    assert!((info.limits[0].used_percent.unwrap() - 40.0).abs() < 1e-6);
    assert_eq!(info.limits[1].label, "7 天");
    assert!((info.limits[1].used_percent.unwrap() - 20.0).abs() < 1e-6);

    let signed_out = br#"{"status":"ERROR","error":"User is not authenticated. Please sign in."}"#;
    let info = account::parse_usage_output(signed_out).unwrap();
    assert_eq!(info.state, crate::AccountState::SignedOut);
}

#[test]
fn rfc3339_parser_handles_utc_fraction_offset_leap_day_and_invalid_inputs() {
    assert_eq!(account::parse_rfc3339_utc_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        account::parse_rfc3339_utc_ms("2024-02-29T00:00:00.250Z"),
        Some(1_709_164_800_250)
    );
    assert_eq!(
        account::parse_rfc3339_utc_ms("2026-12-07T14:41:12+08:00"),
        account::parse_rfc3339_utc_ms("2026-12-07T06:41:12Z")
    );
    assert_eq!(account::parse_rfc3339_utc_ms("2025-02-29T00:00:00Z"), None);
    assert_eq!(account::parse_rfc3339_utc_ms("not-a-timestamp"), None);
}

#[cfg(unix)]
#[test]
fn account_probe_invokes_headless_usage_with_null_stdin_and_bounds_timeout() {
    use super::super::executable;

    let directory = tempfile::tempdir().unwrap();
    let binary = executable(
        directory.path(),
        "agy-usage-fixture",
        r#"#!/bin/sh
if IFS= read -r input; then exit 9; fi
[ "$NO_PROXY" = "$no_proxy" ] || exit 6
[ "$AGY_CLI_DISABLE_AUTO_UPDATE" = true ] || exit 8
[ "$1" = "-p" ] && [ "$2" = "/usage" ] && [ "$3" = "--output-format" ] && [ "$4" = "json" ] || exit 7
printf '%s\n' '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.9,"reset_time":"2026-12-01T07:34:17Z"}]}]}}}'
"#,
    );
    let info = account::probe_with_binary(&binary, Duration::from_secs(2));
    assert_eq!(info.state, crate::AccountState::Ok);
    assert_eq!(info.limits.len(), 1);
    assert!((info.limits[0].used_percent.unwrap() - 10.0).abs() < 1e-6);

    let slow = executable(
        directory.path(),
        "slow-usage-agy",
        "#!/bin/sh\nsleep 10 & wait\n",
    );
    let now = Instant::now();
    let timeout_info = account::probe_with_binary(&slow, Duration::from_millis(30));
    assert_eq!(timeout_info.state, crate::AccountState::Error);
    assert_eq!(
        timeout_info.message.as_deref(),
        Some("获取 Antigravity 额度超时")
    );
    assert!(now.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn print_mode_uses_stdin_and_noninteractive_plan_options() {
    let directory = tempfile::tempdir().unwrap();
    let binary = super::super::executable(
        directory.path(),
        "agy",
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > args
cat > prompt
echo "标题 $TEST_MARK"
"#,
    );
    let request = super::super::completion_request(directory.path());
    let result =
        complete_text_with_binary(&binary, request.clone(), &CancellationToken::default()).unwrap();
    assert_eq!(result.text.trim(), "标题 ok");
    assert_eq!(result.model, request.model);
    assert_eq!(
        fs::read_to_string(directory.path().join("prompt")).unwrap(),
        request.prompt
    );
    let args = fs::read_to_string(directory.path().join("args")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "--print",
            "--output-format",
            "text",
            "--mode",
            "plan",
            "--sandbox",
            "--disable-slash-commands",
            "--settings",
            r#"{"toolPermission":"strict"}"#,
            "--print-timeout",
            "5000ms",
            "--model",
            "test-model",
            "--effort",
            "low",
        ]
    );
}

#[cfg(unix)]
#[test]
fn print_timeout_closes_blocked_pipes_and_kills_descendants() {
    let directory = tempfile::tempdir().unwrap();
    let binary = super::super::executable(directory.path(), "agy", "#!/bin/sh\nsleep 10 & wait\n");
    let mut request = super::super::completion_request(directory.path());
    request.prompt = "x".repeat(1024 * 1024);
    request.timeout = Duration::from_millis(150);
    let start = Instant::now();
    let token = CancellationToken::default();
    let error = complete_text_with_binary(&binary, request, &token).unwrap_err();
    assert!(token.is_cancelled());
    assert!(error.to_string().contains("超时"));
    assert!(start.elapsed() < Duration::from_secs(3));
}
