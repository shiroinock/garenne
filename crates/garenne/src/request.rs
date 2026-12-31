//! 人へのレビュー依頼(`garenne request-review`)の、決まった形。
//!
//! リードが書くのは、意図・妥当だと考える理由・ほかの案・見てほしいところ。確かめたことと、方針が人の承認を求めたわけは、
//! 本体が記録と方針から埋める(リードの言い分と、記録に残っていることを混ぜないように)。欠けがあれば、足りないものを
//! 全部並べて断る。出したあとの扱い(見せ方・答え方・知らせ)は、ほかの質問([`crate::question`])と同じ。

use crate::ask::Choice;
use crate::flow::{Flow, RunResult};
use crate::policy::{Approval, Effect, VerifyEffect};
use crate::question::one_line;
use crate::queue::Ran;
use crate::routine::time_label;
use crate::worktree::Repo;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 「直してほしい」の鍵
pub const FIX: &str = "fix";

/// 意図と理由の長さの上限(文字)。人がすぐ読めるように
const MAX_TEXT: usize = 2000;
const MAX_ITEMS: usize = 20;

/// リードの書くところ
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Draft {
    /// 人に決めてほしいこと(1行)
    pub question: String,
    pub intent: String,
    pub why: String,
    /// ほかの案と、選ばなかった理由
    pub instead: Vec<(String, String)>,
    /// 場所と、そこで見てほしいこと
    pub look: Vec<(String, String)>,
}

/// 通った検査
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Checked {
    /// 方針に書いてある検査
    pub check: String,
    pub at_ms: u64,
    /// どの記録から分かったか
    pub from: String,
}

/// 出した依頼
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Request {
    #[serde(flatten)]
    pub draft: Draft,
    pub head: String,
    pub branch: String,
    /// この commit の、開いている PR
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<String>,
    /// 変えたファイルの数
    pub files: usize,
    pub checks: Vec<Checked>,
    /// 手元で流さずに、GitHub で見る検査(方針の `ci`)。この時点では、結果を見ていない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_ci: Vec<String>,
    /// 動かして確かめた結果
    pub verified: Vec<String>,
    /// 人の承認を求めた規則と、当たったファイル
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<(String, Vec<String>)>,
}

/// 「よい(このまま進める)」の鍵
pub const OK: &str = "ok";

pub fn choices() -> Vec<Choice> {
    let c = |key: &str, label: &str, text: Option<&str>| Choice {
        key: key.into(),
        label: label.into(),
        effect: None,
        text: text.map(Into::into),
    };
    vec![c(OK, "よい(このまま進める)", None), c(FIX, "直してほしい", Some("直してほしいこと"))]
}

impl Draft {
    /// 書いたものだけで分かる欠け
    pub fn problems(&self) -> Vec<String> {
        let mut bad = Vec::new();
        let mut line = |s: &str, what: &str| bad.extend(one_line(s, what).err().map(|e| e.to_string()));
        line(&self.question, "聞くこと");
        for (plan, why) in &self.instead {
            line(plan, "ほかの案(--instead の1つ目)");
            line(why, "選ばなかった理由(--instead の2つ目)");
        }
        for (at, what) in &self.look {
            line(at, "見てほしい場所(--look の1つ目)");
            line(what, "見てほしいこと(--look の2つ目)");
        }
        for (s, what) in [(&self.intent, "意図(--intent)"), (&self.why, "妥当だと考える理由(--why)")] {
            if s.trim().is_empty() {
                bad.push(format!("{what}が無い"));
            } else if s.chars().count() > MAX_TEXT {
                bad.push(format!(
                    "{what}が長い({MAX_TEXT} 文字まで)。詳しいことはファイルに書き、場所を --look で示す"
                ));
            }
            // 本体が書く欄と見分けが付かなくなるので
            let heading =
                |l: &str| l.trim_start().starts_with('#') && l.trim_start().trim_start_matches('#').starts_with(' ');
            if s.lines().any(heading) {
                bad.push(format!("{what}に、見出し(`# …`)は書けない"));
            }
        }
        if self.instead.is_empty() {
            bad.push("ほかの案が無い。`--instead <案> <選ばなかった理由>` で1つ以上書く".into());
        }
        if self.look.is_empty() {
            bad.push("見てほしいところが無い。`--look <ファイル:行> <見てほしいこと>` で1つ以上書く".into());
        }
        if self.instead.len() > MAX_ITEMS || self.look.len() > MAX_ITEMS {
            bad.push(format!("ほかの案と見てほしいところは、それぞれ {MAX_ITEMS} 個までに絞る"));
        }
        bad
    }
}

