//! 引擎级测试：在隔离的夹具家目录中验证各平台汇总口径一致与缓存保留，并对本机真实数据做一致性与耗时检查

use super::antigravity::fixture::{write_conv, Gen};
use super::{grok, minimax, zcode, RefreshScope, UsageEngine, PLATFORMS};
use crate::models::{
    DashboardSnapshot, DashboardViewSnapshot, DetailPlatform, PlatformDayBucket, SummaryDailyRow,
};
use crate::pricing::{AppPreferences, PricingTable};
use chrono::{Local, TimeZone};
use rusqlite::{params, Connection};
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// 夹具基准时刻：2026-12-05T04:00:00Z
const T0: i64 = 1_796_443_200_000;

fn day_bucket<'a>(row: &'a SummaryDailyRow, platform: &str) -> &'a PlatformDayBucket {
    match platform {
        "antigravity" => &row.antigravity,
        "claude" => &row.claude,
        "codex" => &row.codex,
        "dsh" => &row.dsh,
        "grok" => &row.grok,
        "kimi" => &row.kimi,
        "minimax" => &row.minimax,
        "zcode" => &row.zcode,
        _ => unreachable!("未知平台 ID：{platform}"),
    }
}

/// 专项页 usage 的总请求数、总 Token 与速度样本（输出 Token, 耗时毫秒）
macro_rules! usage_totals {
    ($rows:expr) => {
        $rows.iter().fold((0u64, 0u64, (0u64, 0u64)), |acc, u| {
            let (out, ms) = u.tps_sample();
            (
                acc.0 + u.reqs(),
                acc.1 + u.total_tokens(),
                (acc.2 .0 + out, acc.2 .1 + ms),
            )
        })
    };
}

fn detail_usage_totals(snap: &DashboardSnapshot, platform: &str) -> (u64, u64, (u64, u64)) {
    match platform {
        "antigravity" => usage_totals!(snap.antigravity.usage),
        "claude" => usage_totals!(snap.claude.usage),
        "codex" => usage_totals!(snap.codex.usage),
        "dsh" => usage_totals!(snap.dsh.usage),
        "grok" => usage_totals!(snap.grok.usage),
        "kimi" => usage_totals!(snap.kimi.usage),
        "minimax" => usage_totals!(snap.minimax.usage),
        "zcode" => usage_totals!(snap.zcode.usage),
        _ => unreachable!("未知平台 ID：{platform}"),
    }
}

fn daily_tokens(snap: &DashboardSnapshot, platform: &str) -> u64 {
    snap.summary
        .daily
        .iter()
        .map(|r| day_bucket(r, platform).total_tokens())
        .sum()
}

fn daily_requests(snap: &DashboardSnapshot, platform: &str) -> u64 {
    snap.summary
        .daily
        .iter()
        .map(|r| day_bucket(r, platform).n)
        .sum()
}

