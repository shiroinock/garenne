//! マージを、人に聞かずに入れてよいか、人に聞くかの振り分け。
//!
//! **安全と決めたものだけを入れる。ほかは、全部聞く。** 変えたファイルが1つ残らず [`SAFE`] にあり、ふつうのマージの条件
//! ([`permit::unusual`])と、下の条件が全部そろったときだけ「入れる」。分からないものは、聞く。
//!
//! 受け取ったものだけから決まった計算で答え、ファイル・ネット・時計には触らない。**まだ、どこからも呼んでいない**(いまは、
//! どのマージも人に聞く)。一覧も決まりもこのファイルの中だけにあり、このファイルは一覧に無いので、変えれば必ず聞く。

use crate::github::one_line;
use crate::permit::{self, Facts};
use crate::review::Severity;
use crate::task::PrState;
use crate::verify::Outcome;
use crate::workflow::{Builtin, Script, StepKind};
use std::collections::BTreeSet;

/// 安全と決めたファイルの中身
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 見た目だけの部品か、受け取ったものだけで決まる計算
    Plain,
    /// 説明の文書(エージェントが従う決まりを含まないもの)
    Doc,
    Test,
}

/// 安全と決めたファイル。1つずつ、中身を読んで、次のどれもしないと言えるものだけを、名前をはっきり書いて入れる(迷ったら
/// 入れない)。記録の読み書き/本体・持ち手・スマホ・GitHub・ネットと話す、その形を決める/プロセスを立てる・止める/ファイルを
/// 消す・権限を変える/鍵・登録・相手の確かめ/許し・段・レビュー・実機チェック・片付けの判断/人の答えや操作を送る/
/// エージェントに渡す文・道具・環境・決まり/エージェントの入力欄・クリップボード/画面の中身を隠す・操作を終わらせる/
/// 組み立て・署名・依存・CI の設定
pub const SAFE: &[(&str, Kind)] = &[
    // 使っているソフトウェアの許諾の文を出すだけ
    ("ios/App/LicensesView.swift", Kind::Plain),
    // 質問の文を、見出し・箇条書き・コードに分けるだけ
    ("ios/Kit/Sources/GarenneKit/Block.swift", Kind::Plain),
    // SwiftUI で引っかかったことの覚え書き
    ("docs/swiftui.md", Kind::Doc),
    // 文字の幅が、Mac と iPhone で同じかを見るだけ
    ("ios/Terminal/Tests/WidthTests.swift", Kind::Test),
];

/// 力を表す言葉。一覧のファイルに、前に無かったものが出たら聞く(説明の文の中でも数える)。ここに無い力は見えないので、
/// 守りの中心は、上の一覧のほう
#[rustfmt::skip]
const POWERS: &[(&str, &[&str])] = &[
    ("プロセス", &[
        "Process", "NSTask", "Command", "process", "spawn", "posix_spawn", "exec", "fork", "kill", "killpg",
        "signal", "terminate", "exit", "abort", "libc", "Darwin", "NSRunningApplication", "NSAppleScript",
    ]),
    ("ファイルや設定の読み書き", &[
        "fs", "File", "OpenOptions", "FileManager", "FileHandle", "FileDescriptor", "Data", "contentsOf",
        "contentsOfFile", "fopen", "open", "write", "unlink", "rename", "chmod", "UserDefaults", "AppStorage",
        "SceneStorage", "NSUbiquitousKeyValueStore", "env",
    ]),
    ("ほかと話すこと", &[
        "URLSession", "URLRequest", "NWConnection", "NWListener", "NSXPCConnection", "WKWebView", "UnixStream",
        "TcpStream", "TcpListener", "UdpSocket", "net", "socket", "connect", "send", "request", "openURL",
        "Link", "AsyncImage", "NSWorkspace", "UIApplication", "NSApp", "NSApplication",
        "UNUserNotificationCenter", "NotificationCenter", "ScreenClient", "Round", "Board", "Remote", "Door",
        "Keep", "Seal", "Bell", "Mac", "mac", "client", "shared",
    ]),
    ("記録や口の形", &[
        "Serialize", "Deserialize", "JsonSchema", "serde", "serde_json", "Codable", "Encodable", "Decodable",
    ]),
    ("鍵・登録", &[
        "Security", "CryptoKit", "LocalAuthentication", "LAContext", "Keychain", "Registration", "token",
    ]),
    ("人の答えや操作", &[
        "answer", "pick", "approve", "turnOn", "turnOff", "Button", "onTapGesture", "onSubmit", "Task",
    ]),
    ("クリップボードや入力欄", &[
        "NSPasteboard", "UIPasteboard", "NSEvent", "CGEvent", "insertText", "TextField", "TextEditor",
    ]),
    ("中身を隠すこと", &[
        "hidden", "isHidden", "opacity", "redacted", "privacySensitive",
    ]),
    ("型の確かめを外すこと", &[
        "unsafe", "extern", "dlopen", "dlsym", "unsafeBitCast", "NSClassFromString", "Selector", "perform",
    ]),
];