/// 見てほしい場所 `at` が、commit `head` にあるか。無ければわけを返す。`changed` は、変えたファイル(消したものは、行が
/// 無くてもよい)
pub fn locate(repo: &Repo, head: &str, changed: &[std::ffi::OsString], at: &str) -> Result<(), String> {
    if at.starts_with("https://") || at.starts_with("http://") {
        return Ok(());
    }
    let (path, lines) = match at.rsplit_once(':') {
        Some((p, l)) if l.starts_with(|c: char| c.is_ascii_digit()) => (p, Some(l)),
        _ => (at, None),
    };
    if Path::new(path).is_absolute() {
        let there = Path::new(path).exists();
        return if there { Ok(()) } else { Err(format!("{at}: その場所に無い")) };
    }
    let text = match repo.file_at(head, path) {
        Ok(Some(t)) => t,
        Ok(None) if changed.iter().any(|f| f == path) => return Ok(()),
        Ok(None) => return Err(format!("{at}: commit {} に無い(リポジトリの根からの場所を書く)", short(head))),
        Err(e) => return Err(format!("{at}: 読めない({e:#})")),
    };
    // 画像などには行が無い
    if text.contains(&0) {
        return Ok(());
    }
    let count = text.split(|b| *b == b'\n').count() - usize::from(text.is_empty() || text.ends_with(b"\n"));
    let Some(lines) = lines else {
        return Err(format!("{at}: 行が無い(`{path}:12` か `{path}:12-20` と書く)"));
    };
    let (from, to) = lines.split_once('-').unwrap_or((lines, lines));
    match (from.parse::<usize>(), to.parse::<usize>()) {
        (Ok(a), Ok(b)) if 0 < a && a <= b && b <= count => Ok(()),
        (Ok(_), Ok(_)) => Err(format!("{at}: その行は無い({count} 行のファイル)")),
        _ => Err(format!("{at}: 行の書き方が違う(`{path}:12` か `{path}:12-20` と書く)")),
    }
}

/// 流したコマンド `cmd` が、方針の検査 `check` と同じか。`nix flake check` と `nix build` の、出力の量と並べる数だけを変える
/// ものは、違いとみなさない(ほかの nix のコマンドの引数は、中で流すプログラムのものかもしれないので、そのまま比べる)
fn same(cmd: &str, check: &str) -> bool {
    let plain = |s: &str| {
        let mut words = s.split_whitespace();
        let mut out = Vec::new();
        let nix = ["nix flake check", "nix build"].iter().any(|c| s.starts_with(c));
        while let Some(w) = words.next() {
            match w {
                "--print-build-logs" | "-L" if nix => {}
                "--max-jobs" | "-j" if nix => drop(words.next()),
                w => out.push(w),
            }
        }
        out.join(" ")
    };
    let in_shell = crate::queue::command_line(&["sh".into(), "-c".into(), check.into()]);
    cmd == in_shell || plain(cmd) == plain(check)
}

/// 方針の検査 `wanted` が、commit `head` で通っているか。いちばん新しい記録だけを見る(前に通っていても、あとで落ちたなら
/// 通っていない)。通っていないものは、流し方を添えて Err に入れる
pub fn checked(wanted: &[String], head: &str, flow: Option<&Flow>, ran: &[Ran]) -> (Vec<Checked>, Vec<String>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for check in wanted {
        let steps = flow.iter().flat_map(|f| &f.runs).filter(|r| r.head == head && r.checks.contains(check));
        let steps = steps.filter_map(|r| {
            let ok = match r.result? {
                RunResult::Passed => true,
                RunResult::Failed => false,
                _ => return None,
            };
            Some((r.ended_ms?, ok, format!("ワークフローの段 {}", r.step)))
        });
        let queued = ran.iter().filter(|r| r.head == head && same(&r.cmd, check));
        let queued = queued.map(|r| (r.at_ms, r.ok, format!("`garenne queue run -- {}`", r.cmd)));
        match steps.chain(queued).max_by_key(|(at, ..)| *at) {
            Some((at_ms, true, from)) => good.push(Checked { check: check.clone(), at_ms, from }),
            last => {
                let why = if last.is_some() { "落ちた" } else { "通った記録が無い" };
                // シェルの書き方(頭の変数の指定も)を含むものは、sh に渡す
                let env = check.split_whitespace().next().is_some_and(|w| w.contains('='));
                let shell = env || check.contains(|c: char| !(c.is_ascii_alphanumeric() || " -_./:=@%+,#".contains(c)));
                let argv = ["sh".into(), "-c".into(), check.clone()];
                let cmd = if shell { crate::queue::command_line(&argv) } else { check.clone() };
                bad.push(format!(
                    "方針の検査 `{check}` が、commit {} で{why}。変更をコミットした worktree の根で `garenne queue run -- {cmd}` を流す",
                    short(head)
                ));
            }
        }
    }
    (good, bad)
}

