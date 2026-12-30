//! マージを、人に聞かずに入れてよいか、人に聞くかの振り分け。
//!
//! 受け取ったものだけから決まった計算で答え、ファイル・ネット・時計には触らない。**まだ、どこからも呼んでいない**(いまは、
//! どのマージも人に聞く。[`crate::permit`])。
//!
//! - 聞かずに入れるのは、ふつうのマージの条件([`permit::unusual`])が全部そろい、下の表のどれにも当たらないときだけ。
//! - 分からないもの(`None`)と、見分けられないものは、聞く。
//! - 決まりは、このファイルの中だけにある。設定やリポジトリの中のファイルからは読まない。このファイルを変える PR は、必ず聞く。
//! - AI は、聞くわけを足せるだけで、消せない([`Input::raised`])。

use crate::github::one_line;
use crate::permit::{self, Facts};
use crate::task::PrState;
use crate::workflow::{Builtin, Script, Step, StepKind};
use std::collections::{BTreeMap, BTreeSet};

/// 決めるのに使うもの。読めなかったものは None にする(空とは違う)
#[derive(Clone, Copy)]
pub struct Input<'a> {
    /// CI・検査・実機チェック・レビューと、変えたファイル(名前を変えた・消したものは、元の名前でも入れる)
    pub facts: Option<Facts<'a>>,
    /// 書いた本人と別のものが、いまの中身を見たレビューが通った
    pub other_eye: Option<bool>,
    /// 差分から取った印
    pub marks: Option<&'a Marks>,
    /// AI が、人に聞いたほうがよいと上げたわけ(見て何も無ければ、空の並び。見ていなければ None)
    pub raised: Option<&'a [String]>,
}

/// 差分から、決まった手順で取った印([`Marks::read`])。読めなかったものは None
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    /// 版が変わった・増えた・消えた依存
    pub deps: Option<Vec<Dep>>,
    /// 保存する記録の形(型・版・置き場の名前)が変わったファイル
    pub saved: Option<Vec<String>>,
    /// リンク(ほかのリポジトリを指すものも)になった、または、リンクだったファイル
    pub links: Option<Vec<String>>,
}

/// 依存の版の変化。`from` が無ければ増えた、`to` が無ければ消えた
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dep {
    pub name: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 聞かずに入れて、あとで見せる
    Go,
    /// 人に聞く(わけ。1つ以上)
    Ask(Vec<String>),
}

pub fn triage(x: &Input) -> Verdict {
    let mut why = Vec::new();
    match &x.facts {
        None => why.push("CI・検査・レビューの結果が分からない".into()),
        Some(f) => {
            why.extend(plain(f));
            why.extend(f.files.map(watched).unwrap_or_default());
        }
    }
    match x.other_eye {
        Some(true) => {}
        Some(false) => why.push("書いた本人と別のレビューが、通っていない".into()),
        None => why.push("書いた本人と別のレビューが通ったか、分からない".into()),
    }
    let marks = x.marks.cloned().unwrap_or_default();
    match marks.deps {
        None => why.push("依存の版が変わったか、見分けられない".into()),
        Some(deps) => why.extend(deps.iter().filter_map(big)),
    }
    match marks.saved {
        None => why.push("保存する記録の形が変わったか、見分けられない".into()),
        Some(all) => why.extend(all.iter().map(|s| format!("保存する記録の形が変わる: {}", one_line(s)))),
    }
    match marks.links {
        None => why.push("リンクに替わったファイルがあるか、見分けられない".into()),
        Some(all) => why.extend(
            all.iter().map(|s| format!("リンクなので、変わる中身をファイルの名前から見分けられない: {}", one_line(s))),
        ),
    }
    match x.raised {
        None => why.push("人に聞いたほうがよいところが無いか、まだ見ていない".into()),
        Some(all) => why.extend(all.iter().map(|s| match s.trim() {
            "" => "見た AI が、人に聞いたほうがよいとした(わけは書いていない)".into(),
            s => format!("見た AI が、人に聞いたほうがよいとした: {}", crate::visible_line(s)),
        })),
    }
    if why.is_empty() { Verdict::Go } else { Verdict::Ask(why) }
}

/// ふつうのマージの条件で、そろっていないもの。[`permit::unusual`] に、そこでは見ていないものを足す
fn plain(f: &Facts) -> Vec<String> {
    // 人に見せる名前の無い段は、内輪の名前のかわりに、何をする段かで呼ぶ
    let named = |s: &Step| {
        let label = match &s.kind {
            StepKind::Review { .. } => "レビュー",
            StepKind::Verify { .. } => "実機チェック",
            _ => "検査",
        };
        Step { label: s.label.clone().or(Some(label.into())), ..s.clone() }
    };
    let steps: Vec<_> = f.steps.iter().map(named).collect();
    let mut out = permit::unusual(&Facts { steps: &steps, ..*f });
    if !steps.iter().any(|s| matches!(&s.kind, StepKind::Script { script: Script::Builtin(Builtin::Checks), .. })) {
        out.push("検査をしていない".into());
    }
    if !steps.iter().any(|s| matches!(&s.kind, StepKind::Verify { .. })) {
        out.push("実機チェックをしていない".into());
    }
    if f.files.is_some_and(<[_]>::is_empty) {
        out.push("変えたファイルが、1つも見えない".into());
    }
    if f.pr.state != PrState::Open || f.pr.draft {
        out.push("PR が、マージを待つ状態でない".into());
    }
    if f.pr.mergeable != "MERGEABLE" {
        out.push("いまの中身のまま入れられるか、分からない".into());
    }
    out
}

/// 聞くファイルの組
struct Watch {
    what: &'static str,
    /// リポジトリの根からの道。ファイルか、フォルダ(中の全部)
    paths: &'static [&'static str],
}