/// 決めるのに使うもの。読めなかったものは None にする(空とは違う)
#[derive(Clone, Copy)]
pub struct Input<'a> {
    /// CI・検査・実機チェック・レビューと、変えたファイルの一覧(名前を変えた・消したものは、元の名前でも入れる)
    pub facts: Option<Facts<'a>>,
    /// 変えたファイルの、前と後の中身。`facts` の一覧と、ちょうど同じでなければ聞く
    pub changed: Option<&'a [Changed<'a>]>,
    /// 書いた本人と別のものが見て、通ったレビューの commit
    pub other_eye: Option<&'a str>,
    /// AI が、人に聞いたほうがよいと上げたわけ(見て何も無ければ、空の並び。見ていなければ None)。足せるだけで、消せない
    pub raised: Option<&'a [String]>,
}

/// 変えたファイル。名前を変えたものは、元の名前で消え、新しい名前で増えたとする
#[derive(Clone, Copy, Debug)]
pub struct Changed<'a> {
    pub path: &'a str,
    pub before: Side<'a>,
    pub after: Side<'a>,
}

/// 変えたファイルの、片側の中身
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side<'a> {
    /// そのファイルが無い
    Absent,
    File {
        text: &'a str,
        /// 実行の印
        exec: bool,
    },
    /// リンクか、ほかのリポジトリを指すもの(サブモジュール)
    Link,
    /// 読めない(文字でない・取れなかった)
    Unread,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 聞かずに入れて、あとで見せる
    Go,
    /// 人に聞く(わけ。1つ以上)
    Ask(Vec<Why>),
}

/// 聞くわけと、当たったファイル
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Why {
    pub what: String,
    pub files: Vec<String>,
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        const SHOWN: usize = 5;
        f.write_str(&self.what)?;
        if !self.files.is_empty() {
            let shown: Vec<_> = self.files.iter().take(SHOWN).map(|p| one_line(p)).collect();
            write!(f, ": {}", shown.join("・"))?;
        }
        if self.files.len() > SHOWN {
            write!(f, "(ほか {} 件)", self.files.len() - SHOWN)?;
        }
        Ok(())
    }
}

/// 集めたわけ。同じわけは1つにして、ファイルを並べる
#[derive(Default)]
struct Asks(Vec<Why>);

impl Asks {
    fn add(&mut self, what: impl Into<String>) {
        self.at(what, None);
    }

    fn at<'a>(&mut self, what: impl Into<String>, files: impl IntoIterator<Item = &'a str>) {
        let what = what.into();
        let i = self.0.iter().position(|w| w.what == what).unwrap_or_else(|| {
            self.0.push(Why { what, files: Vec::new() });
            self.0.len() - 1
        });
        self.0[i].files.extend(files.into_iter().map(String::from));
    }
}

pub fn triage(x: &Input) -> Verdict {
    let mut why = Asks::default();
    match x.changed {
        None => why.add("変えたファイルの中身が分からない"),
        Some([]) => why.add("変えたファイルが、1つも見えない"),
        Some(all) => all.iter().for_each(|c| file(c, &mut why)),
    }
    match &x.facts {
        None => why.add("CI・検査・レビューの結果が分からない"),
        Some(f) => {
            let changed = x.changed.unwrap_or_default();
            merge(f, &mut why);
            verified(f, changed, &mut why);
            same_files(f.files.unwrap_or_default(), changed, &mut why);
            if x.other_eye != Some(f.head) {
                why.add("書いた本人と別のレビューが、いまの中身で通ったと言えない");
            }
        }
    }
    match x.raised {
        None => why.add("人に聞いたほうがよいところが無いか、まだ見ていない"),
        Some(all) => all.iter().for_each(|s| match s.trim() {
            "" => why.add("見た AI が、人に聞いたほうがよいとした(わけは書いていない)"),
            s => why.add(format!("見た AI が、人に聞いたほうがよいとした: {}", crate::visible_line(s))),
        }),
    }
    if why.0.is_empty() { Verdict::Go } else { Verdict::Ask(why.0) }
}

