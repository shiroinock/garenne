//! マージ済みの PR に、マージの振り分けを当てて、`sketch/triage/result.md` に表を書く。
//!
//! 変えたファイルと CI の結果は GitHub から、前と後の中身は手元の git(マージコミットと、その1つ目の親)から取る。
//! 手元の検査・実機チェック・レビューの記録は外から見えないので、どれも通っていたとして当てる。

use garenne::flow::Flow;
use garenne::github::{Check, Seen};
use garenne::permit::Facts;
use garenne::task::PrState;
use garenne::triage::{Changed, Input, Side, Verdict, safe, triage};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

const REPO: &str = "shiroinock/garenne";
const DATA: &str = "sketch/triage/data";
const WORKFLOW: &str = include_str!("../../../crates/garenne/workflows/change.toml");

fn out(cmd: &str, args: &[&str]) -> Vec<u8> {
    let o = Command::new(cmd).args(args).output().unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(o.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    o.stdout
}

/// GitHub の答え。一度取ったものは data/ に残して使い回す
fn api(name: &str, path: &str) -> Value {
    let file = format!("{DATA}/{name}.json");
    if !Path::new(&file).exists() {
        std::fs::write(&file, out("gh", &["api", path])).unwrap();
    }
    serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap()
}

/// 100 件ずつの一覧を、終わりまで
fn pages(name: &str, path: &str, key: Option<&str>) -> Vec<Value> {
    let mut all = Vec::new();
    for page in 1.. {
        let v = api(&format!("{name}-{page}"), &format!("{path}per_page=100&page={page}"));
        let v = key.map_or(&v, |k| &v[k]).as_array().unwrap().clone();
        let last = v.len() < 100;
        all.extend(v);
        if last {
            break;
        }
    }
    all
}

struct Row {
    n: u64,
    title: String,
    lines: u64,
    verdict: Verdict,
    /// まだ安全と決めていないファイル
    unlisted: Vec<String>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

/// いまの head に付いた CI。同じ名前のものは、新しいほうだけを見る(本体の読み方と同じ)
fn checks(n: u64, head: &str) -> Vec<Check> {
    let mut newest: BTreeMap<String, Value> = BTreeMap::new();
    for c in pages(&format!("checks-{n}"), &format!("repos/{REPO}/commits/{head}/check-runs?"), Some("check_runs")) {
        let old = newest.get(&text(&c["name"]));
        if old.is_none_or(|o| o["started_at"].as_str() < c["started_at"].as_str()) {
            newest.insert(text(&c["name"]), c);
        }
    }
    let ok = |c: &Value| {
        (c["status"] == "completed")
            .then(|| matches!(c["conclusion"].as_str(), Some("success" | "neutral" | "skipped")))
    };
    newest.iter().map(|(name, c)| Check { name: name.clone(), required: true, ok: ok(c), started: None }).collect()
}

/// 1つの側:種類と blob から、中身
fn side<'a>(mode: &str, blob: &str, keep: &'a mut Vec<u8>) -> Side<'a> {
    match mode {
        "000000" => Side::Absent,
        "120000" | "160000" => Side::Link,
        _ => {
            *keep = out("git", &["cat-file", "blob", blob]);
            std::str::from_utf8(keep).map_or(Side::Unread, |text| Side::File { text, exec: mode == "100755" })
        }
    }
}

