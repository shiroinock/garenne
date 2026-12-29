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
    /// 道具(コマンドなら種類)ごとの時間
    pub tools: BTreeMap<String, u64>,
}

/// 組み立てや試験をする道具と、その仕事
const TOOLS: [&str; 11] =
    ["cargo", "swift", "nix", "npm", "pnpm", "yarn", "go", "docker", "make", "just", "xcodebuild"];
const WORK: [&str; 8] = ["build", "test", "check", "clippy", "fmt", "install", "typecheck", "run"];

/// 中を見たり、文を書いたり、ファイルを触ったりするだけのもの。これで始まる区切りは、組み立ても台本も流していないとみなす
const VIEW: [&str; 25] = [
    "cat", "git", "gh", "grep", "rg", "ls", "head", "tail", "less", "sed", "awk", "wc", "diff", "chmod", "cp", "mv",
    "rm", "open", "echo", "printf", "test", "[", "command", ".", "source",
];

/// 頭に付くだけで、コマンドでないもの
const AROUND: [&str; 9] = ["do", "then", "else", "if", "while", "until", "!", "time", "sudo"];

/// どちらの決まりにも当たらないもの
const OTHER: &str = "ほかのコマンド";

/// コマンドの種類。`;`・`|`・`&`・括弧・改行で区切り(`#` で始まる行と、[`VIEW`] で始まる区切りは除く)、
/// 決まりは2つだけ:
///
/// 1. 区切りの中に、道具([`TOOLS`])と、その後ろの仕事([`WORK`])があれば、`cargo test` のように並べたもの
/// 2. どこにも無ければ、場所の付いた台本(`scripts/x.sh`)の名前
///
/// どちらでもなければ「ほかのコマンド」。シェルの文としては読まないので、引用符の中も同じように見るし、
/// オプションの値を仕事と取り違えることもある。何の組み立て・試験に
/// 時間を使っているかを大まかに見るためのもので、引数のかけらには秘密が入りうるので、当たらなかった語は残さない
fn kind(cmd: &str) -> String {
    let base = |w: &str| w.rsplit('/').next().unwrap_or(w).to_string();
    let tool = |w: &&str| TOOLS.contains(&base(w).as_str());
    let lines = cmd.lines().filter(|l| !l.trim_start().starts_with('#'));
    let parts: Vec<Vec<&str>> = lines
        .flat_map(|l| l.split([';', '|', '&', '(', ')', '`']))
        .map(|p| {
            let words = p.split_whitespace().map(|w| w.trim_matches(['"', '\'', '{', '}', '$']));
            words.skip_while(|w| w.is_empty() || w.contains('=') || AROUND.contains(w)).collect()
        })
        .filter(|words: &Vec<&str>| words.first().is_some_and(|w| !VIEW.contains(&base(w).as_str())))
        .collect();
    let work = parts.iter().find_map(|words| {
        let (at, work) =
            words.iter().enumerate().find(|(i, w)| WORK.contains(w) && words[..*i].iter().any(|w| tool(&w)))?;
        // 包まれていれば(`nix develop -c cargo test`)、仕事のすぐ前の道具
        let by = words[..at].iter().rposition(|w| tool(&w))?;
        let flake = if words[by + 1..at].contains(&"flake") { "flake " } else { "" };
        Some(format!("{} {flake}{work}", base(words[by])))
    });
    let script = |words: &Vec<&str>| {
        let plain = |n: &String| n.len() <= 40 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        let is = |w: &&&str| w.contains('/') && (w.ends_with(".sh") || w.ends_with(".py"));
        words.iter().find(is).map(|w| base(w)).filter(plain)
    };
    work.or_else(|| parts.iter().find_map(script)).unwrap_or_else(|| OTHER.into())
}

/// 1行を縮める。答えの行と、JSON でない行はそのまま、要らない行は None。途中で切れた JSON の行は、読んだものの中身が
/// 残らないように、捨てる
pub fn shrink(line: &[u8]) -> Option<Vec<u8>> {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return (!line.starts_with(b"{\"type\"")).then(|| line.to_vec());
    };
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
        // 立ち上がったとき。はじめに考えている時間も入るように、ここから数える
        Some("system") if v["subtype"] == "init" => {}
        Some("system" | "rate_limit_event" | "stream_event") => return None,
        // 答えの行(`result`)と、知らない形
        _ => return Some(line.to_vec()),
    }
    // 時刻の無い行は、受け取った時刻にする(CLI の型では、付かないことがある)
    let at = v["timestamp"].as_str().and_then(millis).unwrap_or_else(crate::store::now_ms);
    serde_json::to_vec(&json!({ "type": "spent", "at_ms": at, "items": items })).ok()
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