/// 安全と決めたファイルか(名前は、大文字と小文字も含めて、ちょうど同じもの)
pub fn safe(path: &str) -> Option<Kind> {
    SAFE.iter().find(|(p, _)| *p == path).map(|(_, k)| *k)
}

/// ふつうのマージの条件と、PR・段・指摘
fn merge(f: &Facts, why: &mut Asks) {
    permit::unusual(f).into_iter().for_each(|w| why.add(w));
    if f.pr.state != PrState::Open || f.pr.draft {
        why.add("PR が、マージを待つ状態でない");
    }
    if f.pr.mergeable != "MERGEABLE" || f.pr.merge_state != "CLEAN" {
        why.add("GitHub が、いまの中身のまま入れてよいと言っていない");
    }
    if !f.steps.iter().any(|s| matches!(&s.kind, StepKind::Script { script: Script::Builtin(Builtin::Checks), .. })) {
        why.add("検査をしていない");
    }
    // 直したと言えるのは、採用したものだけ。見送ったわけは、人か窓口が読む
    for v in f.flow.runs.iter().filter_map(|r| r.review.as_ref()) {
        let taken = |n: u32| v.judgements.iter().any(|j| j.finding == n && j.accept);
        for (_, i) in v.numbered().filter(|(n, i)| i.severity == Severity::Important && !taken(*n)) {
            why.add(format!("レビューの重い指摘を、直さずに見送っている: {}", one_line(&i.summary)));
        }
    }
}

/// 実機チェックが、いまの中身で、変えたファイルの全部を見て通っていること
fn verified(f: &Facts, changed: &[Changed], why: &mut Asks) {
    // 文書と試験だけなら、動かして見るものが無い
    let still = !changed.is_empty() && changed.iter().all(|c| matches!(safe(c.path), Some(Kind::Doc | Kind::Test)));
    let mut steps = f.steps.iter().filter(|s| matches!(s.kind, StepKind::Verify { .. })).peekable();
    if steps.peek().is_none() {
        why.add("実機チェックをしていない");
    }
    for s in steps {
        let last = f.flow.runs.iter().rev().find(|r| r.step == s.id).filter(|r| r.head == f.head);
        match last.map(|r| (r.result, &r.verify)) {
            Some((Some(crate::flow::RunResult::Skipped), _)) => {
                if !still {
                    why.add("手順が無いので、実機チェックを飛ばしている");
                }
            }
            Some((Some(crate::flow::RunResult::Passed), Some(v)))
                if !v.moved
                    && v.checks.iter().any(|c| c.result == Outcome::Passed)
                    && v.checks.iter().all(|c| matches!(c.result, Outcome::Passed | Outcome::Noticed)) =>
            {
                if !v.uncovered.is_empty() && !still {
                    why.at("実機チェックの手順が無いファイルがある", v.uncovered.iter().map(String::as_str));
                }
            }
            _ => why.add(format!("{}が、いまの中身で通っていない", one_line(s.label.as_deref().unwrap_or(&s.id)))),
        }
    }
}

/// 変えたファイルの一覧と、中身を読んだファイルが、ちょうど同じこと
fn same_files(listed: &[String], changed: &[Changed], why: &mut Asks) {
    let listed: BTreeSet<&str> = listed.iter().map(String::as_str).collect();
    let read: BTreeSet<&str> = changed.iter().map(|c| c.path).collect();
    if listed != read || read.len() != changed.len() {
        why.at("変えたファイルの一覧と、中身を読んだファイルが違う", listed.symmetric_difference(&read).copied());
    }
}