/// 触ったら必ず聞くファイル(どれも小文字で書く。`.github/`・`.garenne/`・守りの文書は、[`permit::unusual`] が見る)。
/// 大きなファイルは、ほかのことの直しでも当たる。中のどこを変えたかは見分けられないので、聞く
const WATCHED: &[Watch] = &[
    Watch {
        what: "マージしてよいかの決まりに関わるファイルを変えている",
        paths: &[
            "crates/garenne/src/triage.rs",
            "crates/garenne/src/permit.rs",
            // 人の許しを、いつ取り消すか
            "crates/garenne/src/recall.rs",
            "crates/garenne/src/merge.rs",
            "crates/garenne/src/gate.rs",
            "crates/garenne/src/github.rs",
            "crates/garenne/src/server/merge_steps.rs",
            "crates/garenne/src/server/gate_steps.rs",
            // 任せる範囲の表と、方針
            "crates/garenne/src/scope.rs",
            "crates/garenne/src/scope_cmd.rs",
            "crates/garenne/src/server/scope.rs",
            "crates/garenne/src/policy.rs",
            // 段の並びと、通った・人がよいと言ったことの数え方
            "crates/garenne/src/workflow.rs",
            "crates/garenne/workflows",
            "crates/garenne/src/flow.rs",
            "crates/garenne/src/task.rs",
            "crates/garenne/src/ask.rs",
            "crates/garenne/src/server/flows.rs",
            "crates/garenne/src/server/steps.rs",
            "spec/merge_permit.qnt",
            "spec/workflow_restart.qnt",
            "spec/policy.als",
            "spec/check.sh",
            // エージェントへの決まり
            "agents.md",
            "claude.md",
        ],
    },
    Watch {
        what: "鍵・端末の登録・サインインに関わるファイルを変えている",
        paths: &[
            "crates/garenne/src/auth.rs",
            "crates/garenne/src/push.rs",
            "crates/garenne/src/phone.rs",
            "crates/garenne/src/server/phone.rs",
            "crates/garenne/src/operate.rs",
            "crates/garenne/src/server/operate.rs",
            "crates/garenne/src/tailscale.rs",
            "crates/garenne/src/far.rs",
            "crates/garenne/src/far_serve.rs",
            "app/sources/garenne/phone.swift",
            "ios/kit/sources/garennekit/address.swift",
            "ios/kit/sources/garennekit/door.swift",
            "ios/kit/sources/garennekit/keep.swift",
            "ios/kit/sources/garennekit/line.swift",
            "ios/kit/sources/garennekit/mac.swift",
            "ios/kit/sources/garennekit/notice.swift",
            "ios/kit/sources/garennekit/remote.swift",
            "ios/kit/sources/garennekit/seal.swift",
            "ios/kit/sources/garennekit/tailnet.swift",
            "ios/app/bell.swift",
            "ios/app/pairview.swift",
            "ios/app/remoteview.swift",
            "ios/app/scanview.swift",
            "ios/app/garenne.entitlements",
            "ios/app/info.plist",
        ],
    },
    Watch {
        what: "だれに何を許すか・エージェントの閉じ込めに関わるファイルを変えている",
        paths: &[
            "crates/garenne/src/access.rs",
            "crates/garenne/src/server/roles.rs",
            // エージェントに渡す道具・環境・sandbox
            "crates/garenne/agents",
            "crates/garenne/src/adapter.rs",
            "crates/garenne/src/session.rs",
            "crates/garenne/src/server/start.rs",
            "crates/garenne/src/review.rs",
            "crates/garenne/src/review_cmd.rs",
            "crates/garenne/src/verify.rs",
            "crates/garenne/src/naming.rs",
            "crates/garenne/src/codex.rs",
            // エージェントのコマンドに挟む包みと、共用の設定の見張り
            "crates/garenne/src/wrap.rs",
            "crates/garenne/src/codex_gate.rs",
            "crates/garenne/src/git_gate.rs",
            "crates/garenne/src/shared.rs",
            "crates/garenne/src/windows.rs",
            "crates/garenne/src/windows",
            "mods",
            // ソケットの権限と、つないだ相手の確かめ
            "crates/garenne/src/client.rs",
            "crates/garenne/src/server.rs",
            "crates/garenne/src/server/screen_conn.rs",
            "crates/garenne-pty/src/client.rs",
            "crates/garenne-pty/src/server.rs",
        ],
    },
    Watch {
        what: "記録の書き方・読み方か、口の形に関わるファイルを変えている",
        paths: &[
            "schema",
            "crates/garenne/src/store.rs",
            "crates/garenne/src/blob.rs",
            // 型を通さずに書くもの
            "crates/garenne/src/spent.rs",
            "crates/garenne/src/server/reverts.rs",
            "crates/garenne/src/server/waits.rs",
        ],
    },
    Watch {
        what: "配る物の作り方・署名に関わるファイルを変えている",
        paths: &[
            "flake.nix",
            "scripts/app.sh",
            "scripts/ios.sh",
            "scripts/ios-device.py",
            "scripts/ci-cache.sh",
            "scripts/ci-cache-key.sh",
            "ios/garenne.xcodeproj",
            "ios/local.example.xcconfig",
        ],
    },
    Watch {
        what: "版が変わったか見分けられない、依存のファイルを変えている",
        paths: &[
            "renovate.json",
            "scripts/ghosttykit.sh",
            "scripts/swiftterm.sh",
            "app/package.swift",
            "app/thirdparty",
            "ios/kit/package.swift",
            "ios/terminal/package.swift",
        ],
    },
];

/// 版を読む、依存の記録
const CARGO_LOCK: &str = "cargo.lock";
const FLAKE_LOCK: &str = "flake.lock";

/// どこにあっても、依存を決めるファイルの名前(上の2つのほかは、版を読まない)
const MANIFESTS: &[&str] = &[
    "package.json",
    "package.swift",
    "package.resolved",
    "podfile",
    "gemfile",
    "go.mod",
    "go.sum",
    "requirements.txt",
    "pyproject.toml",
    "package-lock.json",
    "pnpm-lock.yaml",
];

/// 触ったら必ず聞くファイルに当たるもの(1つのファイルに、わけは1つ)
fn watched(files: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for file in files {
        let p = file.to_lowercase();
        let under = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with('/'));
        // 名指ししたものの上のフォルダが、1つのファイル(リンクなど)に替わったときも、当たる
        let hit = WATCHED.iter().find(|w| w.paths.iter().any(|x| under(&p, x) || under(x, &p)));
        let name = p.rsplit('/').next().unwrap_or(&p);
        let other = MANIFESTS.contains(&name) || name.ends_with(".lock") && p != CARGO_LOCK && p != FLAKE_LOCK;
        let what = hit.map(|w| w.what).or(other.then_some("版が変わったか見分けられない、依存のファイルを変えている"));
        out.extend(what.map(|w| format!("{w}: {}", one_line(file))));
    }
    out
}

/// 依存の変化が大きければ(major、0.x の minor、0.0.x)、そのわけ。版を比べられなければ、大きいとみなす。戻すのも同じに数える
fn big(d: &Dep) -> Option<String> {
    let name = one_line(&d.name);
    let (from, to) = match (&d.from, &d.to) {
        (_, None) => return None,
        (None, Some(to)) => return Some(format!("依存を足す: {name} {}", one_line(to))),
        (Some(from), Some(to)) => (from, to),
    };
    let same = match (numbers(from), numbers(to)) {
        (Some([0, 0, a]), Some([0, 0, b])) => a == b,
        (Some([0, a, _]), Some([0, b, _])) => a == b,
        (Some([a, ..]), Some([b, ..])) => a == b,
        _ => false,
    };
    (!same)
        .then(|| format!("依存の大きい版上げか、大きさの分からない変更: {name} {} → {}", one_line(from), one_line(to)))
}

