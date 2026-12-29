//! 動かして確かめる段が、何に時間を使ったか。Claude の stream-json の行から読む。
//!
//! 行には、エージェントが読んだ画像なども丸ごと入るので、見張り役が受け取ったその場で縮める([`shrink`])。コマンドは種類だけを
//! 残し、引数は残さない。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// 使った時間
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spent {
    /// はじめの行から終わりの行まで
    pub total_ms: u64,
    /// どの道具も動いていない時間(モデルが考えて、書いている)
    pub thinking_ms: u64,
    /// 前に流したのと同じコマンドを、もう一度流した時間
    pub repeated_ms: u64,
    /// 道具(コマンドなら種類)ごとの時間。並べて動かしたものは、どれにも入る
    pub tools: BTreeMap<String, u64>,
}

/// 用意だけで、種類の名前にしないもの
const PLAIN: [&str; 12] = ["cd", "export", "set", "mkdir", "echo", "printf", "true", "source", ".", "-", "unset", "("];

/// シェルの1行の種類:用意でないはじめのコマンドの種類
fn kind(cmd: &str) -> String {
    let parts = || cmd.split(['\n', ';', '|', '&']).map(str::trim).filter(|p| !p.is_empty()).map(crate::stats::kind);
    parts().find(|k| !PLAIN.contains(&k.as_str())).or_else(|| parts().next()).unwrap_or_else(|| "-".into())
}

/// 1行を縮める。答えの行と、読めない行はそのまま、要らない行は None
pub fn shrink(line: &[u8]) -> Option<Vec<u8>> {
    let Ok(v) = serde_json::from_slice::<Value>(line) else { return Some(line.to_vec()) };
    let list = |v: &Value| v["message"]["content"].as_array().cloned().unwrap_or_default();
    let mut items = Vec::new();
    match v["type"].as_str() {
        Some("assistant") => {
            for t in list(&v).iter().filter(|c| c["type"] == "tool_use") {
                let cmd = t["input"]["command"].as_str();
                let mut h = DefaultHasher::new();
                cmd.hash(&mut h);
                let name = cmd.map(kind).or_else(|| Some(t["name"].as_str()?.to_string())).unwrap_or_default();
                items.push(json!({ "id": t["id"], "name": name, "same": cmd.map(|_| h.finish()) }));
            }
        }
        Some("user") => items.extend(
            list(&v).iter().filter(|c| c["type"] == "tool_result").map(|c| json!({ "done": c["tool_use_id"] })),
        ),
        Some("system" | "rate_limit_event" | "stream_event") => return None,
        // 答えの行(`result`)と、知らない形
        _ => return Some(line.to_vec()),
    }
    serde_json::to_vec(&json!({ "type": "spent", "timestamp": v["timestamp"], "items": items })).ok()
}

/// ISO 8601(`2026-12-29T07:10:02.236Z`)の時刻を、UNIX のミリ秒にする
fn millis(s: &str) -> Option<u64> {
    let (day, time) = s.strip_suffix('Z')?.split_once('T')?;
    let n = |s: &str| s.parse::<i64>().ok();
    let mut d = day.split('-');
    let (y, m, d) = (n(d.next()?)?, n(d.next()?)?, n(d.next()?)?);
    let (hms, frac) = time.split_once('.').unwrap_or((time, "0"));
    let mut t = hms.split(':');
    let secs = n(t.next()?)? * 3600 + n(t.next()?)? * 60 + n(t.next()?)?;
    let ms = n(&format!("{frac:0<3}").chars().take(3).collect::<String>())?;
    // 1970-01-01 からの日数(3月を年のはじめとして数える)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from((days * 86_400 + secs) * 1000 + ms).ok()
}

/// 縮めた行から、使った時間を読む。行が無ければ(Codex・前の版の CLI)None
pub fn read(out: &[u8]) -> Option<Spent> {
    let mut s = Spent::default();
    let (mut first, mut last) = (None, 0);
    let mut open: HashMap<String, (u64, String, bool)> = HashMap::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut busy: Vec<(u64, u64)> = Vec::new();
    for v in out.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok()) {
        if v["type"] != "spent" {
            continue;
        }
        let Some(at) = v["timestamp"].as_str().and_then(millis) else { continue };
        first.get_or_insert(at);
        last = at.max(last);
        for i in v["items"].as_array().into_iter().flatten() {
            if let (Some(id), Some(name)) = (i["id"].as_str(), i["name"].as_str()) {
                let again = i["same"].as_u64().is_some_and(|h| !seen.insert(h));
                open.insert(id.into(), (at, name.into(), again));
            } else if let Some((from, name, again)) = i["done"].as_str().and_then(|d| open.remove(d)) {
                let ms = at.saturating_sub(from);
                *s.tools.entry(name).or_default() += ms;
                s.repeated_ms += if again { ms } else { 0 };
                busy.push((from, at));
            }
        }
    }
    s.total_ms = last.saturating_sub(first?);
    // 重なりを1つにまとめて引く
    busy.sort_unstable();
    let (mut end, mut used) = (0, 0);
    for (from, to) in busy {
        used += to.saturating_sub(from.max(end));
        end = end.max(to);
    }
    s.thinking_ms = s.total_ms.saturating_sub(used);
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_split_between_thinking_and_tools() {
        let at = |s: u32| format!("2026-12-29T07:10:{s:02}.500Z");
        let using = |s: u32, tools: &[(&str, &str)]| {
            let all: Vec<_> = tools
                .iter()
                .map(|(id, c)| json!({ "type": "tool_use", "id": id, "name": "Bash", "input": { "command": c } }))
                .collect();
            json!({ "type": "assistant", "timestamp": at(s), "message": { "content": all } })
        };
        let done = |s: u32, id: &str| json!({ "type": "user", "timestamp": at(s), "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": "himitsu".repeat(99) }] } });
        let read_tool = json!({ "type": "assistant", "timestamp": at(40), "message": { "content": [{ "type": "tool_use", "id": "r", "name": "Read", "input": {} }] } });
        let lines = [
            json!({ "type": "system", "subtype": "init" }),
            using(0, &[]),
            using(2, &[("a", "cd /x && swift build --package-path himitsu"), ("b", "scripts/verify.sh app himitsu")]),
            done(12, "a"),
            done(22, "b"),
            using(30, &[("c", "cd /x && swift build --package-path himitsu")]),
            done(35, "c"),
            read_tool,
            done(41, "r"),
            json!({ "type": "result", "structured_output": { "x": 1 } }),
        ];
        let kept: Vec<Vec<u8>> = lines.iter().filter_map(|l| shrink(l.to_string().as_bytes())).collect();
        let kept = kept.join(&b'\n');
        assert!(!String::from_utf8_lossy(&kept).contains("himitsu"));
        assert!(String::from_utf8_lossy(&kept).ends_with(&lines[9].to_string()));
        let s = read(&kept).unwrap();
        let tools = [("swift build", 15_000), ("verify.sh", 20_000), ("Read", 1000)];
        assert_eq!(s.tools, tools.map(|(k, v)| (k.to_string(), v)).into());
        assert_eq!((s.total_ms, s.thinking_ms, s.repeated_ms), (41_000, 41_000 - 20_000 - 5000 - 1000, 5000));
        assert_eq!((read(b"{}"), shrink(b"warning").unwrap()), (None, b"warning".to_vec()));
        assert_eq!(millis("1970-01-02T00:00:01Z"), Some(86_401_000));
        assert_eq!(millis("2026-12-29T07:10:02.236Z"), Some(1_798_528_202_236));
        assert_eq!(kind("G=/x; export A=1\ncargo test one"), "cargo test");
    }
}