fn one(pr: &Value) -> Row {
    let n = pr["number"].as_u64().unwrap();
    let head = text(&pr["head"]["sha"]);
    let merge = text(&pr["merge_commit_sha"]);
    let listed = pages(&format!("files-{n}"), &format!("repos/{REPO}/pulls/{n}/files?"), None);
    let mut files: BTreeSet<String> = BTreeSet::new();
    for f in &listed {
        files.insert(text(&f["filename"]));
        files.extend(f["previous_filename"].as_str().map(String::from));
    }

    let raw = out("git", &["diff", "--raw", "--no-renames", "--no-abbrev", "-z", &format!("{merge}^1"), &merge]);
    let raw = String::from_utf8(raw).unwrap();
    let mut parts = raw.split('\0').filter(|s| !s.is_empty());
    let mut changes = Vec::new();
    while let (Some(meta), Some(path)) = (parts.next(), parts.next()) {
        let m: Vec<_> = meta.trim_start_matches(':').split(' ').collect();
        changes.push((path.to_string(), [m[0].to_string(), m[1].into(), m[2].into(), m[3].into()], [vec![], vec![]]));
    }
    let seen: BTreeSet<String> = changes.iter().map(|c| c.0.clone()).collect();
    if seen != files {
        eprintln!("#{n}: GitHub の一覧と git の差分が違う(両方を使う): {:?}", seen.symmetric_difference(&files));
        files.extend(seen);
    }
    let changed: Vec<Changed> = changes
        .iter_mut()
        .map(|(path, m, [a, b])| Changed { path, before: side(&m[0], &m[2], a), after: side(&m[1], &m[3], b) })
        .collect();

    // 手元の段は、どれも、いまの head で通っていたとする
    let mut steps = garenne::workflow::parse(WORKFLOW).unwrap().steps;
    let at = steps.iter().position(|s| s.id == "merge").unwrap();
    steps.truncate(at);
    let runs: Vec<_> = (1..)
        .zip(&steps)
        .map(|(i, s)| {
            json!({"n": i, "step": s.id, "head": head, "started_ms": 0, "ended_ms": 1, "result": "passed",
                "review": {"agent": "claude", "tier": "heavy"},
                "verify": {"agent": "claude", "tier": "standard", "procedures": ["v.md"],
                    "checks": [{"procedure": 1, "did": "x", "result": "passed"}]}})
        })
        .collect();
    let flow = json!({"name": "change", "def": WORKFLOW, "at": "merge", "status": {"state": "ready"}, "runs": runs});
    let flow: Flow = serde_json::from_value(flow).unwrap();
    let seen = Seen {
        state: PrState::Open,
        head: head.clone(),
        base: text(&pr["base"]["ref"]),
        draft: false,
        mergeable: "MERGEABLE".into(),
        merge_state: "CLEAN".into(),
        checks: checks(n, &head),
        queue: false,
        running: 0,
    };
    let files: Vec<String> = files.into_iter().collect();
    let facts =
        Facts { head: &head, pr: &seen, flow: &flow, steps: &steps, files: Some(&files), nits_kept: true, words: None };
    let x = Input { facts: Some(facts), changed: Some(&changed), other_eye: Some(&head), raised: Some(&[]) };
    let unlisted = files.iter().filter(|f| safe(f).is_none()).cloned().collect();
    let count = |k: &str| listed.iter().map(|f| f[k].as_u64().unwrap()).sum::<u64>();
    Row { n, title: text(&pr["title"]), lines: count("additions") + count("deletions"), verdict: triage(&x), unlisted }
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<u64>().expect("番号と本数は、数で書く"));
    let (last, count) = (args.next().unwrap_or(207), args.next().unwrap_or(62) as usize);
    std::fs::create_dir_all(DATA).unwrap();
    let mut prs = pages("pulls", &format!("repos/{REPO}/pulls?state=closed&"), None);
    prs.retain(|p| !p["merged_at"].is_null() && p["number"].as_u64().unwrap() <= last);
    prs.sort_by_key(|p| std::cmp::Reverse(p["number"].as_u64()));
    prs.truncate(count);
    // GitHub に一度に頼みすぎないよう、6 本ずつ
    let mut rows: Vec<Row> = Vec::new();
    for some in prs.chunks(6) {
        std::thread::scope(|s| {
            let all: Vec<_> = some.iter().map(|p| s.spawn(move || one(p))).collect();
            rows.extend(all.into_iter().map(|t| t.join().unwrap()));
        });
    }

    let whys = |r: &Row| match &r.verdict {
        Verdict::Go => vec![],
        Verdict::Ask(why) => why.iter().map(|w| (w.what.clone(), w.files.clone())).collect(),
    };
    let go = rows.iter().filter(|r| r.verdict == Verdict::Go).count();
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    let mut files: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &rows {
        let kinds = whys(r).into_iter().map(|(what, _)| what.split(": ").next().unwrap().to_string());
        kinds.collect::<BTreeSet<_>>().into_iter().for_each(|what| *by.entry(what).or_default() += 1);
        r.unlisted.iter().for_each(|f| *files.entry(f).or_default() += 1);
    }
    let mut s = format!(
        "# 過去の PR に当てた結果\n\n`sketch/triage/run.sh` が書いたもの(手で直さない)。読み方と、読んで分かったことは [README.md](README.md)。\n\n\
         マージ済みの PR {} 本(#{}〜#{})。手元の検査・実機チェック・レビューの記録は見られないので、**そろっていたとして**当てた。CI は、本物の結果。\n\n\
         ## まとめ\n\n| 判定 | 本数 |\n|---|---|\n| 入れる | {go} |\n| 聞く | {} |\n\n\
         | わけ(1本に、いくつも付く) | 本数 |\n|---|---|\n",
        rows.len(),
        rows.last().unwrap().n,
        rows[0].n,
        rows.len() - go
    );
    let most = |all: BTreeMap<String, usize>| {
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by_key(|(name, n)| (std::cmp::Reverse(*n), name.clone()));
        all
    };
    most(by).iter().for_each(|(name, n)| s += &format!("| {name} | {n} |\n"));
    s += "\n## まだ安全と決めていないファイルのうち、よく変わるもの\n\n| ファイル | 本数 |\n|---|---|\n";
    let files = most(files.into_iter().map(|(f, n)| (f.to_string(), n)).collect());
    files.iter().take(15).for_each(|(f, n)| s += &format!("| `{f}` | {n} |\n"));
    s += "\n## PR ごと\n\n| 番号 | 題 | 行数 | 判定 | わけ |\n|---|---|---|---|---|\n";
    for r in &rows {
        let why = whys(r).into_iter().map(|(what, files)| {
            let files: Vec<_> = files.iter().map(|w| format!("`{}`", w.replace("crates/garenne/src/", ""))).collect();
            if files.is_empty() { what } else { format!("{what}({})", files.join("・")) }
        });
        let why = why.collect::<Vec<_>>().join("<br>").replace('|', "\\|");
        let verdict = if r.verdict == Verdict::Go { "入れる" } else { "**聞く**" };
        s += &format!("| #{} | {} | {} | {verdict} | {why} |\n", r.n, r.title.replace('|', "\\|"), r.lines);
    }
    s += "\nわけの中のファイルの名前は、`crates/garenne/src/` を省いた。\n";
    std::fs::write("sketch/triage/result.md", s).unwrap();
    println!("入れる {go}・聞く {}(sketch/triage/result.md)", rows.len() - go);
}