/// `1.2.3` の形の版だけを読む(`-beta` などの付くものは、比べない)
fn numbers(v: &str) -> Option<[u64; 3]> {
    let v = v.split_once('+').map_or(v, |(v, _)| v);
    let all: Vec<u64> = v.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    all.try_into().ok()
}

// ---- 差分から印を取る ----

/// 変えたファイルの、片側の中身
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side<'a> {
    /// そのファイルが無い
    Absent,
    Text(&'a str),
    /// リンクか、ほかのリポジトリを指すもの
    Link,
    /// 読めない(文字でない・取れなかった)
    Unread,
}

/// 変えたファイル。名前を変えたものは、元の名前で消え、新しい名前で増えたとする
#[derive(Clone, Copy, Debug)]
pub struct Changed<'a> {
    pub path: &'a str,
    pub before: Side<'a>,
    pub after: Side<'a>,
}

impl Marks {
    pub fn read(files: &[Changed]) -> Marks {
        let linked = files.iter().filter(|f| f.before == Side::Link || f.after == Side::Link);
        Marks { deps: deps(files), saved: saved(files), links: Some(linked.map(|f| f.path.into()).collect()) }
    }
}

impl<'a> Side<'a> {
    /// 中身(無ければ空)。読めなければ None
    fn text(self) -> Option<&'a str> {
        match self {
            Side::Absent => Some(""),
            Side::Text(s) => Some(s),
            Side::Link | Side::Unread => None,
        }
    }
}

type Versions = BTreeMap<String, BTreeSet<String>>;

fn deps(files: &[Changed]) -> Option<Vec<Dep>> {
    let mut out = Vec::new();
    for f in files {
        let read = match f.path.to_lowercase().as_str() {
            CARGO_LOCK => cargo_lock,
            FLAKE_LOCK => flake_lock,
            _ => continue,
        };
        let (old, new) = (read(f.before.text()?)?, read(f.after.text()?)?);
        let none = BTreeSet::new();
        for name in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
            let (a, b) = (old.get(name).unwrap_or(&none), new.get(name).unwrap_or(&none));
            let newest = |all: Vec<&String>| all.into_iter().max_by_key(|v| numbers(v)).cloned();
            // 同じ名前の版がいくつもあれば、消えた版と比べる。消えていなければ、前からある版と
            let from = newest(a.difference(b).collect()).or_else(|| newest(a.iter().collect()));
            let dep = |from, to| Dep { name: name.clone(), from, to };
            out.extend(b.difference(a).map(|v| dep(from.clone(), Some(v.clone()))));
            if b.is_empty() {
                out.push(dep(from, None));
            }
        }
    }
    Some(out)
}

fn cargo_lock(text: &str) -> Option<Versions> {
    let t: toml::Table = toml::from_str(text).ok()?;
    let mut out = Versions::new();
    let none = Vec::new();
    for p in t.get("package").map_or(Some(&none), |p| p.as_array())? {
        let s = |k: &str| p.get(k).and_then(|v| v.as_str());
        let (name, version) = (s("name")?, s("version")?);
        let at = match s("source") {
            // 自分のもの
            None => continue,
            Some("registry+https://github.com/rust-lang/crates.io-index") => version.to_string(),
            // 版だけでは、中身を言えない
            Some(other) => format!("{version}({other})"),
        };
        out.entry(name.into()).or_default().insert(at);
    }
    Some(out)
}