/// 校验每个平台的总览按日、模型账单 `models["all"]` 与专项页 usage 三处请求数、Token 与速度样本一致
fn assert_snapshot_consistent(snap: &DashboardSnapshot) {
    for p in &PLATFORMS {
        let daily_reqs = daily_requests(snap, p.id);
        let model_reqs: u64 = snap.summary.models["all"]
            .iter()
            .filter(|m| m.platform == p.id)
            .map(|m| m.n)
            .sum();
        let (detail_reqs, detail_tok, detail_tps) = detail_usage_totals(snap, p.id);
        assert_eq!(
            daily_reqs, detail_reqs,
            "{}：总览按日请求数与专项页不一致",
            p.name
        );
        assert_eq!(
            daily_reqs, model_reqs,
            "{}：总览按日请求数与模型账单不一致",
            p.name
        );
        let daily = daily_tokens(snap, p.id);
        let (model_tok, model_tps) = snap.summary.models["all"]
            .iter()
            .filter(|m| m.platform == p.id)
            .fold((0u64, (0u64, 0u64)), |acc, m| {
                (
                    acc.0 + m.r#in + m.cr + m.cw + m.out,
                    (acc.1 .0 + m.tps_out, acc.1 .1 + m.tps_ms),
                )
            });
        assert_eq!(
            daily, detail_tok,
            "{}：总览按日 Token 与专项页不一致",
            p.name
        );
        assert_eq!(
            daily, model_tok,
            "{}：总览按日 Token 与模型账单不一致",
            p.name
        );
        assert_eq!(detail_tps, model_tps, "{}：速度样本不一致", p.name);
    }
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn write_jsonl(path: &Path, lines: &[serde_json::Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    fs::write(path, body).unwrap();
}

fn write_antigravity(home: &Path) {
    let conv_dir = home.join(".gemini/antigravity/conversations");
    let workspace = format!("file://{}", home.join("work/app").display());
    let ts = T0 / 1000 + 3_600;
    let shared = Gen {
        step: 0,
        packed_step: true,
        model: "Gemini 4 Carbon (High)",
        input: 1000,
        cache_read: 4000,
        output: 300,
        mid: Some(&[0xab, 0xcd]),
        ttft_ms: Some(1500),
        decode_ms: Some(2000),
    };
    write_conv(&conv_dir.join("c1.db"), &workspace, &[(0, ts)], &[shared]);
    // 分叉出的会话会带上父会话已有的生成记录，按消息 ID 只计一次
    write_conv(
        &conv_dir.join("c2.db"),
        &workspace,
        &[(0, ts), (1, ts + 60)],
        &[
            shared,
            Gen {
                step: 1,
                packed_step: false,
                model: "Claude Opus 5.5",
                input: 100,
                cache_read: 0,
                output: 50,
                mid: None,
                ttft_ms: None,
                decode_ms: None,
            },
        ],
    );
    write_jsonl(
        &home.join(".gemini/antigravity/brain/c1/.system_generated/logs/transcript.jsonl"),
        &[json!({
            "created_at": iso(T0 + 3_600_000), "source": "USER_EXPLICIT", "type": "USER_INPUT",
            "content": "<USER_REQUEST>改样式</USER_REQUEST>"
        })],
    );
}

fn write_claude(home: &Path) -> PathBuf {
    let cwd = home.join("work/app").to_string_lossy().into_owned();
    let assistant = json!({
        "type": "assistant", "uuid": "a1", "sessionId": "sess-cl", "cwd": cwd,
        "timestamp": iso(T0 + 5_000), "requestId": "req1",
        "message": {
            "id": "msg1", "model": "claude-opus-5-5",
            "usage": {
                "input_tokens": 1000, "cache_read_input_tokens": 5000,
                "cache_creation_input_tokens": 2000,
                "cache_creation": {"ephemeral_5m_input_tokens": 2000, "ephemeral_1h_input_tokens": 0},
                "output_tokens": 300
            },
            "content": [{"type": "tool_use", "name": "Read"}]
        }
    });
    let dir = home.join(".claude/projects/-work-app");
    // 同一 requestId 与 message.id 的流式重复行只计一次
    write_jsonl(
        &dir.join("sess-cl.jsonl"),
        &[
            json!({
                "type": "user", "uuid": "u1", "sessionId": "sess-cl", "cwd": cwd,
                "timestamp": iso(T0), "message": {"role": "user", "content": "修复登录"}
            }),
            assistant.clone(),
            assistant,
        ],
    );
    dir
}

fn write_codex(home: &Path) {
    let cwd = home.join("work/app").to_string_lossy().into_owned();
    let t = T0 + 600_000;
    let lines = [
        json!({"timestamp": iso(t), "type": "session_meta", "payload": {"cwd": cwd, "originator": "codex_cli_rs"}}),
        json!({"timestamp": iso(t + 100), "type": "turn_context", "payload": {"model": "gpt-5.6-sol", "effort": "high"}}),
        json!({"timestamp": iso(t + 1_000), "type": "event_msg", "payload": {"type": "task_started"}}),
        json!({"timestamp": iso(t + 1_000), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "补测试"}]}}),
        json!({"timestamp": iso(t + 4_000), "type": "response_item", "payload": {"type": "function_call", "name": "shell"}}),
        json!({"timestamp": iso(t + 4_500), "type": "event_msg", "payload": {"type": "token_count", "info": {
            "total_token_usage": {"total_tokens": 2600},
            "last_token_usage": {"input_tokens": 2000, "cached_input_tokens": 1500, "output_tokens": 600}
        }}}),
    ];
    // 归档过渡期同一会话在两个目录各有一份，只计 sessions 下的那份
    write_jsonl(
        &home.join(".codex/sessions/2026/12/05/rollout-cx1.jsonl"),
        &lines,
    );
    write_jsonl(
        &home.join(".codex/archived_sessions/rollout-cx1.jsonl"),
        &lines,
    );
    // 自动安全审查子线程（codex-auto-review）仅记录事件次数，不计入 Token、请求、模型账单与会话数
    write_jsonl(
        &home.join(".codex/sessions/2026/12/05/rollout-cx-ar.jsonl"),
        &[
            json!({"timestamp": iso(t + 5_000), "type": "session_meta", "payload": {"cwd": cwd, "thread_source": "guardian_review"}}),
            json!({"timestamp": iso(t + 5_100), "type": "turn_context", "payload": {"model": "codex-auto-review"}}),
            json!({"timestamp": iso(t + 5_200), "type": "event_msg", "payload": {"type": "task_started"}}),
            json!({"timestamp": iso(t + 5_300), "type": "response_item", "payload": {"type": "function_call", "name": "exec"}}),
            json!({"timestamp": iso(t + 5_400), "type": "compacted"}),
            json!({"timestamp": iso(t + 5_500), "type": "event_msg", "payload": {"type": "turn_aborted"}}),
            json!({"timestamp": iso(t + 5_600), "type": "token_usage_record", "payload": {
                "response_id": "resp-ar-1",
                "model": "codex-auto-review",
                "usage": {"input_tokens": 15000, "cached_input_tokens": 0, "output_tokens": 200}
            }}),
        ],
    );
}