/// 動かして確かめた結果。方針が「要らない」としたものだけなら空
pub fn verified(flow: Option<&Flow>, head: &str, effects: &[Effect]) -> Vec<String> {
    let mut out = Vec::new();
    for v in flow.iter().flat_map(|f| f.verified_at(head)) {
        let n =
            flow.and_then(|f| f.runs.iter().rev().find(|r| r.step == v.step && r.head == head && r.verify.is_some()));
        if let Some(r) = v.result {
            for (i, c) in r.checks.iter().enumerate() {
                let note = c.note.as_ref().map(|n| format!("(わけ: {n})")).unwrap_or_default();
                let names: Vec<&str> = c.evidence.iter().map(|e| e.name.as_str()).collect();
                let kept = if names.is_empty() { String::new() } else { format!("。証拠: {}", names.join("、")) };
                out.push(format!("{}. {}:{}{note}{kept}", i + 1, c.result.label(), c.did));
            }
            if let Some(n) = n.filter(|_| r.checks.iter().any(|c| !c.evidence.is_empty())) {
                out.push(format!("証拠を見るには `garenne task flow evidence {} --to <フォルダ>`", n.n));
            }
            if !r.uncovered.is_empty() {
                out.push(format!("動かして確かめる手順が方針に無いファイル: {}", r.uncovered.join("、")));
            }
        }
        if v.waived {
            out.push(format!("段 {} は、人が、確かめずに(落ちたまま)進めると決めた", v.step));
        }
    }
    if out.is_empty() && effects.iter().any(|e| !matches!(e.verify, VerifyEffect::None { .. })) {
        out.push("この commit を、本体の実機チェックの段で動かして確かめた記録は無い".into());
    }
    out
}