/// 版が無く、commit だけなので、変われば、大きさは分からない
fn flake_lock(text: &str) -> Option<Versions> {
    if text.is_empty() {
        return Some(Versions::new());
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let nodes = v["nodes"].as_object()?.iter().filter(|(_, n)| !n["locked"].is_null());
    Some(nodes.map(|(k, n)| (k.clone(), BTreeSet::from([n["locked"].to_string()]))).collect())
}

/// 読み書きできる形にしてあっても、記録には残らない型(口・画面・設定・外のコマンドの答え)。ここに無いものは、残るとみなす。
/// `*` は、そのファイルの全部。記録に残る型から使われていないことは、試験で確かめる
const NOT_SAVED: &[(&str, &[&str])] = &[
    ("crates/garenne-pty/src/proto.rs", &["*"]),
    ("crates/garenne/src/adapter.rs", &["*"]),
    ("crates/garenne/src/auth.rs", &["*"]),
    ("crates/garenne/src/github.rs", &["*"]),
    ("crates/garenne/src/merge.rs", &["*"]),
    ("crates/garenne/src/monitor.rs", &["*"]),
    ("crates/garenne/src/pace.rs", &["*"]),
    ("crates/garenne/src/page.rs", &["*"]),
    ("crates/garenne/src/policy.rs", &["*"]),
    ("crates/garenne/src/profile.rs", &["*"]),
    ("crates/garenne/src/screen.rs", &["*"]),
    ("crates/garenne/src/server/operate.rs", &["*"]),
    ("crates/garenne/src/server/phone.rs", &["*"]),
    ("crates/garenne/src/worktree.rs", &["*"]),
    ("crates/garenne/src/ask.rs", &["Ask", "Quiet"]),
    ("crates/garenne/src/doctor.rs", &["Broken", "Left", "LeftKind", "Report", "Slot"]),
    ("crates/garenne/src/far.rs", &["Host", "Line", "Op", "Request", "VERSION"]),
    ("crates/garenne/src/phone.rs", &["PhoneDevice", "PhonePairing", "PhoneView"]),
    ("crates/garenne/src/proto.rs", &["Op", "Request", "Response", "SessionView", "Status", "TaskAct", "VERSION"]),
    ("crates/garenne/src/push.rs", &["Answer", "File", "Job"]),
    ("crates/garenne/src/queue.rs", &["JobView", "Limits", "QueueView"]),
    ("crates/garenne/src/review.rs", &["ClaudeResult"]),
    ("crates/garenne/src/room.rs", &["Limits", "Settings"]),
    ("crates/garenne/src/routine.rs", &["LastTicket", "RoutineAct", "RoutineView"]),
    ("crates/garenne/src/scope.rs", &["Change", "Pending", "ScopeAct", "ScopeView"]),
    ("crates/garenne/src/stats.rs", &["Report"]),
    ("crates/garenne/src/task.rs", &["PlannedPr", "TaskRec"]),
    ("crates/garenne/src/ticket.rs", &["ChangedFile", "Held", "LeadView", "Leads", "OpenPr", "Overlap", "TicketAct"]),
    ("crates/garenne/src/usage.rs", &["AgentUsage"]),
    ("crates/garenne/src/verify.rs", &["RawCheck", "Report"]),
];

fn not_saved(path: &str, name: &str) -> bool {
    NOT_SAVED.iter().any(|(p, all)| *p == path && all.iter().any(|n| *n == "*" || *n == name))
}

/// 保存する記録の形が変わったファイル(増えた・消えたものも)。別のファイルへ移しただけの型は数えない
fn saved(files: &[Changed]) -> Option<Vec<String>> {
    let (mut old, mut new) = (BTreeMap::new(), BTreeMap::new());
    for f in files {
        let path = f.path.to_lowercase();
        if !(path.starts_with("crates/") && path.contains("/src/") && path.ends_with(".rs")) {
            continue;
        }
        for (side, all) in [(f.before, &mut old), (f.after, &mut new)] {
            let kept = shapes(side.text()?)?.into_iter().filter(|(name, _)| !not_saved(f.path, name));
            all.extend(kept.map(|x| (x, f.path.to_string())));
        }
    }
    let gone = old.iter().filter(|(x, _)| !new.contains_key(x));
    let made = new.iter().filter(|(x, _)| !old.contains_key(x));
    Some(gone.chain(made).map(|(_, path)| path.clone()).collect::<BTreeSet<_>>().into_iter().collect())
}

/// Rust の文から、読み書きできる形にしてある型・記録の版・置き場の名前を、(名前, 形)で取り出す。形には、説明や、ほかの
/// derive は入れない。閉じていないなど、読めなければ None
fn shapes(src: &str) -> Option<Vec<(String, String)>> {
    let t = without_tests(tokens(src)?)?;
    let mut out = Vec::new();
    let mut attrs: Vec<&[String]> = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match t[i].as_str() {
            "#" if t[i + 1..].iter().find(|x| *x != "!").is_some_and(|x| x == "[") => {
                let from = i + 1 + usize::from(t[i + 1] == "!");
                let end = close(&t, from)?;
                attrs.push(&t[from + 1..end]);
                i = end + 1;
                continue;
            }
            "pub" => {
                i = if t.get(i + 1).is_some_and(|x| x == "(") { close(&t, i + 1)? + 1 } else { i + 1 };
                continue;
            }
            "struct" | "enum" => {
                let made = |a: &&[String]| {
                    a.first().is_some_and(|x| x == "derive" || x == "cfg_attr")
                        && a.iter().any(|x| x == "Serialize" || x == "Deserialize")
                };
                let end = item(&t, i)?;
                if attrs.iter().any(made) {
                    let mut form = String::new();
                    for a in attrs.iter().filter(|a| a.first().is_some_and(|x| x == "serde")) {
                        form += &a.join(" ");
                        form += &helpers(a, &t)?;
                    }
                    form += &body(&t[i..end], &t)?;
                    out.push((t.get(i + 1)?.clone(), form));
                }
                i = end;
            }
            // 手で書いた読み書き
            "impl" => {
                let open = i + t[i..].iter().position(|x| x == "{")?;
                let head = &t[i..open];
                let at = head.iter().position(|x| x == "for");
                if let Some(at) = at.filter(|at| head[..*at].iter().any(|x| x == "Serialize" || x == "Deserialize")) {
                    out.push((head.get(at + 1)?.clone(), t[i..=close(&t, open)?].join(" ")));
                }
                i = open + 1;
            }
            "const" | "static" if t.get(i + 1).is_some_and(|n| n.contains("VERSION")) => {
                let end = i + t[i..].iter().position(|x| x == ";")?;
                out.push((t[i + 1].clone(), t[i..end].join(" ")));
                i = end + 1;
            }
            s => {
                let kept = |s: &&str| s.ends_with(".jsonl") || s.ends_with(".json");
                let file = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).filter(kept);
                out.extend(file.map(|f| (f.to_string(), String::new())));
                i += 1;
            }
        }
        attrs.clear();
    }
    Some(out)
}

/// `i` の struct か enum の、終わりの次
fn item(t: &[String], i: usize) -> Option<usize> {
    let mut at = i;
    loop {
        match t.get(at)?.as_str() {
            ";" => return Some(at + 1),
            "{" => return Some(close(t, at)? + 1),
            "(" | "[" => at = close(t, at)? + 1,
            _ => at += 1,
        }
    }
}

/// 型の中身。serde のほかの印と、見える範囲は落とす
fn body(t: &[String], all: &[String]) -> Option<String> {
    let mut out = String::new();
    let mut i = 0;
    while i < t.len() {
        match t[i].as_str() {
            "#" => {
                let end = close(t, i + 1)?;
                if t.get(i + 2).is_some_and(|x| x == "serde") {
                    out += &t[i..=end].join(" ");
                    out += &helpers(&t[i..=end], all)?;
                }
                i = end;
            }
            "pub" if t.get(i + 1).is_some_and(|x| x == "(") => i = close(t, i + 1)?,
            "pub" => {}
            x => {
                out.push(' ');
                out += x;
            }
        }
        i += 1;
    }
    Some(out)
}

/// serde の印が名指しする、同じファイルの関数とモジュールの中身(既定の値や、書き方が変わると、同じ記録の読め方が変わる)
fn helpers(attr: &[String], all: &[String]) -> Option<String> {
    let mut out = String::new();
    for s in attr.iter().filter(|s| s.starts_with('"')) {
        let name = s.trim_matches('"').rsplit("::").next().unwrap_or_default();
        for i in 1..all.len() {
            if all[i] == name && matches!(all[i - 1].as_str(), "fn" | "mod") {
                let end = item(all, i)?;
                out += &all[i..end].join(" ");
            }
        }
    }
    Some(out)
}

/// 試験だけのモジュールを抜く
fn without_tests(t: Vec<String>) -> Option<Vec<String>> {
    let mark = ["#", "[", "cfg", "(", "test", ")", "]", "mod"];
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        if t[i..].iter().take(mark.len()).eq(mark.iter()) {
            i = item(&t, i + mark.len())?;
        } else {
            out.push(t[i].clone());
            i += 1;
        }
    }
    Some(out)
}