fn write_dsh(home: &Path) {
    let cwd = home.join("work/api").to_string_lossy().into_owned();
    let t = T0 + 1_200_000;
    write_jsonl(
        &home.join(".dsh/sessions/ds1/events.jsonl"),
        &[
            json!({"type": "session", "id": "ds1", "cwd": cwd, "createdAt": t}),
            json!({"type": "user/message", "time": t + 100, "data": {"source": {"kind": "user"}, "content": [{"type": "text", "text": "查接口"}]}}),
            json!({"type": "step/start", "time": t + 200, "data": {"turn": 1, "step": 1}}),
            json!({"type": "assistant/message", "time": t + 3_200, "data": {
                "turn": 1, "step": 1,
                "usage": {"inputTokens": 800, "cacheReadTokens": 3200, "cacheWriteTokens": 0, "outputTokens": 200},
                "message": {"source": {"model": "deepseek-flash", "provider": "deepseek-account"}},
                "stream": [{"time0": t + 1_200, "time1": t + 3_200}]
            }}),
            json!({"type": "tool/call", "time": t + 3_300, "data": {"name": "read_file"}}),
        ],
    );
}

fn write_kimi(home: &Path) {
    let cwd = home.join("work/app").to_string_lossy().into_owned();
    let t = T0 + 1_800_000;
    let dir = home.join(".kimi-code/sessions/ws1/sess-km");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("state.json"),
        json!({"id": "sess-km", "cwd": cwd, "createdAt": t, "title": ""}).to_string(),
    )
    .unwrap();
    write_jsonl(
        &dir.join("agents/main/wire.jsonl"),
        &[
            json!({"type": "turn.prompt", "agentId": "main", "input": [{"type": "text", "text": "读代码"}], "origin": {"kind": "user"}, "time": t}),
            json!({"type": "llm.request", "agentId": "main", "model": "kimi-k3.1-pro", "thinkingEffort": "max", "time": t + 55}),
            json!({"type": "usage.record", "agentId": "main", "model": "Kimi/kimi-k3.1-pro", "usage": {"inputOther": 2000, "output": 151, "inputCacheRead": 18000, "inputCacheCreation": 0}, "time": t + 5_406}),
            json!({"type": "context.append_loop_event", "agentId": "main", "event": {"type": "tool.call", "name": "Read"}, "time": t + 5_500}),
        ],
    );
}

