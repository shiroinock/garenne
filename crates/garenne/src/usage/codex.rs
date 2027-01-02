//! Codex の使用量の取り方。Codex の仕様が変わったら、直すのはここ(0.180.0 で確かめた)。
//!
//! `codex app-server` の `account/rateLimits/read`(experimental)に聞く。割合と時刻が数で返る。

use super::{Answer, Banked, UsageWindow, WAIT, short};
use crate::codex::app_server::AppServer;
use crate::session::CODEX_PROVIDER;
use serde_json::Value;
use std::process::Command;

/// ためてあるリセットの1件 `credit` の期限(もう使えないものと、期限が分からないものは None)
pub(super) fn expires_ms(credit: &Value) -> Option<u64> {
    let usable = credit["status"] == "available";
    credit["expiresAt"].as_u64().filter(|_| usable)?.checked_mul(1000)
}

pub(super) fn read(mut cmd: Command) -> Result<Answer, String> {
    cmd.args(["-c", CODEX_PROVIDER, "app-server"]);
    let answer = AppServer::open(cmd, WAIT)?.ask("account/rateLimits/read", Value::Null)?;
    let found = windows(&answer);
    if found.is_empty() {
        return Err("codex の答えに、使用量が無い".into());
    }
    Ok(Answer { windows: found, banked: banked(&answer), unread: Vec::new() })
}

/// ためてあるリセット。使える数は、いつも `availableCount` に入る。無ければ無し(0 件とも、一覧の長さとも、みなさない。
/// 一覧は、使える数より短いことがある)
pub(super) fn banked(r: &Value) -> Option<Banked> {
    let b = &r["rateLimitResetCredits"];
    let credits = b["credits"].as_array().cloned().unwrap_or_default();
    let count = u32::try_from(b["availableCount"].as_u64()?).unwrap_or(u32::MAX);
    Some(Banked { count, credits })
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