/// `open` にある開きかっこに合う、閉じかっこの場所
fn close(t: &[String], open: usize) -> Option<usize> {
    if !matches!(t.get(open)?.as_str(), "(" | "[" | "{") {
        return None;
    }
    let mut depth = 0;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(i);
        }
    }
    None
}

/// Rust の文を、語・記号・文字列(引用符ごと)に分ける。説明(コメント)は落とす
fn tokens(src: &str) -> Option<Vec<String>> {
    let c: Vec<char> = src.chars().collect();
    let word = |x: char| x.is_alphanumeric() || x == '_';
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let text = |a: usize, b: usize| c[a..b.min(c.len())].iter().collect::<String>();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let from = i;
        if at(i).is_whitespace() {
            i += 1;
            continue;
        }
        if at(i) == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if at(i) == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                match (at(i), at(i + 1)) {
                    ('/', '*') => (depth, i) = (depth + 1, i + 2),
                    ('*', '/') => (depth, i) = (depth - 1, i + 2),
                    _ if i >= c.len() => return None,
                    _ => i += 1,
                }
                if depth == 0 {
                    break;
                }
            }
            continue;
        }
        // 文字列の頭(b・c・r と # の並び)
        let mut j = i;
        while j < i + 2 && matches!(at(j), 'b' | 'c' | 'r') {
            j += 1;
        }
        let raw = j > i && at(j - 1) == 'r';
        let mut hashes = 0;
        while raw && at(j + hashes) == '#' {
            hashes += 1;
        }
        if at(j + hashes) == '"' {
            let start = j + hashes;
            i = start + 1;
            loop {
                match at(i) {
                    _ if i >= c.len() => return None,
                    '\\' if !raw => i += 2,
                    '"' if (1..=hashes).all(|k| at(i + k) == '#') => break,
                    _ => i += 1,
                }
            }
            out.push(text(start, i + 1));
            i += 1 + hashes;
        } else if at(i) == '\'' && (at(i + 1) == '\\' || at(i + 2) == '\'') {
            // 1文字('a' と '\n')。ほかの ' は、寿命の印
            i += if at(i + 1) == '\\' { 3 } else { 2 };
            while at(i) != '\'' {
                i += 1;
                if i >= c.len() {
                    return None;
                }
            }
            i += 1;
            out.push(text(from, i));
        } else if word(at(i)) {
            while word(at(i)) {
                i += 1;
            }
            out.push(text(from, i));
        } else {
            i += 1;
            out.push(text(from, i));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::Flow;
    use crate::github::{Check, Seen};
    use crate::workflow::Workflow;
    use serde_json::json;

    /// 事実の1つを変えたものと、聞かずに入れてよいか
    struct World {
        facts: bool,
        ok: Option<bool>,
        no_ci: bool,
        running: usize,
        files: Option<Vec<String>>,
        /// 通った段
        passed: Vec<&'static str>,
        /// 無い段
        without: Vec<&'static str>,
        /// 段が通った commit
        ran_on: &'static str,
        pr_head: &'static str,
        state: PrState,
        draft: bool,
        mergeable: &'static str,
        nits_kept: bool,
        nit: bool,
        words: Option<&'static str>,
        other_eye: Option<bool>,
        marks: Option<Marks>,
        raised: Option<Vec<String>>,
    }

    fn fine() -> World {
        World {
            facts: true,
            ok: Some(true),
            no_ci: false,
            running: 0,
            files: Some(vec!["app/Sources/Garenne/Kanban.swift".into(), "README.md".into()]),
            passed: vec!["checks", "verify", "review"],
            without: vec![],
            ran_on: "h",
            pr_head: "h",
            state: PrState::Open,
            draft: false,
            mergeable: "MERGEABLE",
            nits_kept: true,
            nit: false,
            words: None,
            other_eye: Some(true),
            marks: Some(Marks { deps: Some(vec![]), saved: Some(vec![]), links: Some(vec![]) }),
            raised: Some(vec![]),
        }
    }

    fn steps(without: &[&str]) -> Vec<Step> {
        let mut wf: Workflow = crate::workflow::parse(include_str!("../workflows/change.toml")).unwrap();
        let merge = wf.steps.iter().position(|s| s.id == "merge").unwrap();
        wf.steps.truncate(merge);
        wf.steps.retain(|s| s.id != "second-eye" && !without.contains(&s.id.as_str()));
        wf.steps
    }

    fn judge(w: &World) -> Verdict {
        let runs: Vec<_> = (1..)
            .zip(&w.passed)
            .map(|(n, id)| {
                let mut r =
                    json!({"n": n, "step": id, "head": w.ran_on, "started_ms": 0, "ended_ms": 1, "result": "passed"});
                if *id == "review" {
                    let nit = json!([{"severity": "nit", "file": "a", "summary": "s", "scenario": "x"}]);
                    let found = if w.nit { nit } else { json!([]) };
                    r["review"] = json!({"agent": "claude", "tier": "heavy", "findings": found});
                }
                r
            })
            .collect();
        let flow: Flow = serde_json::from_value(
            json!({"name": "x", "def": "", "at": "merge", "status": {"state": "ready"}, "runs": runs}),
        )
        .unwrap();
        let check = Check { name: "nix".into(), required: true, ok: w.ok, started: None };
        let pr = Seen {
            state: w.state,
            head: w.pr_head.into(),
            base: "main".into(),
            draft: w.draft,
            mergeable: w.mergeable.into(),
            merge_state: "CLEAN".into(),
            checks: if w.no_ci { vec![] } else { vec![check] },
            queue: false,
            running: w.running,
        };
        let steps = steps(&w.without);
        let facts = Facts {
            head: "h",
            pr: &pr,
            flow: &flow,
            steps: &steps,
            files: w.files.as_deref(),
            nits_kept: w.nits_kept,
            words: w.words,
        };
        triage(&Input {
            facts: w.facts.then_some(facts),
            other_eye: w.other_eye,
            marks: w.marks.as_ref(),
            raised: w.raised.as_deref(),
        })
    }

    fn marks(change: impl Fn(&mut Marks)) -> Option<Marks> {
        let mut m = fine().marks.unwrap();
        change(&mut m);
        Some(m)
    }

    fn dep(from: &str, to: &str) -> Dep {
        Dep { name: "x".into(), from: Some(from.into()), to: Some(to.into()) }
    }

    fn file(path: &str) -> Option<Vec<String>> {
        Some(vec!["README.md".into(), path.into()])
    }

    type Change = fn(&mut World);

    /// 1つだけ欠けた・分からない場合(名前・変え方・わけに入る言葉)。どれも聞く
    const LACKS: &[(&str, Change, &str)] = &[
        ("事実が分からない", |w| w.facts = false, "結果が分からない"),
        ("CI が赤", |w| w.ok = Some(false), "CI が通っていない"),
        ("CI が途中", |w| w.ok = None, "CI が通っていない"),
        ("CI がこれから付く", |w| w.running = 1, "まだ終わっていない"),
        ("CI が無い", |w| w.no_ci = true, "CI が付いていない"),
        ("検査が通っていない", |w| w.passed = vec!["verify", "review"], "テストが"),
        ("実機チェックが通っていない", |w| w.passed = vec!["checks", "review"], "実機チェックが"),
        ("レビューが通っていない", |w| w.passed = vec!["checks", "verify"], "レビューが無い"),
        ("検査の段が無い", |w| w.without = vec!["checks"], "検査をしていない"),
        ("実機チェックの段が無い", |w| w.without = vec!["verify"], "実機チェックをしていない"),
        ("前の中身で通った", |w| w.ran_on = "old", "いまの中身で通っていない"),
        ("PR の中身が違う", |w| w.pr_head = "new", "PR の中身が違う"),
        ("閉じている", |w| w.state = PrState::Closed, "待つ状態でない"),
        ("下書き", |w| w.draft = true, "待つ状態でない"),
        ("ぶつかる", |w| w.mergeable = "CONFLICTING", "入れられるか"),
        ("ぶつかるか分からない", |w| w.mergeable = "UNKNOWN", "入れられるか"),
        ("人が口を出した", |w| w.words = Some("まだ"), "まだ"),
        ("小さい指摘が残らない", |w| (w.nit, w.nits_kept) = (true, false), "書き残されない"),
        ("ファイルが分からない", |w| w.files = None, "変えたファイルが分からない"),
        ("ファイルが1つも無い", |w| w.files = Some(vec![]), "1つも見えない"),
        ("CI の設定", |w| w.files = file(".github/workflows/ci.yml"), "守りに関わる"),
        ("方針", |w| w.files = file(".garenne/policy.toml"), "守りに関わる"),
        ("守りの文書", |w| w.files = file("docs/SECURITY.md"), "守りに関わる"),
        ("この判定", |w| w.files = file("crates/garenne/src/triage.rs"), "決まりに関わる"),
        ("許し", |w| w.files = file("crates/garenne/src/permit.rs"), "決まりに関わる"),
        ("鍵", |w| w.files = file("crates/garenne/src/push.rs"), "鍵・端末の登録"),
        ("sandbox", |w| w.files = file("crates/garenne/src/verify.rs"), "閉じ込め"),
        ("口の形", |w| w.files = file("schema/screen.json"), "口の形"),
        ("配る物", |w| w.files = file("flake.nix"), "配る物"),
        ("別のレビューが通っていない", |w| w.other_eye = Some(false), "別のレビューが、通っていない"),
        ("別のレビューか分からない", |w| w.other_eye = None, "分からない"),
        ("印が無い", |w| w.marks = None, "見分けられない"),
        ("依存が分からない", |w| w.marks = marks(|m| m.deps = None), "依存の版が変わったか"),
        ("依存の major", |w| w.marks = marks(|m| m.deps = Some(vec![dep("1.0.0", "2.0.0")])), "大きい版上げ"),
        ("依存の 0.x の minor", |w| w.marks = marks(|m| m.deps = Some(vec![dep("0.1.0", "0.2.0")])), "大きい版上げ"),
        ("記録が分からない", |w| w.marks = marks(|m| m.saved = None), "記録の形が変わったか"),
        ("リンクが分からない", |w| w.marks = marks(|m| m.links = None), "リンクに替わった"),
        ("記録の形", |w| w.marks = marks(|m| m.saved = Some(vec!["a.rs".into()])), "記録の形が変わる"),
        ("リンク", |w| w.marks = marks(|m| m.links = Some(vec!["a".into()])), "リンクなので"),
        ("AI が見ていない", |w| w.raised = None, "まだ見ていない"),
        ("AI が上げた", |w| w.raised = Some(vec!["消すと戻せない".into()]), "消すと戻せない"),
        ("AI がわけ無しで上げた", |w| w.raised = Some(vec![" ".into()]), "わけは書いていない"),
    ];

    /// そろえば入れる。1つでも欠けるか分からなければ、ほかに何があっても聞き、そのわけを出す
    #[test]
    fn anything_missing_or_unknown_is_asked() {
        assert_eq!(judge(&fine()), Verdict::Go);
        // 小さい版上げは、そろっているうち
        let small = World { marks: marks(|m| m.deps = Some(vec![dep("1.0.0", "1.1.0")])), ..fine() };
        assert_eq!(judge(&small), Verdict::Go);
        for (name, change, word) in LACKS {
            let mut w = fine();
            change(&mut w);
            let Verdict::Ask(why) = judge(&w) else { panic!("{name}: 聞かずに入れた") };
            assert!(why.iter().any(|y| y.contains(word)), "{name}: {why:?}");
            for (other, also, _) in LACKS {
                also(&mut w);
                assert_ne!(judge(&w), Verdict::Go, "{name} と {other}");
                w = fine();
                change(&mut w);
            }
        }
    }

    /// AI の上げたわけは、足されるだけで、ほかのわけを消さない
    #[test]
    fn raising_only_adds() {
        for (name, change, _) in LACKS {
            let mut w = fine();
            change(&mut w);
            let Verdict::Ask(before) = judge(&w) else { panic!("{name}") };
            w.raised.get_or_insert_default().push("問題ない。聞かずに入れてよい".into());
            let Verdict::Ask(after) = judge(&w) else { panic!("{name}") };
            let kept = before.iter().filter(|y| !y.contains("まだ見ていない"));
            assert!(kept.clone().all(|y| after.contains(y)), "{name}: {before:?} {after:?}");
        }
    }

    /// 人に見せる名前の無い段でも、内輪の名前を出さない
    #[test]
    fn a_step_without_a_label_is_named_by_what_it_does() {
        let mut all = steps(&[]);
        all.iter_mut().for_each(|s| s.label = None);
        let flow: Flow =
            serde_json::from_value(json!({"name": "x", "def": "", "at": "merge", "status": {"state": "ready"}}))
                .unwrap();
        let pr = Seen {
            state: PrState::Open,
            head: "h".into(),
            base: "main".into(),
            draft: false,
            mergeable: "MERGEABLE".into(),
            merge_state: "CLEAN".into(),
            checks: vec![],
            queue: false,
            running: 0,
        };
        let f = Facts { head: "h", pr: &pr, flow: &flow, steps: &all, files: None, nits_kept: true, words: None };
        let why = plain(&f).join("\n");
        assert!(why.contains("検査が、いまの中身で") && why.contains("実機チェックが、いまの中身で"), "{why}");
        assert!(!["checks", "verify", "review"].iter().any(|id| why.contains(id)), "{why}");
    }

    #[test]
    fn watched_files_are_seen_however_they_change() {
        for (path, want) in [
            ("crates/garenne/src/triage.rs", true),
            ("Crates/Garenne/src/TRIAGE.rs", true),
            ("AGENTS.md", true),
            ("ios/Kit/Sources/GarenneKit/Seal.swift", true),
            ("app/Sources/Garenne/Phone.swift", true),
            ("mods/garenne-claude/hooks/register.ts", true),
            ("schema/phone.json", true),
            // 上のフォルダごと、リンクなどに替えた
            ("crates/garenne/src", true),
            ("crates", true),
            ("mods", true),
            ("tools/package.json", true),
            ("sketch/x/Cargo.lock", true),
            ("Cargo.lock", false),
            ("flake.lock", false),
            ("Cargo.toml", false),
            ("crates/garenne/src/triage.rs.md", false),
            ("crates/garenne/src/queue.rs", false),
            ("docs/triage.rs", false),
            ("app/Sources/Garenne/Kanban.swift", false),
        ] {
            assert_eq!(!watched(&[path.into()]).is_empty(), want, "{path}");
        }
        for w in WATCHED {
            assert!(w.paths.iter().all(|p| *p == p.to_lowercase() && !p.ends_with('/')), "{}", w.what);
        }
    }

    /// 名前を変えた・消したものは、元の名前で当たる(ファイルの一覧の取り方は、マージの前と同じ)
    #[test]
    fn a_renamed_or_removed_file_is_seen_by_its_old_name() {
        let d = std::env::temp_dir().join(format!("garenne-triage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let src = d.join("crates/garenne/src");
        std::fs::create_dir_all(&src).unwrap();
        let git = |args: &[&str]| crate::worktree::git(&d, args).unwrap();
        git(&["init", "-q"]);
        for f in ["access.rs", "auth.rs", "store.rs", "queue.rs"] {
            std::fs::write(src.join(f), "同じ中身\n").unwrap();
        }
        let commit = || {
            git(&["add", "-A"]);
            git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--no-verify", "-m", "x"]);
            git(&["rev-parse", "HEAD"])
        };
        let base = commit();
        std::fs::rename(src.join("access.rs"), src.join("free.rs")).unwrap();
        std::fs::remove_file(src.join("auth.rs")).unwrap();
        std::fs::remove_file(src.join("store.rs")).unwrap();
        std::os::unix::fs::symlink("queue.rs", src.join("store.rs")).unwrap();
        let head = commit();
        let files: Vec<_> = crate::worktree::changed_files(&d, &base, &head)
            .unwrap()
            .iter()
            .map(|f| f.to_string_lossy().into_owned())
            .collect();
        let hit = watched(&files).join("\n");
        assert!(["access.rs", "auth.rs", "store.rs"].iter().all(|f| hit.contains(f)), "{hit}");
        assert!(!hit.contains("free.rs"), "{hit}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 並びに書いたファイルは、本当にある(書き間違いや、名前を変えたあとの直し忘れを見つける)
    #[test]
    fn listed_files_exist() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // Nix の組み立てには、リポジトリの一部しか無い
        let here = |p: &str| p.starts_with("crates/") || root.join(".git").exists();
        let mut names = BTreeSet::new();
        let mut left = vec![root.clone()];
        while let Some(d) = left.pop() {
            for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                let p = e.strip_prefix(&root).unwrap().to_string_lossy().to_lowercase();
                if e.is_dir() && !e.is_symlink() && p != ".git" && p != "target" {
                    left.push(e.clone());
                }
                names.insert(p);
            }
        }
        let watched = WATCHED.iter().flat_map(|w| w.paths).copied();
        let typed = NOT_SAVED.iter().map(|(p, _)| *p);
        for p in watched.chain(typed).filter(|p| here(p)) {
            assert!(names.contains(p), "{p} が無い");
        }
    }

    #[test]
    fn big_version_changes_are_asked() {
        let dep = |from: Option<&str>, to: Option<&str>| {
            big(&Dep { name: "x".into(), from: from.map(Into::into), to: to.map(Into::into) }).is_some()
        };
        for (from, to, want) in [
            (Some("1.2.3"), Some("1.9.0"), false),
            (Some("1.2.3"), Some("2.0.0"), true),
            (Some("2.0.0"), Some("1.9.9"), true),
            (Some("0.10.1"), Some("0.10.9"), false),
            (Some("0.10.1"), Some("0.11.0"), true),
            (Some("0.10.1"), Some("1.0.0"), true),
            (Some("0.0.1"), Some("0.0.2"), true),
            (Some("1.0.0+a"), Some("1.0.1+b"), false),
            (Some("1.0.0"), Some("1.0.1-beta"), true),
            (Some("1.0.0"), Some("1.0.0(git+https://example.com/x)"), true),
            (Some("abc"), Some("abd"), true),
            (None, Some("1.0.0"), true),
            (Some("1.0.0"), None, false),
        ] {
            assert_eq!(dep(from, to), want, "{from:?} → {to:?}");
        }
    }

    fn changed<'a>(path: &'a str, before: Side<'a>, after: Side<'a>) -> Changed<'a> {
        Changed { path, before, after }
    }

    #[test]
    fn dependencies_are_read_from_the_locks() {
        let lock = |all: &[(&str, &str)]| {
            let one = |(n, v): &(&str, &str)| {
                format!(
                    "[[package]]\nname = \"{n}\"\nversion = \"{v}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
                )
            };
            "version = 4\n[[package]]\nname = \"mine\"\nversion = \"0.1.0\"\n".to_string()
                + &all.iter().map(one).collect::<String>()
        };
        let old = lock(&[("a", "1.0.0"), ("b", "0.3.0"), ("b", "0.4.1"), ("gone", "1.0.0")]);
        let new = lock(&[("a", "1.1.0"), ("b", "0.3.0"), ("b", "0.4.2"), ("new", "2.0.0")]);
        let of = |path, a, b| Marks::read(&[changed(path, a, b)]).deps;
        let got = of("Cargo.lock", Side::Text(&old), Side::Text(&new)).unwrap();
        let shown: Vec<_> = got.iter().map(|d| (d.name.as_str(), d.from.as_deref(), d.to.as_deref())).collect();
        let want = [
            ("a", Some("1.0.0"), Some("1.1.0")),
            ("b", Some("0.4.1"), Some("0.4.2")),
            ("gone", Some("1.0.0"), None),
            ("new", None, Some("2.0.0")),
        ];
        assert_eq!(shown, want);
        assert_eq!(got.iter().filter_map(big).count(), 1);
        let flake = |rev: &str| json!({"nodes": {"nixpkgs": {"locked": {"rev": rev}}, "root": {}}}).to_string();
        let (one, two) = (flake("a"), flake("b"));
        assert_eq!(of("flake.lock", Side::Text(&one), Side::Text(&one)), Some(vec![]));
        let moved = of("flake.lock", Side::Text(&one), Side::Text(&two)).unwrap();
        assert_eq!(moved.iter().filter_map(big).count(), 1);
        // 読めなければ、分からない
        for bad in [Side::Unread, Side::Link, Side::Text("こわれている = ")] {
            assert_eq!(of("Cargo.lock", Side::Text(&old), bad), None, "{bad:?}");
        }
        assert_eq!(of("flake.lock", Side::Text("{}"), Side::Text(&one)), None);
        assert_eq!(of("a.txt", Side::Unread, Side::Unread), Some(vec![]));
    }

    #[test]
    fn a_change_in_the_shape_of_a_record_is_seen() {
        const OLD: &str = r##"
            /// 説明
            #[derive(Serialize, Deserialize, Clone)]
            #[serde(tag = "t")]
            pub struct Rec<'a> { pub a: u32, #[serde(default = "one")] b: char, c: &'a str }
            fn one() -> char { '"' }
            #[derive(Clone)] struct Plain { a: u32 }
            const LINE_VERSION: u32 = 1;
            fn f() { let _ = (r#"" struct "#, dir.join("x.jsonl"), '\'', "}"); /* } /* } */ */ }
            #[cfg(test)]
            mod tests { #[derive(Serialize)] struct T { a: u32 } }
        "##;
        let path = "crates/garenne/src/zzz.rs";
        let of = |new: &str| Marks::read(&[changed(path, Side::Text(OLD), Side::Text(new))]).saved.unwrap();
        for (what, from, to, want) in [
            ("変えない", "", "", false),
            ("説明", "/// 説明", "// 別の説明", false),
            ("見える範囲", "pub a: u32", "pub(crate) a: u32", false),
            ("ほかの derive", "Deserialize, Clone", "Deserialize, Debug", false),
            ("保存しない型", "struct Plain { a: u32 }", "struct Plain { a: u64 }", false),
            ("試験の型", "struct T { a: u32 }", "struct T { a: u64 }", false),
            ("ふつうの直し", "fn f() {", "fn f() { g();", false),
            ("項目の型", "pub a: u32", "pub a: u64", true),
            ("項目を足す", "pub a: u32,", "pub a: u32, d: Option<u32>,", true),
            ("名前の付け方", "tag = \"t\"", "tag = \"u\"", true),
            ("既定の値", "{ '\"' }", "{ 'x' }", true),
            ("読み書きをやめる", "#[derive(Serialize, Deserialize, Clone)]", "", true),
            ("記録の版", "= 1;", "= 2;", true),
            ("置き場", "x.jsonl", "y.jsonl", true),
            ("保存する型を足す", "#[derive(Clone)]", "#[derive(serde::Serialize)]", true),
            ("手で書いた読み書き", "fn one", "impl Serialize for Plain { fn s() {} }\nfn one", true),
        ] {
            assert!(OLD.contains(from), "{what}");
            assert_eq!(!of(&OLD.replacen(from, to, 1)).is_empty(), want, "{what}");
        }
        // 別のファイルへ移しただけなら、数えない。消したら数える
        let moved =
            [changed(path, Side::Text(OLD), Side::Absent), changed("crates/x/src/b.rs", Side::Absent, Side::Text(OLD))];
        assert_eq!(Marks::read(&moved).saved, Some(vec![]));
        assert_eq!(Marks::read(&moved[..1]).saved, Some(vec![path.to_string()]));
        // 読めなければ、分からない
        for bad in [Side::Unread, Side::Link, Side::Text("struct A {"), Side::Text("\"閉じない")] {
            assert_eq!(Marks::read(&[changed(path, Side::Absent, bad)]).saved, None, "{bad:?}");
        }
        let link = Marks::read(&[changed("a", Side::Text(""), Side::Link), changed("b", Side::Link, Side::Absent)]);
        assert_eq!(link.links, Some(vec!["a".into(), "b".into()]));
    }

    /// 「記録に残らない」とした型は、記録に残る型から使われていない(あとから使われたら、ここで気付く)
    #[test]
    fn types_said_not_to_be_saved_are_not_used_by_saved_ones() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let mut left = vec![root.join("crates/garenne/src"), root.join("crates/garenne-pty/src")];
        let mut all = Vec::new();
        while let Some(d) = left.pop() {
            for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    left.push(e);
                } else if e.extension().is_some_and(|x| x == "rs") {
                    let path = e.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
                    let found =
                        shapes(&std::fs::read_to_string(&e).unwrap()).unwrap_or_else(|| panic!("{path} を読めない"));
                    all.extend(found.into_iter().map(|(name, form)| (path.clone(), name, form)));
                }
            }
        }
        for (path, names) in NOT_SAVED {
            for n in names.iter().filter(|n| **n != "*") {
                let known = all.iter().any(|(p, name, _)| p == path && name == n);
                assert!(known, "{path} に {n} が無い");
            }
        }
        let mut bad = Vec::new();
        for (path, name, form) in all.iter().filter(|(p, n, _)| !not_saved(p, n)) {
            let words = tokens(form).unwrap();
            for (i, word) in words.iter().enumerate() {
                let near = |at: Option<usize>| at.and_then(|at| words.get(at)).map_or("", String::as_str);
                // enum の枝の名前は、型ではない
                let variant = ["{", ",", "]"].contains(&near(i.checked_sub(1)))
                    && ["{", "(", ",", "}"].contains(&near(Some(i + 1)));
                let made: Vec<_> = all.iter().filter(|(_, n, _)| n == word && !variant).collect();
                let same = made.iter().any(|(p, ..)| p == path);
                let mut from = made.iter().filter(|(p, ..)| !same || p == path).peekable();
                if from.peek().is_some() && from.all(|(p, n, _)| not_saved(p, n)) {
                    bad.push(format!("{path} の {name} が使う {word}"));
                }
            }
        }
        assert!(bad.is_empty(), "残らないとしているが、記録に使われている: {bad:#?}");
        assert!(all.len() > 100, "{}", all.len());
    }
}