fn write_grok(home: &Path) {
    let cwd = home.join("work/app").to_string_lossy().into_owned();
    grok::fixture::write_sessions(&home.join(".grok/sessions"), &cwd, T0 + 4_200_000);
}

fn write_minimax(home: &Path) {
    let dir = home.join(".minimax/v2/sqlite");
    fs::create_dir_all(&dir).unwrap();
    let conn = Connection::open(dir.join("runtime-state.sqlite")).unwrap();
    conn.execute_batch(minimax::FIXTURE_SCHEMA).unwrap();
    let ws = home.join("work/web").to_string_lossy().into_owned();
    let t = T0 + 3_000_000;
    conn.execute(
        "INSERT INTO local_runtime_sessions VALUES (?1, ?2, 0, ?3, ?3, ?4, ?5, ?6)",
        params![
            "mm1",
            "改页面",
            ws,
            t,
            t + 60_000,
            r#"{"effectiveModel":"minimax/MiniMax-M4","effectiveModelThinking":{"effort":"high"}}"#
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_runtime_token_usage (session_id, model, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens) VALUES ('mm1', 'minimax/MiniMax-M4', ?1, 1000, 500, 2000, 0)",
        params![t + 1_000],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json) VALUES ('mm1', 'user', 't1', ?1, ?2)",
        params![t + 1_000, json!({"role": "user", "timestamp": t + 1_000, "msg_content": "改页面"}).to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json) VALUES ('mm1', 'assistant', 't1', ?1, ?2)",
        params![
            t + 7_000,
            json!({
                "role": "assistant", "timestamp": t + 7_000, "finish_reason": "toolUse",
                "usage": {"input_tokens": 1000, "cache_read": 2000, "output_tokens": 500, "request_duration_ms": 6000, "decode_duration_ms": 4800},
                "tool_calls": [{"tool_name": "edit"}]
            })
            .to_string()
        ],
    )
    .unwrap();
}