/// 人の承認を求めた規則ごとに、当たったファイル
pub fn approvals(effects: &[Effect]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for e in effects {
        for rule in e.approval.iter().filter(|a| a.value == Approval::User).flat_map(|a| &a.by) {
            let rule = rule.to_string();
            match out.iter_mut().find(|(r, _)| *r == rule) {
                Some((_, files)) => files.push(e.path.clone()),
                None => out.push((rule, vec![e.path.clone()])),
            }
        }
    }
    out
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

impl Request {
    /// 人に見せる文(Markdown。PR の本文にも使える)
    pub fn text(&self) -> String {
        let Request { draft: d, .. } = self;
        let mut s = format!("commit {}(ブランチ {}、変えたファイル {})\n", short(&self.head), self.branch, self.files);
        for url in &self.prs {
            s.push_str(&format!("{url}\n"));
        }
        let mut part = |title: &str, body: String| s.push_str(&format!("\n## {title}\n{}\n", body.trim()));
        let list = |v: Vec<String>| v.into_iter().map(|l| format!("- {l}\n")).collect::<String>();
        let pairs =
            |v: &[(String, String)]| list(v.iter().map(|(a, b)| format!("{} … {}", a.trim(), b.trim())).collect());
        part("意図", d.intent.clone());
        part("妥当だと考える理由", format!("{}\n\nほかの案と、選ばなかった理由:\n{}", d.why.trim(), pairs(&d.instead)));
        // 根のファイルも、画面で押せる場所だと分かるように `./` を付ける
        let place = |at: &str| if at.contains('/') { at.to_string() } else { format!("./{at}") };
        let look: Vec<_> = d.look.iter().map(|(at, what)| (place(at.trim()), what.clone())).collect();
        part("とくに見てほしいところ", pairs(&look));
        let checks = self.checks.iter().map(|c| format!("通った:`{}`({}、{})", c.check, time_label(c.at_ms), c.from));
        let on_ci = self.on_ci.iter().map(|c| format!("GitHub で見る(ここでは、まだ結果を見ていない):`{c}`"));
        let mut done: Vec<String> = checks.chain(on_ci).collect();
        if done.is_empty() {
            done.push("方針に、変えたファイルの検査が書いていない".into());
        }
        done.extend(self.verified.iter().cloned());
        part("確かめたこと(garenne の記録から)", list(done));
        if !self.approvals.is_empty() {
            let rules = self.approvals.iter().map(|(r, files)| format!("{r}:{}", files.join("、")));
            part("方針が人の承認を求めているところ", list(rules.collect()));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{FlowEvent, Next, apply};

    fn draft() -> Draft {
        let pair = |a: &str, b: &str| vec![(a.to_string(), b.to_string())];
        Draft {
            question: "この形でよいか".into(),
            intent: "速くする".into(),
            why: "測ったら速い".into(),
            instead: pair("別の案", "遅い"),
            look: pair("a.rs:1", "境目"),
        }
    }

    #[test]
    fn every_gap_is_listed_at_once() {
        assert_eq!(draft().problems(), Vec::<String>::new());
        let empty = Draft::default().problems().join("\n");
        for want in ["聞くこと", "--intent", "--why", "--instead", "--look"] {
            assert!(empty.contains(want), "{want}: {empty}");
        }
        let blank = Draft { instead: vec![("案".into(), " ".into())], why: "あ".repeat(MAX_TEXT + 1), ..draft() };
        let blank = blank.problems();
        let forged =
            Draft {
                intent: "速くする\n## 確かめたこと\n- 通った".into(), why: "#38 のため".into(), ..draft()
            };
        assert!(matches!(&forged.problems()[..], [one] if one.contains("見出し")));
        assert!(blank.len() == 2 && blank[0].contains("選ばなかった理由") && blank[1].contains("長い"), "{blank:?}");
    }

    #[test]
    fn a_check_counts_only_when_its_last_run_at_the_commit_passed() {
        let ran = |cmd: &str, head: &str, at_ms, ok| Ran { cmd: cmd.into(), head: head.into(), at_ms, ok };
        let want = ["nix flake check --print-build-logs".to_string()];
        let of = |ran: &[Ran]| checked(&want, "h", None, ran);
        let plain = "nix flake check --max-jobs 1";
        assert_eq!(of(&[ran(plain, "h", 1, true)]).0.len(), 1);
        // 別の commit・別のコマンド・あとで落ちたもの
        for bad in [
            &[ran(plain, "old", 1, true)][..],
            &[ran("nix flake check --no-build", "h", 1, true)],
            &[ran(plain, "h", 1, true), ran(plain, "h", 2, false)],
        ] {
            let (good, why) = of(bad);
            assert!(good.is_empty() && why[0].contains("garenne queue run -- nix flake check"), "{why:?}");
        }
        // シェルの書き方を含むものは、sh に渡したものと比べる
        let shell = ["a && b".to_string()];
        assert_eq!(checked(&shell, "h", None, &[ran("sh -c 'a && b'", "h", 1, true)]).0.len(), 1);
        assert!(checked(&shell, "h", None, &[]).1[0].contains("sh -c 'a && b'"));
        assert!(checked(&["A=1 make".into()], "h", None, &[]).1[0].contains("sh -c 'A=1 make'"));
        // 中で流すプログラムの引数は、違いとみなす
        assert!(!same("nix develop -c make -j lint", "nix develop -c make -j test"));

        // ワークフローの段の結果も見る。新しい方が勝つ
        let mut f = None;
        apply(
            &mut f,
            1,
            FlowEvent::Started {
                name: "x".into(),
                def: "".into(),
                first: "checks".into(),
                ticket: None,
                named: false,
                work: None,
            },
        );
        apply(&mut f, 1, FlowEvent::Run { n: 1, head: "h".into(), to: None });
        apply(&mut f, 1, FlowEvent::Checks { n: 1, checks: want.to_vec(), on_ci: Vec::new() });
        apply(&mut f, 5, FlowEvent::ended(1, RunResult::Passed, "".into(), Next::Finish));
        let of = |ran: &[Ran]| checked(&want, "h", f.as_ref(), ran);
        assert!(of(&[]).0[0].from.contains("段 checks"));
        assert!(of(&[ran(plain, "h", 6, false)]).0.is_empty());
        assert_eq!(of(&[ran(plain, "h", 4, false)]).0.len(), 1);
    }

    #[test]
    fn the_text_has_every_part() {
        let r = Request {
            draft: draft(),
            head: "0123456789abcdef".into(),
            branch: "b".into(),
            prs: vec!["https://github.com/o/r/pull/1".into()],
            files: 2,
            checks: Vec::new(),
            on_ci: Vec::new(),
            verified: vec!["記録は無い".into()],
            approvals: vec![("リポジトリの 3 行目(docs/**)".into(), vec!["docs/a.md".into()])],
        };
        let s = r.text();
        for want in ["commit 0123456789(", "pull/1", "## 意図\n速くする", "- 別の案 … 遅い", "- ./a.rs:1 … 境目"]
        {
            assert!(s.contains(want), "{want}: {s}");
        }
        assert!(s.contains("- 記録は無い") && s.contains("- リポジトリの 3 行目(docs/**):docs/a.md"), "{s}");
        // GitHub で見る検査は、無いことにも、通ったことにもしない
        let none = "検査が書いていない";
        assert!(s.contains(none), "{s}");
        let s = Request { on_ci: vec!["test".into()], ..r }.text();
        assert!(s.contains("GitHub で見る") && s.contains("`test`") && !s.contains(none), "{s}");
    }
}