/// 縮めた行から、使った時間を読む。`end` は、エージェントが終わった時刻で、止められたときに動いていたものは、そこまで
/// 使ったとみなす。行が無ければ(Codex・前の版の CLI)None
pub fn read(out: &[u8], end: u64) -> Option<Spent> {
    let mut s = Spent::default();
    let (mut first, mut last) = (None, 0);
    let mut open: HashMap<String, (usize, u64, String, bool, bool)> = HashMap::new();
    // コマンドは1つずつ動くとみなし、同じ番に頼んだものは、前のものが終わってから数える
    let (mut shell, mut order) = (0, 0);
    let mut seen: HashSet<u64> = HashSet::new();
    let mut busy: Vec<(u64, u64)> = Vec::new();
    for v in out.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice::<Value>(l).ok()) {
        if v["type"] != "spent" {
            continue;
        }
        let Some(at) = v["at_ms"].as_u64() else { continue };
        first.get_or_insert(at);
        last = at.max(last);
        for i in v["items"].as_array().into_iter().flatten() {
            if let (Some(id), Some(name)) = (i["id"].as_str(), i["name"].as_str()) {
                let again = i["same"].as_u64().is_some_and(|h| !seen.insert(h));
                order += 1;
                open.insert(id.into(), (order, at, name.into(), again, i["same"].is_u64()));
            } else if let Some((_, asked, name, again, cmd)) = i["done"].as_str().and_then(|d| open.remove(d)) {
                let from = if cmd { asked.max(shell) } else { asked };
                shell = if cmd { at } else { shell };
                let ms = at.saturating_sub(from);
                *s.tools.entry(name).or_default() += ms;
                s.repeated_ms += if again { ms } else { 0 };
                busy.push((from, at));
            }
        }
    }
    let first = first?;
    last = last.max(end);
    let mut open: Vec<_> = open.into_values().collect();
    open.sort_unstable();
    for (_, asked, name, again, cmd) in open {
        let from = if cmd { asked.max(shell) } else { asked };
        // 同じ番に頼んだ後ろのものは、始まっていない
        shell = if cmd { last } else { shell };
        let ms = last.saturating_sub(from);
        *s.tools.entry(name).or_default() += ms;
        s.repeated_ms += if again { ms } else { 0 };
        busy.push((from, last));
    }
    s.total_ms = last.saturating_sub(first);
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
            json!({ "type": "system", "subtype": "init", "timestamp": at(0) }),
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
        assert!(String::from_utf8_lossy(&kept).ends_with(&lines[8].to_string()));
        let s = read(&kept, 0).unwrap();
        let tools = [("swift build", 15_000), ("verify.sh", 10_000), ("Read", 1000)];
        assert_eq!(s.tools, tools.map(|(k, v)| (k.to_string(), v)).into());
        assert_eq!((s.total_ms, s.thinking_ms, s.repeated_ms), (41_000, 41_000 - 20_000 - 5000 - 1000, 5000));
        assert_eq!((read(b"{}", 9), shrink(b"warning").unwrap()), (None, b"warning".to_vec()));
        // 止められたら、動いていたものに、終わりまでの時間を付ける
        let hung = using(50, &[("d", "swift test"), ("e", "cargo test")]);
        let hung = shrink(hung.to_string().as_bytes()).unwrap();
        let end = millis(&at(59)).unwrap();
        let s = read(&[kept, hung].join(&b'\n'), end).unwrap();
        assert_eq!((s.tools["swift test"], s.tools["cargo test"], s.total_ms), (9000, 0, 59_000));
        // 途中で切れた行は残さず、時刻の無い行は受け取った時刻にする
        assert_eq!(shrink(br#"{"type":"user","message":"himi"#), None);
        let bare = shrink(br#"{"type":"user","message":{"content":[]}}"#).unwrap();
        assert!(serde_json::from_slice::<Value>(&bare).unwrap()["at_ms"].as_u64() > Some(0));
        assert_eq!(millis("1970-01-02T00:00:01Z"), Some(86_401_000));
        assert_eq!(millis("2026-12-29T07:10:02.236Z"), Some(1_798_528_202_236));
        for (cmd, want) in [
            ("cargo test one", "cargo test"),
            ("G=/x; export A=1\ncargo test one", "cargo test"),
            ("# Don't run cargo test here\nswift build --package-path app", "swift build"),
            (". /tmp/gv.x/env.sh && nix develop -c bash -c 'cd app && cargo build'", "cargo build"),
            ("garenne queue run --weight light -- nix flake check -L", "nix flake check"),
            ("out=$(/usr/bin/swift build 2>&1); echo \"$out\"", "swift build"),
            ("RUSTFLAGS=\"-C x\" timeout 10m cargo +nightly clippy", "cargo clippy"),
            ("xcodebuild -scheme G -configuration Debug build", "xcodebuild build"),
            ("while true; do sleep 1; done; make -C app test", "make test"),
            ("nix develop -c cargo test one", "cargo test"),
            ("git commit -m 'make the flaky test pass' && cargo build", "cargo build"),
            // 組が無ければ、台本
            ("scripts/verify.sh app x", "verify.sh"),
            ("A=1 bash -x scripts/verify.sh app; cat x", "verify.sh"),
            ("out=$(scripts/app.sh)", "app.sh"),
            ("garenne queue run -- timeout 600 scripts/verify.sh app x", "verify.sh"),
            // 別の区切りの語とは組にせず、見ているだけの台本は数えない
            ("command -v swift && test -d app", OTHER),
            ("cat \"scripts/verify.sh\"; git add 'scripts/app.sh'", OTHER),
            ("grep -E 'error|swift|make' build.log", OTHER),
            ("cargo-nextest test; swift buildx", OTHER),
            ("if true; then /bin/cat scripts/a.sh; fi; { cat scripts/b.sh; }; test -f scripts/c.sh", OTHER),
            ("sleep 5", OTHER),
            // 引数のかけらを残さない
            ("printf 'user\nhimitsu x' > f; PASS=\"my himitsu pw\" ./himitsu", OTHER),
            ("", OTHER),
        ] {
            assert_eq!(kind(cmd), want, "{cmd}");
        }
    }
}