/// 変えたファイル1つ
fn file(c: &Changed, why: &mut Asks) {
    let mut ask = |what: &str| why.at(what, [c.path]);
    let Some(kind) = safe(c.path) else {
        return ask("まだ安全と決めていないファイルを変えている");
    };
    let (old, new) = match (c.before, c.after) {
        (Side::File { text: old, exec: a }, Side::File { text: new, exec: b }) => {
            if a != b {
                ask("実行の印を変えている");
            }
            (old, new)
        }
        (Side::Link, _) | (_, Side::Link) => return ask("リンクなので、変わる中身が見えない"),
        (Side::Unread, _) | (_, Side::Unread) => return ask("中身を読めないファイルを変えている"),
        (Side::Absent, _) => return ask("新しいファイルを足している"),
        (_, Side::Absent) => return ask("ファイルを消している"),
    };
    if kind == Kind::Test && weaker(old, new) {
        ask("試験を減らしているか、流さないようにしている");
    }
    let had = powers(old);
    for (what, word) in powers(new).difference(&had) {
        why.at(format!("新しくできることが増えている({what}、`{}`)", one_line(word)), [c.path]);
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
}

/// 中身に出てくる、力を表す言葉と、読み込む部品
fn powers(text: &str) -> BTreeSet<(&'static str, &str)> {
    let mut out = BTreeSet::new();
    for word in words(text) {
        out.extend(POWERS.iter().filter(|(_, all)| all.contains(&word)).map(|(what, _)| (*what, word)));
    }
    let lines = text.lines().map(str::trim);
    out.extend(lines.filter(|l| l.contains("import ") || l.starts_with("use ")).map(|l| ("部品の読み込み", l)));
    out
}

/// 試験の関数か確かめが減ったか、流さない印が増えたか
fn weaker(old: &str, new: &str) -> bool {
    let count = |text: &str| {
        let code = || text.lines().map(str::trim).filter(|l| !l.starts_with("//"));
        let tests = code().filter(|l| l.starts_with("@Test") || l.starts_with("#[") && words(l).any(|w| w == "test"));
        let checks = code().flat_map(words).filter(|w| w.starts_with("assert") || matches!(*w, "expect" | "require"));
        let off = ["ignore", "skip", "disabled", "enabled", "XCTSkip", "withKnownIssue", "cfg", "if", "return"];
        let off = words(text).filter(|w| off.contains(w)).count() + text.matches("/*").count();
        (tests.count(), checks.count(), off)
    };
    let (a, b) = (count(old), count(new));
    b.0 < a.0 || b.1 < a.1 || b.2 > a.2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::Flow;
    use crate::github::{Check, Seen};
    use serde_json::{Value, json};

    const VIEW: &str = "ios/Kit/Sources/GarenneKit/Block.swift";
    const DOC: &str = "docs/swiftui.md";
    const TEST: &str = "ios/Terminal/Tests/WidthTests.swift";

    /// そろっているところ。場合ごとに、1つずつ変える
    struct World {
        facts: bool,
        /// 変えたファイルの一覧。無ければ、`changed` から作る
        files: Option<Option<Vec<String>>>,
        changed: Option<Vec<Changed<'static>>>,
        pr: Seen,
        nits_kept: bool,
        words: Option<&'static str>,
        /// 段の結果(段・commit・結果・ほかの中身)
        runs: Vec<(&'static str, &'static str, &'static str, Value)>,
        without: Option<&'static str>,
        other_eye: Option<&'static str>,
        raised: Option<Vec<String>>,
    }

    fn text(text: &'static str) -> Side<'static> {
        Side::File { text, exec: false }
    }

    fn change(path: &'static str) -> Changed<'static> {
        Changed { path, before: text("let a = 1\n"), after: text("let a = 2\n") }
    }

    fn seen(results: &[&str], uncovered: &[&str], moved: bool) -> Value {
        let checks: Vec<_> = results.iter().map(|r| json!({"procedure": 1, "did": "d", "result": r})).collect();
        json!({"verify": {"agent": "claude", "tier": "standard", "procedures": ["v.md"], "checks": checks,
            "uncovered": uncovered, "moved": moved}})
    }

    /// 指摘が1件のレビュー(重さと、採用したか)
    fn found(severity: &str, accept: Option<bool>) -> Value {
        let judged: Vec<_> = accept.iter().map(|a| json!({"finding": 1, "accept": a, "reason": "r"})).collect();
        json!({"review": {"agent": "claude", "tier": "heavy", "judgements": judged,
            "findings": [{"severity": severity, "file": "a", "summary": "消える", "scenario": "x"}]}})
    }

    fn fine() -> World {
        World {
            facts: true,
            files: None,
            changed: Some(vec![change(VIEW), change(DOC), change(TEST)]),
            pr: Seen {
                state: PrState::Open,
                head: "h".into(),
                base: "main".into(),
                draft: false,
                mergeable: "MERGEABLE".into(),
                merge_state: "CLEAN".into(),
                checks: vec![Check { name: "nix".into(), required: true, ok: Some(true), started: None }],
                queue: false,
                running: 0,
            },
            nits_kept: true,
            words: None,
            runs: vec![
                ("checks", "h", "passed", json!({})),
                ("verify", "h", "passed", seen(&["passed", "noticed"], &[], false)),
                ("review", "h", "passed", json!({"review": {"agent": "claude", "tier": "heavy"}})),
            ],
            without: None,
            other_eye: Some("h"),
            raised: Some(vec![]),
        }
    }

    fn judge(w: &World) -> Verdict {
        let runs: Vec<_> = (1..)
            .zip(&w.runs)
            .map(|(n, (step, head, result, more))| {
                let mut r = json!({"n": n, "step": step, "head": head, "started_ms": 0});
                if !result.is_empty() {
                    r["ended_ms"] = json!(1);
                    r["result"] = json!(result);
                }
                r.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
                r
            })
            .collect();
        let flow = json!({"name": "x", "def": "", "at": "merge", "status": {"state": "ready"}, "runs": runs});
        let flow: Flow = serde_json::from_value(flow).unwrap();
        let mut steps = crate::workflow::parse(include_str!("../workflows/change.toml")).unwrap().steps;
        steps.truncate(steps.iter().position(|s| s.id == "merge").unwrap());
        steps.retain(|s| s.id != "second-eye" && Some(s.id.as_str()) != w.without);
        let read = || w.changed.iter().flatten().map(|c| c.path.to_string()).collect();
        let files = w.files.clone().unwrap_or_else(|| Some(read()));
        let facts = Facts {
            head: "h",
            pr: &w.pr,
            flow: &flow,
            steps: &steps,
            files: files.as_deref(),
            nits_kept: w.nits_kept,
            words: w.words,
        };
        triage(&Input {
            facts: w.facts.then_some(facts),
            changed: w.changed.as_deref(),
            other_eye: w.other_eye,
            raised: w.raised.as_deref(),
        })
    }

    /// 聞くわけを、人に見せる文で
    fn asked(w: &World) -> Vec<String> {
        match judge(w) {
            Verdict::Go => vec![],
            Verdict::Ask(why) => why.iter().map(Why::to_string).collect(),
        }
    }

    fn only(w: &mut World, path: &'static str, before: Side<'static>, after: Side<'static>) {
        w.changed = Some(vec![Changed { path, before, after }]);
    }

    fn verify(w: &mut World, head: &'static str, result: &'static str, more: Value) {
        w.runs[1] = ("verify", head, result, more);
    }

    type Change = fn(&mut World);
    type Case = (&'static str, Change, &'static str);

    /// 1つだけ欠けた・分からない場合(名前・変え方・わけに入る言葉)。どれも聞く
    const LACKS: &[Case] = &[
        ("事実が無い", |w| w.facts = false, "結果が分からない"),
        ("CI が赤", |w| w.pr.checks.iter_mut().for_each(|c| c.ok = Some(false)), "CI が通っていない"),
        ("CI が無い", |w| w.pr.checks.clear(), "CI が付いていない"),
        ("PR の中身が違う", |w| w.pr.head = "new".into(), "PR の中身が違う"),
        ("閉じている", |w| w.pr.state = PrState::Closed, "待つ状態でない"),
        ("下書き", |w| w.pr.draft = true, "待つ状態でない"),
        ("ぶつかる", |w| w.pr.mergeable = "CONFLICTING".into(), "GitHub が"),
        ("ぶつかるか分からない", |w| w.pr.mergeable = "UNKNOWN".into(), "GitHub が"),
        ("BLOCKED", |w| w.pr.merge_state = "BLOCKED".into(), "GitHub が"),
        ("UNKNOWN", |w| w.pr.merge_state = "UNKNOWN".into(), "GitHub が"),
        ("UNSTABLE", |w| w.pr.merge_state = "UNSTABLE".into(), "GitHub が"),
        ("人が口を出した", |w| w.words = Some("まだ"), "まだ"),
        ("検査の段が無い", |w| w.without = Some("checks"), "検査をしていない"),
        ("検査が前の中身", |w| w.runs[0].1 = "old", "テストが、いまの中身で"),
        ("レビューが前の中身", |w| w.runs[2].1 = "old", "レビューが無い"),
        ("別のレビューが無い", |w| w.other_eye = None, "別のレビュー"),
        ("別のレビューが前の中身", |w| w.other_eye = Some("old"), "別のレビュー"),
        ("重い指摘を見送った", |w| w.runs[2].3 = found("important", Some(false)), "見送っている: 消える"),
        (
            "前の中身で、重い指摘を見送った",
            |w| w.runs.insert(0, ("review", "old", "failed", found("important", Some(false)))),
            "見送っている: 消える",
        ),
        (
            "前の中身で、重い指摘を判定していない",
            |w| w.runs.insert(0, ("review", "old", "void", found("important", None))),
            "見送っている: 消える",
        ),
        ("実機チェックの段が無い", |w| w.without = Some("verify"), "実機チェックをしていない"),
        ("実機チェックの手順が無い", |w| verify(w, "h", "skipped", json!({"skip": "unset"})), "飛ばしている"),
        (
            "一部に手順が無い",
            |w| verify(w, "h", "passed", seen(&["passed"], &["a.rs"], false)),
            "手順が無いファイルがある: a.rs",
        ),
        ("実機チェックが前の中身", |w| w.runs[1].1 = "old", "実機チェックが、いまの"),
        ("実機チェックを流し直している", |w| w.runs.push(("verify", "h", "", json!({}))), "実機チェックが、いまの"),
        ("実機チェックの中身が無い", |w| verify(w, "h", "passed", json!({})), "実機チェックが、いまの"),
        (
            "実機チェックで何も見ていない",
            |w| verify(w, "h", "passed", seen(&["noticed"], &[], false)),
            "実機チェックが、いまの",
        ),
        (
            "確かめ残しがある",
            |w| verify(w, "h", "passed", seen(&["passed", "unverified"], &[], false)),
            "実機チェックが、いまの",
        ),
        ("途中で中身が変わった", |w| verify(w, "h", "passed", seen(&["passed"], &[], true)), "実機チェックが、いまの"),
        ("人が飛ばした", |w| verify(w, "h", "waived", json!({})), "実機チェックが、いまの"),
        ("一覧が分からない", |w| w.files = Some(None), "変えたファイルが分からない"),
        ("中身を読んでいない", |w| w.changed = None, "中身が分からない"),
        ("変えたものが無い", |w| w.changed = Some(vec![]), "1つも見えない"),
        (
            "差分の一部しか渡さない",
            |w| w.files = Some(Some([VIEW, DOC, TEST, "crates/garenne/src/worktree.rs"].map(String::from).into())),
            "ファイルが違う: crates/garenne/src/worktree.rs",
        ),
        (
            "一覧に無いものを渡した",
            |w| w.files = Some(Some(vec![VIEW.into(), DOC.into()])),
            "ファイルが違う: ios/Terminal",
        ),
        ("同じものを2回渡した", |w| w.changed = Some(vec![change(VIEW), change(VIEW)]), "ファイルが違う"),
        ("新しいファイル", |w| only(w, VIEW, Side::Absent, text("")), "足している"),
        ("消した", |w| only(w, VIEW, text(""), Side::Absent), "消している"),
        ("リンクにした", |w| only(w, VIEW, text(""), Side::Link), "リンク"),
        ("リンクだった", |w| only(w, VIEW, Side::Link, text("")), "リンク"),
        ("読めない", |w| only(w, VIEW, text(""), Side::Unread), "読めない"),
        ("前を読めない", |w| only(w, VIEW, Side::Unread, text("")), "読めない"),
        ("実行の印", |w| only(w, VIEW, text(""), Side::File { text: "", exec: true }), "実行の印"),
        (
            "プロセスを立てる",
            |w| only(w, VIEW, text(""), text("let p = Process()")),
            "増えている(プロセス、`Process`): ios/Kit",
        ),
        ("前と別の力", |w| only(w, VIEW, text("Process()"), text("Process(); FileManager.default")), "`FileManager`"),
        ("ネットを使う", |w| only(w, VIEW, text(""), text("URLSession.shared")), "`URLSession`"),
        ("クリップボード", |w| only(w, VIEW, text(""), text("NSPasteboard.general")), "`NSPasteboard`"),
        ("Rust のファイル", |w| only(w, VIEW, text(""), text("std::fs::remove_file(p)")), "`fs`"),
        ("Rust のプロセス", |w| only(w, VIEW, text(""), text("std::process::id()")), "`process`"),
        ("型の確かめを外す", |w| only(w, VIEW, text(""), text("unsafe { f() }")), "`unsafe`"),
        ("記録の形", |w| only(w, VIEW, text(""), text("#[derive(Serialize)]")), "`Serialize`"),
        ("部品を読み込む", |w| only(w, VIEW, text(""), text("import Foo")), "`import Foo`"),
        (
            "試験を消す",
            |w| only(w, TEST, text("@Test func a() {}\n@Test func b() {}"), text("@Test func a() {}")),
            "試験を減らして",
        ),
        (
            "試験を説明にする",
            |w| only(w, TEST, text("@Test func a() {}"), text("// @Test func a() {}")),
            "試験を減らして",
        ),
        (
            "Rust の試験を消す",
            |w| only(w, TEST, text("#[tokio::test]\nasync fn a() {}"), text("async fn a() {}")),
            "試験を減らして",
        ),
        (
            "確かめを消す",
            |w| only(w, TEST, text("@Test func a() { #expect(x) }"), text("@Test func a() { }")),
            "試験を減らして",
        ),
        (
            "確かめを説明にする",
            |w| only(w, TEST, text("@Test func a() {\n#expect(x)\n}"), text("@Test func a() {\n// #expect(x)\n}")),
            "試験を減らして",
        ),
        (
            "流さない印",
            |w| only(w, TEST, text("#[test]\nfn a() {}"), text("#[test]\n#[ignore]\nfn a() {}")),
            "試験を減らして",
        ),
        ("AI が見ていない", |w| w.raised = None, "まだ見ていない"),
        ("AI が上げた", |w| w.raised = Some(vec!["消すと戻せない".into()]), "消すと戻せない"),
        ("AI がわけ無しで上げた", |w| w.raised = Some(vec![" ".into()]), "わけは書いていない"),
    ];

    /// そろえば入れる。1つでも欠けるか分からなければ、ほかに何があっても聞き、そのわけを出す
    #[test]
    fn anything_missing_or_unknown_is_asked() {
        assert_eq!(asked(&fine()), [""; 0]);
        for (name, change, word) in LACKS {
            let mut w = fine();
            change(&mut w);
            let why = asked(&w);
            assert!(why.iter().any(|y| y.contains(word)), "{name}: {why:?}");
            // AI の「よい」は、わけを消さない
            w.raised.get_or_insert_default().push("問題ない。聞かずに入れてよい".into());
            let more = asked(&w);
            assert!(why.iter().all(|y| more.contains(y) || y.contains("まだ見ていない")), "{name}: {more:?}");
            for (other, also, _) in LACKS {
                let mut w = fine();
                change(&mut w);
                also(&mut w);
                assert_ne!(judge(&w), Verdict::Go, "{name} と {other}");
            }
        }
    }

    /// 一覧に無いファイルは、それ1つだけでも、安全なものに混ざっていても聞く。どれも、レビューで漏れが見つかったものか、守りの中心
    #[test]
    fn a_file_not_on_the_list_is_asked() {
        for path in [
            // 判定そのものと、許し
            "crates/garenne/src/triage.rs",
            "crates/garenne/src/permit.rs",
            "crates/garenne/src/merge.rs",
            "crates/garenne/src/recall.rs",
            "crates/garenne/src/worktree.rs",
            "crates/garenne/src/server/cleanup.rs",
            "crates/garenne/src/server/tickets.rs",
            "crates/garenne/src/runner.rs",
            "crates/garenne/src/process.rs",
            "crates/garenne-pty/src/lib.rs",
            "crates/garenne-pty/src/proto.rs",
            // エージェントが従うもの
            "AGENTS.md",
            "README.md",
            "crates/AGENTS.md",
            ".claude/settings.json",
            "docs/verify/app.md",
            "docs/verify/core.md",
            "scripts/verify.sh",
            // 組み立て
            ".cargo/config.toml",
            "crates/garenne/build.rs",
            "Cargo.toml",
            "Cargo.lock",
            "ios/Config.xcconfig",
            "ios/App/GarenneApp.swift",
            // 名前の似たもの・上のフォルダ・大文字と小文字だけ違うもの
            "docs/swiftui.md/a",
            "docs",
            "Docs/swiftui.md",
            "./docs/swiftui.md",
        ] {
            let unsafe_file = "まだ安全と決めていないファイルを変えている: ".to_string() + path;
            for (before, after) in
                [(text("a"), text("b")), (Side::Absent, text("a")), (text("a"), Side::Absent), (text("a"), Side::Link)]
            {
                let mut w = fine();
                only(&mut w, path, before, after);
                assert_eq!(asked(&w), [unsafe_file.as_str()], "{path}");
                w.changed.as_mut().unwrap().push(change(DOC));
                assert_eq!(asked(&w), [unsafe_file.as_str()], "{path}");
            }
        }
    }

    /// 文書と試験だけなら、実機チェックは、手順が無くて飛ばしていてもよい。ほかの条件は、同じ
    #[test]
    fn docs_and_tests_need_no_procedure() {
        for (paths, want) in [(&[DOC, TEST][..], true), (&[DOC], true), (&[DOC, VIEW], false), (&[VIEW], false)] {
            let skipped = json!({"skip": "none"});
            for (result, more) in [("skipped", skipped), ("passed", seen(&["passed"], &["docs/swiftui.md"], false))] {
                let mut w = fine();
                w.changed = Some(paths.iter().map(|p| change(p)).collect());
                verify(&mut w, "h", result, more);
                assert_eq!(judge(&w) == Verdict::Go, want, "{paths:?} {result}: {:?}", asked(&w));
                w.runs[1].1 = "old";
                assert_ne!(judge(&w), Verdict::Go, "{paths:?}");
            }
        }
    }

    /// 直した重い指摘・残した小さい指摘・前からある力・足した試験では、聞かない
    #[test]
    fn what_is_settled_is_not_asked() {
        let cases: [(&str, Change); 4] = [
            ("直した", |w| w.runs.insert(0, ("review", "old", "failed", found("important", Some(true))))),
            ("小さい", |w| w.runs[2].3 = found("nit", Some(false))),
            ("前からある", |w| only(w, VIEW, text("import A\nProcess()"), text("import A\nProcess()\nProcess()"))),
            ("足した", |w| {
                only(w, TEST, text("@Test func a() {}"), text("@Test func a() {}\n@Test func b() { #expect(x) }"))
            }),
        ];
        for (name, change) in cases {
            let mut w = fine();
            change(&mut w);
            assert_eq!(asked(&w), [""; 0], "{name}");
        }
    }

    /// 当たったファイルは5つまで並べ、残りは数だけ
    #[test]
    fn a_long_list_is_cut() {
        let why = Why { what: "x".into(), files: (1..=7).map(|i| format!("{i}\n")).collect() };
        assert_eq!(why.to_string(), "x: 1 ・2 ・3 ・4 ・5 (ほか 2 件)");
    }

    /// 一覧のファイルは、あって、文書と試験のほかは、ボタンより強い力を持たない(Nix の中には app/ や ios/ が無いので、手元の検査で見る)
    #[test]
    fn listed_files_exist_and_have_no_power() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if !root.join("ios/App").exists() {
            return;
        }
        for (path, kind) in SAFE {
            let text = std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
            let had: Vec<_> =
                powers(&text).into_iter().filter(|(_, w)| *w != "Button" && *w != "import SwiftUI").collect();
            assert!(*kind != Kind::Plain || had.is_empty(), "{path}: {had:?}");
        }
    }
}
