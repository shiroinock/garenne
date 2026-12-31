//! Codex の使用量の取り方。Codex の仕様が変わったら、直すのはここ(0.180.0 で確かめた)。
//!
//! `codex app-server` の `account/rateLimits/read`(experimental)に聞く。割合と時刻が数で返る。

use super::{Answer, Banked, UsageWindow, WAIT, short};
use crate::session::CODEX_PROVIDER;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// ためてあるリセットを、人が使う所
pub(super) const USE_AT: &str = "Codex のアプリの Settings > Usage & billing か、Web の設定";

/// ためてあるリセットの1件 `credit` の期限(もう使えないものと、期限が分からないものは None)
pub(super) fn expires_ms(credit: &Value) -> Option<u64> {
    let usable = credit["status"].as_str().is_none_or(|s| s == "available");
    credit["expiresAt"].as_u64().filter(|_| usable)?.checked_mul(1000)
}

pub(super) fn read(mut cmd: Command) -> Result<Answer, String> {
    cmd.args(["-c", CODEX_PROVIDER, "app-server"]);
    let hello = json!({ "id": 1, "method": "initialize", "params": {
        "clientInfo": { "name": "garenne", "title": "garenne", "version": env!("CARGO_PKG_VERSION") } } });
    let ask = [hello, json!({ "method": "initialized" }), json!({ "id": 2, "method": "account/rateLimits/read" })];
    let answer = talk(cmd, &ask, 2)?;
    let found = windows(&answer["result"]);
    if found.is_empty() {
        return Err("codex の答えに、使用量が無い".into());
    }
    Ok(Answer { windows: found, banked: banked(&answer["result"]), unread: Vec::new() })
}

/// 残しておく、ためてあるリセットの数
const MAX_CREDITS: usize = 50;

/// ためてあるリセット。答えに無ければ無し(0 件とはしない)
pub(super) fn banked(r: &Value) -> Option<Banked> {
    let b = &r["rateLimitResetCredits"];
    let credits: Vec<Value> = b["credits"].as_array().into_iter().flatten().take(MAX_CREDITS).cloned().collect();
    let count = match b["availableCount"].as_u64() {
        Some(n) => u32::try_from(n).unwrap_or(u32::MAX),
        None if b["credits"].is_array() => credits.len() as u32,
        None => return None,
    };
    Some(Banked { count, credits })
}

/// JSON の1行ずつでやりとりする相手に `say` を送り、`id` の答えを待つ。答えが来たら(来なくても)、相手を止める
fn talk(mut cmd: Command, say: &[Value], id: u64) -> Result<Value, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("codex を流せない: {}", e.kind()))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let (mut stdin, stdout) = (child.stdin.take(), child.stdout.take());
    std::thread::spawn(move || {
        // 長すぎる答えは、途中で切れて読めないものとして扱う
        let lines = stdout.into_iter().flat_map(|s| BufReader::new(s.take(4 << 20)).lines());
        for l in lines.map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l)
                && v["id"] == id
            {
                let _ = tx.send(v);
                return;
            }
        }
    });
    let lines: String = say.iter().map(|v| format!("{v}\n")).collect();
    // 書いたあとも、答えが来るまで閉じない(閉じると、相手は答える前に終わる)
    let wrote = stdin.as_mut().is_some_and(|s| s.write_all(lines.as_bytes()).is_ok());
    let got = if wrote { rx.recv_timeout(WAIT).ok() } else { None };
    drop(stdin);
    crate::runner::kill_group(child.id());
    let _ = child.wait();
    got.ok_or_else(|| "codex app-server が答えない".into())
}

pub(super) fn windows(r: &Value) -> Vec<UsageWindow> {
    let mut out = Vec::new();
    let mut add = |limit: &Value| {
        // いつもの枠のほかに、モデルごとの枠があることがある
        let of = match limit["limitId"].as_str() {
            None | Some("codex") => String::new(),
            Some(id) => format!("({})", limit["limitName"].as_str().unwrap_or(id)),
        };
        for w in [&limit["primary"], &limit["secondary"]] {
            let Some(used) = w["usedPercent"].as_u64().filter(|u| *u <= 1000) else { continue };
            let name = match w["windowDurationMins"].as_u64() {
                Some(10_080) => "週".into(),
                Some(m) if m > 0 && m % 1440 == 0 => format!("{}日", m / 1440),
                Some(m) if m > 0 && m % 60 == 0 => format!("{}時間", m / 60),
                Some(m) => format!("{m}分"),
                None => "枠".into(),
            };
            let resets_ms = w["resetsAt"].as_u64().and_then(|s| s.checked_mul(1000));
            out.push(UsageWindow { name: short(&format!("{name}{of}")), used: used as u32, resets_ms });
        }
    };
    match r["rateLimitsByLimitId"].as_object().filter(|m| !m.is_empty()) {
        Some(all) => all.values().for_each(&mut add),
        None => add(&r["rateLimits"]),
    }
    out
}