fn write_zcode(home: &Path) {
    let dir = home.join(".zcode/cli/db");
    fs::create_dir_all(&dir).unwrap();
    let conn = Connection::open(dir.join("db.sqlite")).unwrap();
    conn.execute_batch(zcode::FIXTURE_SCHEMA).unwrap();
    let cwd = home.join("work/app").to_string_lossy().into_owned();
    let t = T0 + 2_400_000;
    conn.execute(
        "INSERT INTO session VALUES ('zc1', ?1, '整理配置', ?2)",
        params![cwd, t],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('m1', 'zc1', ?1, ?2)",
        params![
            t,
            json!({"role": "user", "time": {"created": t}}).to_string()
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO message VALUES ('m2', 'zc1', ?1, ?2)",
        params![
            t + 1_000,
            json!({
                "role": "assistant", "modelId": "glm-5.3", "mode": "build",
                "tokens": {"total": 3400, "input": 3000, "output": 400, "reasoning": 0, "cache": {"read": 2000, "write": 0}},
                "time": {"created": t + 1_000, "completed": t + 9_000}
            })
            .to_string()
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO part VALUES ('p1', 'm2', 'zc1', ?1, ?2, ?3)",
        params![
            t + 6_000,
            t + 8_500,
            json!({"type": "tool", "tool": "Read"}).to_string()
        ],
    )
    .unwrap();
}

#[test]
fn verify_fixture_home_consistency_and_cache_retention() {
    let home = std::env::temp_dir().join(format!("tokenbar_engine_{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    write_antigravity(&home);
    let claude_dir = write_claude(&home);
    write_codex(&home);
    write_dsh(&home);
    write_grok(&home);
    write_kimi(&home);
    write_minimax(&home);
    write_zcode(&home);

    // 让历史文件进入临时磁盘缓存，后续强制刷新及瞬态失败检查走磁盘读取。
    let old = SystemTime::now() - Duration::from_secs(8 * 86400);
    for source in [".claude", ".codex", ".gemini"] {
        for file in super::common::list_files(&home.join(source), usize::MAX, |_| true).unwrap() {
            fs::File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }

    let mut engine = UsageEngine::with_config(
        home.clone(),
        PricingTable::default_table(),
        AppPreferences::default(),
    );
    let snap = engine.refresh(RefreshScope::All);
    assert_snapshot_consistent(&snap);

    let overview = serde_json::to_value(DashboardViewSnapshot::new(snap.clone(), None)).unwrap();
    let full = serde_json::to_value(&snap).unwrap();
    assert!(overview["detail"].is_null());
    let shared = &overview["overview"];
    for (field, value) in shared.as_object().unwrap() {
        assert_eq!(value, &full[field], "共用汇总字段 {field}");
    }
    for platform in PLATFORMS {
        let request: DetailPlatform = serde_json::from_value(json!(platform.id)).unwrap();
        let projected =
            serde_json::to_value(DashboardViewSnapshot::new(snap.clone(), Some(request))).unwrap();
        assert_eq!(projected["overview"], *shared);
        assert_eq!(projected["detail"]["platform"], platform.id);
        assert_eq!(projected["detail"]["data"], full[platform.id]);
        assert!(projected["overview"].get(platform.id).is_none());
    }

    let expected_tokens = [
        ("antigravity", 1000 + 4000 + 300 + 100 + 50),
        ("claude", 1000 + 5000 + 2000 + 300),
        ("codex", 500 + 1500 + 600),
        ("dsh", 800 + 3200 + 200),
        ("grok", 53_091 + 356),
        ("kimi", 2000 + 18000 + 151),
        ("minimax", 1000 + 2000 + 500),
        ("zcode", 1000 + 2000 + 400),
    ];
    for (platform, tokens) in expected_tokens {
        assert_eq!(
            daily_tokens(&snap, platform),
            tokens,
            "{platform} Token 总量"
        );
    }
    for unpriced in [
        &snap.summary.unpriced.antigravity,
        &snap.summary.unpriced.claude,
        &snap.summary.unpriced.codex,
        &snap.summary.unpriced.dsh,
        &snap.summary.unpriced.grok,
        &snap.summary.unpriced.kimi,
        &snap.summary.unpriced.minimax,
        &snap.summary.unpriced.zcode,
    ] {
        assert!(unpriced.is_empty(), "夹具模型应全部有单价：{unpriced:?}");
    }

    let expected_start = Local
        .timestamp_millis_opt(T0)
        .single()
        .unwrap()
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(snap.summary.daily.first().unwrap().d, expected_start);
    assert_eq!(snap.claude.projects, vec!["~/work/app"]);
    assert_eq!(snap.codex.sessions.len(), 1);
    assert_eq!(daily_requests(&snap, "codex"), 1);
    assert_eq!(snap.codex.models, vec!["gpt-5.6-sol"]);
    assert_eq!(snap.codex.events, vec![(0, 1, 0, 0, 0)]);
    assert_eq!(snap.dsh.projects, vec!["~/work/api"]);
    assert_eq!(snap.minimax.projects, vec!["~/work/web"]);
    assert_eq!(snap.zcode.sessions.len(), 1);
    assert_eq!(snap.antigravity.projects, vec!["~/work/app"]);
    assert_eq!(snap.antigravity.sessions.len(), 2);
    assert_eq!(snap.antigravity.prompts.len(), 1);
    // Grok Build 一轮含三次请求，子代理会话的用量已计入父会话，工具与端到端耗时一并汇总
    assert_eq!(daily_requests(&snap, "grok"), 3);
    assert_eq!(snap.grok.projects, vec!["~/work/app"]);
    assert_eq!(snap.grok.sessions.len(), 1);
    assert_eq!(snap.grok.sessions[0].tools, 2);
    assert_eq!(snap.grok.usage[0].tps_sample(), (356, 6_650));
    assert_eq!(snap.grok.events, vec![(0, 1, 1, 0)]);
    assert_eq!(snap.summary.sessions["grok"].all, 1);

    // 时间槽切换与偏好修改只更新版本号与汇总，不重扫文件也不改变统计结果
    let slot_snap = engine.refresh(RefreshScope::SlotRollover);
    assert!(slot_snap.revision > snap.revision);
    assert!(Arc::ptr_eq(&snap.claude, &slot_snap.claude));
    assert_eq!(slot_snap.summary.daily.len(), snap.summary.daily.len());
    for (platform, tokens) in expected_tokens {
        assert_eq!(daily_tokens(&slot_snap, platform), tokens);
    }
    let prefs_snap = engine
        .set_preferences(AppPreferences::default())
        .expect("snapshot exists");
    assert!(prefs_snap.revision > slot_snap.revision);

    // 目录列举或路径探测失败属于瞬态错误，无论增量刷新还是强制重聚合都必须保留缓存，不得清空数据
    let ag_dir = home.join(".gemini/antigravity/conversations");
    let grok_dir = home.join(".grok/sessions");
    let kimi_dir = home.join(".kimi-code/sessions");
    let minimax_dir = home.join(".minimax/v2/sqlite");
    let zcode_dir = home.join(".zcode/cli/db");
    let locked_dirs = [
        &claude_dir,
        &ag_dir,
        &grok_dir,
        &kimi_dir,
        &minimax_dir,
        &zcode_dir,
    ];
    for dir in locked_dirs {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let locked = engine.refresh(RefreshScope::All);
    let locked_forced = engine.refresh(RefreshScope::PricingChanged);
    for dir in locked_dirs {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (platform, tokens) in expected_tokens {
        assert_eq!(
            daily_tokens(&locked, platform),
            tokens,
            "{platform} 增量刷新目录不可读时应保留缓存"
        );
        assert_eq!(
            daily_tokens(&locked_forced, platform),
            tokens,
            "{platform} 强制重聚合目录不可读时应保留缓存"
        );
    }
    assert!(locked.revision > prefs_snap.revision);
    assert!(locked_forced.revision > locked.revision);

    // 文件与目录真实删除后数据随之移除
    fs::remove_dir_all(&claude_dir).unwrap();
    fs::remove_file(minimax_dir.join("runtime-state.sqlite")).unwrap();
    let removed = engine.refresh(RefreshScope::Platforms(vec![
        "claude".into(),
        "minimax".into(),
    ]));
    assert_eq!(daily_tokens(&removed, "claude"), 0);
    assert_eq!(daily_tokens(&removed, "minimax"), 0);
    assert_snapshot_consistent(&removed);

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn verify_recent_events_keep_input_order_at_the_limit() {
    let home = std::env::temp_dir().join(format!("tokenbar_recent_{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    write_claude(&home);
    let mut engine = UsageEngine::with_config(
        home.clone(),
        PricingTable::default_table(),
        AppPreferences::default(),
    );
    engine.refresh(RefreshScope::All);

    let template = &engine.cl_agg.as_ref().unwrap().summary.recent_events[0].1;
    let now = Local.timestamp_millis_opt(T0).unwrap();
    let mut builder = super::PlatformSummaryBuilder::new("claude", now.date_naive());
    for i in 0..=80 {
        let mut event = template.clone();
        event.ts_ms = match i {
            0..20 => T0 - 1,
            80 => T0 + 1,
            _ => T0,
        };
        event.model = Arc::from(i.to_string());
        builder.push(event);
    }
    let summary = builder.finish();
    let live = super::build_live_telemetry(&[&summary], &now, now.date_naive());
    let selected: Vec<_> = live
        .recent_events
        .iter()
        .map(|event| event.model.parse::<u32>().unwrap())
        .collect();
    assert_eq!(
        selected,
        std::iter::once(80).chain(20..79).collect::<Vec<_>>()
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn verify_sqlite_immutable_fallback_marks_and_clears_stale() {
    let home = std::env::temp_dir().join(format!("tokenbar_stale_{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    write_minimax(&home);

    let sqlite_dir = home.join(".minimax/v2/sqlite");
    let db_path = sqlite_dir.join("runtime-state.sqlite");
    // 切换为 WAL 模式后关闭连接，使数据库保持 WAL 头部；随后将目录设为只读，标准只读打开因无法创建 -shm 触发 immutable 降级
    {
        let conn = Connection::open(&db_path).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
    }
    let _ = fs::remove_file(sqlite_dir.join("runtime-state.sqlite-shm"));
    fs::set_permissions(&sqlite_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let mut engine = UsageEngine::with_config(
        home.clone(),
        PricingTable::default_table(),
        AppPreferences::default(),
    );
    let cold = engine.refresh(RefreshScope::All);
    let stale_after_cold = engine.stale_platforms();
    fs::set_permissions(&sqlite_dir, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(daily_tokens(&cold, "minimax"), 3500);
    assert_eq!(stale_after_cold, vec!["minimax"]);

    // 恢复权限后，巡检按引擎报告的 stale_platforms 重读并清除待重读标记
    let recovered = engine.refresh(RefreshScope::Platforms(stale_after_cold));
    assert!(engine.stale_platforms().is_empty());
    assert_eq!(daily_tokens(&recovered, "minimax"), 3500);
    assert_snapshot_consistent(&recovered);

    let _ = fs::remove_dir_all(&home);
}

/// 把文件修改时间推后，使采集器的文件签名变化并触发重新解析
fn bump_mtime(path: &Path) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .unwrap();
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// 构造带未检查点 WAL 的 MiniMax 库：主库含夹具数据（3,500 Token），WAL 中另有一条 7,000 Token 的记账
fn write_minimax_with_wal(home: &Path) {
    let staging = home.join("staging");
    write_minimax(&staging);
    let src_dir = staging.join(".minimax/v2/sqlite");
    let src = src_dir.join("runtime-state.sqlite");
    let conn = Connection::open(&src).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    conn.execute(
        "INSERT INTO local_runtime_token_usage (session_id, model, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens) VALUES ('mm1', 'minimax/MiniMax-M4', ?1, 2000, 1000, 4000, 0)",
        params![T0 + 3_600_000],
    )
    .unwrap();
    // 连接关闭时会把 WAL 合并回主库，因此在连接打开期间复制主库与 WAL
    let dst_dir = home.join(".minimax/v2/sqlite");
    fs::create_dir_all(&dst_dir).unwrap();
    for name in ["runtime-state.sqlite", "runtime-state.sqlite-wal"] {
        fs::copy(src_dir.join(name), dst_dir.join(name)).unwrap();
    }
    drop(conn);
    fs::remove_dir_all(&staging).unwrap();
}

#[test]
fn verify_transient_read_failures_keep_complete_cache() {
    let home = std::env::temp_dir().join(format!("tokenbar_transient_{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    write_antigravity(&home);
    write_grok(&home);
    write_kimi(&home);
    write_minimax_with_wal(&home);

    let mut engine = UsageEngine::with_config(
        home.clone(),
        PricingTable::default_table(),
        AppPreferences::default(),
    );
    let full = engine.refresh(RefreshScope::All);
    assert_eq!(daily_tokens(&full, "minimax"), 3500 + 7000);
    assert_eq!(daily_tokens(&full, "kimi"), 20151);
    assert_eq!(full.antigravity.prompts.len(), 1);
    assert!(engine.stale_platforms().is_empty());

    // 1. SQLite 降级读取看不到 WAL 中的记账，不得覆盖上一次的完整结果，只标记待重读
    let mm_dir = home.join(".minimax/v2/sqlite");
    fs::remove_file(mm_dir.join("runtime-state.sqlite-shm")).unwrap();
    bump_mtime(&mm_dir.join("runtime-state.sqlite"));
    set_mode(&mm_dir, 0o555);
    let degraded = engine.refresh(RefreshScope::All);
    let stale = engine.stale_platforms();
    set_mode(&mm_dir, 0o755);
    assert_eq!(daily_tokens(&degraded, "minimax"), 3500 + 7000);
    assert_eq!(stale, vec!["minimax"]);
    let recovered = engine.refresh(RefreshScope::Platforms(stale));
    assert_eq!(daily_tokens(&recovered, "minimax"), 3500 + 7000);
    assert!(engine.stale_platforms().is_empty());

    // 2. Kimi 的 agent 目录不可读属于瞬态失败，不能当作 wire 文件不存在而移除会话
    let agent_dir = home.join(".kimi-code/sessions/ws1/sess-km/agents/main");
    set_mode(&agent_dir, 0o000);
    let kimi_locked = engine.refresh(RefreshScope::All);
    set_mode(&agent_dir, 0o755);
    assert_eq!(daily_tokens(&kimi_locked, "kimi"), 20151);

    // 3. Antigravity 转录读取失败时保留上次结果；恢复权限后即使转录文件未变也能补回提问
    let tx = home.join(".gemini/antigravity/brain/c1/.system_generated/logs/transcript.jsonl");
    bump_mtime(&home.join(".gemini/antigravity/conversations/c1.db"));
    set_mode(&tx, 0o000);
    let tx_locked = engine.refresh(RefreshScope::All);
    set_mode(&tx, 0o644);
    let tx_recovered = engine.refresh(RefreshScope::All);
    assert_eq!(tx_locked.antigravity.prompts.len(), 1);
    assert_eq!(tx_recovered.antigravity.prompts.len(), 1);

    // 4. Grok 的 usage.json 写入半截 JSON 时保留原有缓存，写完整后恢复
    let grok_usage = home
        .join(".grok/sessions")
        .join(home.join("work/app").to_string_lossy().replace('/', "%2F"))
        .join("sess-parent/usage.json");
    let orig_grok_usage = fs::read_to_string(&grok_usage).unwrap();
    fs::write(&grok_usage, "{\"turns\": [").unwrap();
    let grok_partial = engine.refresh(RefreshScope::All);
    assert_eq!(daily_tokens(&grok_partial, "grok"), 53_091 + 356);
    fs::write(&grok_usage, orig_grok_usage).unwrap();
    let grok_recovered = engine.refresh(RefreshScope::All);
    assert_eq!(daily_tokens(&grok_recovered, "grok"), 53_091 + 356);
    assert_snapshot_consistent(&grok_recovered);

    let _ = fs::remove_dir_all(&home);
}

/// 读取本机真实数据：校验口径一致、时间槽切换与快照版本号，并打印冷热扫描耗时
#[test]
#[ignore = "读取本机真实 $HOME 数据并打印各平台金额，按需使用 --ignored 手动执行"]
fn verify_local_scan_consistency_and_speed() {
    let mut engine = UsageEngine::new();
    let t_cold = Instant::now();
    let snap1 = engine.refresh(RefreshScope::All);
    let cold_ms = t_cold.elapsed().as_millis();
    assert_snapshot_consistent(&snap1);

    let t_warm = Instant::now();
    let snap2 = engine.refresh(RefreshScope::All);
    let warm_ms = t_warm.elapsed().as_millis();

    // 时间槽切换只重新汇总，不重新扫描，Token 总量与上一次快照一致
    let snap_slot = engine.refresh(RefreshScope::SlotRollover);
    assert!(snap_slot.revision > snap2.revision);
    let prefs_snap = engine
        .set_preferences(AppPreferences::default())
        .expect("snapshot exists");
    assert!(prefs_snap.revision > snap_slot.revision);
    assert_eq!(
        snap_slot.summary.daily.len(),
        snap2.summary.daily.len(),
        "slot rollover changed day range"
    );
    let today_tokens = |snap: &DashboardSnapshot| -> u64 {
        PLATFORMS
            .iter()
            .map(|p| *snap.live.today_tokens_by_platform.get(p.id))
            .sum()
    };
    assert_eq!(
        today_tokens(&snap_slot),
        today_tokens(&snap2),
        "slot rollover rescanned files"
    );

    let costs: Vec<String> = PLATFORMS
        .iter()
        .map(|p| {
            let cost: f64 = snap1
                .summary
                .daily
                .iter()
                .map(|r| day_bucket(r, p.id).cost)
                .sum();
            format!("{}=${cost:.2}", p.name)
        })
        .collect();
    let range_start = snap1
        .summary
        .daily
        .first()
        .map(|r| r.d.as_str())
        .unwrap_or(&snap1.summary.today_date);
    println!(
        "[COLD {cold_ms}ms | WARM {warm_ms}ms] range={}..{} | {}",
        range_start,
        snap1.summary.today_date,
        costs.join(" | ")
    );
    assert!(!snap1.summary.daily.is_empty());
}
