//! マージを頼んでよいという許し。
//!
//! いまは、本体がマージを頼めるのは、人が、その commit のマージをよいと言ったときだけ。任せる範囲の表や `merge.toml` が
//! どうなっていても、窓口や本体だけでは決められない。許し([`Permit`])は、ここの1か所([`Permit::human`])でしか作れず、マージを
//! 頼む関数は、これが無いと呼べない。段を「このまま進める」・CI が無くても関門を通してよい、と人が答えたことは、マージの許しに
//! 数えない。
//!
//! 窓口に任せる道は、人の答えだけでなく、人の操作(チケットの取りやめなど)も見る形になってから、ここを開ける。

use crate::flow::{Consent, Flow, RunResult, StepRun};
use crate::github::{Seen, one_line};
use crate::review::Severity;
use crate::workflow::{Builtin, Script, Step, StepKind};

/// ふつうのマージと違うところを見るための事実。`pr` は、頼む直前に GitHub から読んだもの
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub head: &'a str,
    pub pr: &'a Seen,
    pub flow: &'a Flow,
    /// マージの段より前の段
    pub steps: &'a [Step],
    /// 変えたファイル(分からなければ無し)
    pub files: Option<&'a [String]>,
    /// 残した小さい指摘を、マージのあとに issue に書く
    pub nits_kept: bool,
    /// 人が、前に口を出したこと(`Refused::shown`)
    pub words: Option<&'a str>,
}

/// マージを頼んでよいという許し(その commit だけ)
#[derive(Debug)]
pub struct Permit {
    head: String,
}

impl Permit {
    /// 人が、`head` のマージをよいと言っている
    pub fn human(f: &Flow, head: &str) -> Option<Permit> {
        f.consented(Consent::Merge, head).then(|| Permit { head: head.into() })
    }

    pub fn head(&self) -> &str {
        &self.head
    }
}

/// ふつうのマージの条件のうち、そろったと示せないもの(人に聞くときに並べる)。どの条件も、そろったと言えるときだけ外す
pub fn unusual(x: &Facts) -> Vec<String> {
    let mut out: Vec<String> = x.words.iter().map(|w| crate::visible_line(w)).collect();
    if x.pr.head != x.head {
        out.push("確かめた中身と、PR の中身が違う".into());
    }
    // CI:1つ以上付いていて、必須でないものも含めて、全部が通っている
    if x.pr.checks.is_empty() {
        out.push("PR に CI が付いていない".into());
    }
    let open = x.pr.checks.iter().filter(|c| c.ok != Some(true));
    out.extend(open.map(|c| format!("CI が通っていない: {}", one_line(&c.name))));
    // GitHub は、飛ばしたものも通ったものとして返す
    let skipped = x.pr.checks.iter().filter(|c| c.required && c.skipped);
    out.extend(skipped.map(|c| format!("必須の CI が、流されずに飛ばされた: {}", one_line(&c.name))));
    if x.pr.running > 0 {
        out.push("CI が、まだ終わっていない".into());
    }
    // 段:いまの commit で通っている。流さなかったと決まりで言えるものは、レビューのほかなら、よい
    let mut reviewed = false;
    for s in x.steps {
        let name = one_line(s.label.as_deref().unwrap_or(&s.id));
        let mut runs = x.flow.runs.iter().rev().filter(|r| r.step == s.id && r.head == x.head && r.result.is_some());
        let last = runs.next();
        let result = last.and_then(|r| r.result);
        let before = runs.find(|r| r.result != Some(RunResult::Waived));
        match &s.kind {
            StepKind::Review { .. } => {
                let seen = last.filter(|r| r.review.is_some()).or(before);
                out.extend(seen.into_iter().flat_map(unfixed));
                match result {
                    Some(RunResult::Passed) if last.is_some_and(|r| r.review.is_some()) => reviewed = true,
                    // 決めた回数を流したあとの、別の目のレビュー
                    Some(RunResult::Skipped) => {}
                    _ => out.push(format!("{name}が、いまの中身で通っていない")),
                }
            }
            // 人が飛ばすと決めたもの(確かめ残しだけのときも)は、通ったことにしない
            StepKind::Verify { .. }
            | StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. } => match result {
                Some(RunResult::Passed | RunResult::Skipped) => {}
                _ => out.push(format!("{name}が、いまの中身で通っていない")),
            },
            _ => {}
        }
    }
    if !reviewed {
        out.push("いまの中身を見て通ったレビューが無い".into());
    }
    // 残した小さい指摘は、忘れないように書き残せる
    let nits = crate::merge::nits(x.flow).len();
    if nits > 0 && !x.nits_kept {
        out.push(format!(
            "小さい指摘 {nits} 件が、issue に書き残されない(書く先が決まっていないか、表で人に聞くことにしてある)"
        ));
    }
    // 守り
    match x.files {
        None => out.push("変えたファイルが分からない".into()),
        Some(files) => {
            let touched = files.iter().filter(|f| guards(f));
            out.extend(touched.map(|f| format!("守りに関わるファイルを変えている: {}", one_line(f))));
        }
    }
    out
}

/// 必須の検査の中身を決めるものと、CI とリリースが呼ぶもの。検査の設定を変えなくても、ここを変えれば検査を弱められる。足し忘れは
/// 試験で見る(`a_script_newly_called_by_the_checks_must_be_on_the_list`)
const CALLED: &[&str] = &[
    // ビルドとテストに使う道具(crane・nixpkgs)の版。差し替えれば、テストを動かさずに通せる
    "flake.lock",
    "flake.nix",
    // ライセンスの検査。フォルダごとにすると、ほかのリポジトリの `LICENSES/MIT.txt` などにも当たる
    "licenses/check.py",
    "licenses/default.nix",
    "licenses/ghostty.nix",
    "licenses/ghostty.txt",
    "licenses/head.txt",
    "licenses/render.jq",
    "licenses/rust-std.toml",
    "licenses/rust.toml",
    "spec/check.sh",
    "scripts/accept-mcp.py",
    "scripts/app-bundle.sh",
    "scripts/ci-cache-key.sh",
    "scripts/ci-cache.sh",
    "scripts/ci-scope-test.sh",
    "scripts/ci-scope.sh",
    "scripts/ci-spec-changed.sh",
    "scripts/ghosttykit.sh",
    "scripts/ios-device-test.py",
    "scripts/ios-device.py",
    "scripts/ios-sim-test.py",
    "scripts/ios-sim.py",
    "scripts/ios.sh",
    "scripts/left-procs.sh",
    "scripts/mutants.sh",
    "scripts/release-notes.sh",
    "scripts/release.sh",
    "scripts/swiftterm.sh",
    "scripts/test-trust-test.py",
    "scripts/test-trust.py",
];

/// 守りに関わるファイルか:GitHub の設定(CI・持ち主・鍵など)・garenne の方針とワークフロー・守りの文書・[`CALLED`]。どのリポジトリの
/// 変更も、同じ名前で見る。名前を変えた・消したものは、元の名前でも一覧に入る。大文字と小文字は区別しない(macOS では、同じファイルを指しうる)
pub(crate) fn guards(path: &str) -> bool {
    let p = path.to_lowercase();
    // フォルダそのものを、リンクなどに置き換えたときも
    let under = |dir: &str| p == dir || p.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
    // `scripts` や `licenses` を、フォルダごとリンクなどに置き換えたときも
    let called = CALLED.iter().any(|c| p == *c || c.strip_prefix(&p).is_some_and(|r| r.starts_with('/')));
    under(".github") || under(".garenne") || p == "docs/security.md" || called
}

/// 直すと決めたか、まだ決めていない重い指摘。見送ったものは、わけを添えて窓口に出す(窓口が、わけを読んで決める)
fn unfixed(r: &StepRun) -> Vec<String> {
    let Some(v) = &r.review else { return Vec::new() };
    let rejected = |n: u32| v.judgements.iter().any(|j| j.finding == n && !j.accept);
    let open = v.numbered().filter(|(n, f)| f.severity == Severity::Important && !rejected(*n));
    open.map(|(_, f)| format!("直していない重い指摘: {}", one_line(&f.summary))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::Check;
    use serde_json::json;

    const DEF: &str = "description = \"x\"\n\
        [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
        [[step]]\nid = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"verify\"\nkind = \"verify\"\ntier = \"light\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"review\"\nkind = \"review\"\ntier = \"heavy\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\", \"checks\", \"verify\", \"review\"]\non_fail = \"impl\"\n";

    /// 守りのファイルは、変えても・名前を変えても・消しても・フォルダごと置き換えても当たる
    #[test]
    fn guards_are_seen_however_they_change() {
        for (path, want) in [
            (".github/workflows/ci.yml", true),
            (".github/actions/a/action.yml", true),
            (".github/CODEOWNERS", true),
            (".github/nix-cache.pub", true),
            (".github", true),
            (".garenne/policy.toml", true),
            (".Garenne/workflows/change.toml", true),
            ("docs/SECURITY.md", true),
            (".github-notes/a.md", false),
            ("app/.github/a", false),
            ("docs/x.md", false),
        ] {
            assert_eq!(guards(path), want, "{path}");
        }
        let d = std::env::temp_dir().join(format!("garenne-guards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".github")).unwrap();
        std::fs::create_dir_all(d.join(".garenne")).unwrap();
        let git = |args: &[&str]| crate::worktree::git(&d, args).unwrap();
        git(&["init", "-q"]);
        for f in [".github/CODEOWNERS", ".garenne/policy.toml", "a.txt"] {
            std::fs::write(d.join(f), "同じ中身のまま名前を変える\n").unwrap();
        }
        let commit = |m: &str| {
            git(&["add", "-A"]);
            git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--no-verify", "-m", m]);
            git(&["rev-parse", "HEAD"])
        };
        let base = commit("a");
        std::fs::rename(d.join(".github/CODEOWNERS"), d.join("owners.txt")).unwrap();
        std::fs::remove_file(d.join(".garenne/policy.toml")).unwrap();
        let head = commit("b");
        let files = crate::worktree::changed_files(&d, &base, &head).unwrap();
        let hit: Vec<_> = files.iter().map(|f| f.to_string_lossy()).filter(|f| guards(f)).collect();
        assert_eq!(hit, [".garenne/policy.toml", ".github/CODEOWNERS"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn changing_the_flake_needs_a_person() {
        assert!(guards("flake.nix") && guards("Flake.nix") && guards("flake.lock") && !guards("app/flake.nix"));
    }

    #[test]
    fn changing_a_script_the_checks_call_needs_a_person() {
        for p in [
            "scripts/ci-cache.sh",
            "scripts/release.sh",
            "scripts/ios.sh",
            "spec/check.sh",
            "licenses/default.nix",
            "licenses/rust.toml",
            "scripts",
        ] {
            assert!(guards(p), "{p}");
        }
    }

    #[test]
    fn ordinary_files_do_not_need_a_person() {
        for p in [
            "README.md",
            "crates/garenne/src/permit.rs",
            "scripts/verify.sh",
            "scripts/app.sh",
            "scripts/new.sh",
            "spec/merge_permit.qnt",
            "app/scripts/ci-cache.sh",
            "LICENSES/MIT.txt",
        ] {
            assert!(!guards(p), "{p}");
        }
    }

    /// 検査が使うが、一覧に入れないと、わけを付けて決めたもの(中のファイルも)
    const LEFT_OUT: &[(&str, &str)] = &[
        (
            "scripts/verify-all.sh",
            "画面の確かめ(app-trial.yml)。毎晩と、人が始めたときに動く。必須の検査でもリリースでもない",
        ),
        ("scripts/verify.sh", "画面の確かめ。使い方の文にも名前が出る"),
        ("scripts/app-swap.sh", "説明の文に名前が出るだけ(app-bundle.sh)。手元のアプリの入れ替えに使う"),
        ("scripts/env.sh", "このリポジトリのファイルでない(試しの置き場に書き出すもの)"),
        ("scripts/mcp-accept.py", "このリポジトリのファイルでない(使い方の文に出る、前の名前)"),
        ("Resources/ghostty", "このリポジトリのファイルでない(Ghostty のソースの中のもの)"),
        ("crates", "コードとテスト(Cargo.toml でテストを止める設定も)。レビューで見る"),
        ("Cargo.toml", "コード"),
        ("Cargo.lock", "コードの依存"),
        ("LICENSE", "配る物にそのまま入れる文書。CI の動きは変わらない"),
        ("schema", "コードから書き出したもの"),
        ("docs/setup", "コードから書き出したもの"),
        ("app", "コード"),
        ("ios", "コード"),
        ("mods", "コード"),
    ];

    /// 設計のモデル。`spec/check.sh`(検査のしかた)だけを、一覧で見る
    const MODELS: &str = "spec";

    /// ワークフロー・flake.nix・一覧のものが読み込むか呼ぶファイルは、全部、一覧にあるか、わけを付けて外してある
    #[test]
    fn a_script_newly_called_by_the_checks_must_be_on_the_list() {
        let top = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let inside = |dir: &str| -> Vec<String> {
            let all = std::fs::read_dir(top.join(dir)).unwrap_or_else(|e| panic!("{dir}: {e}"));
            all.map(|e| format!("{dir}/{}", e.unwrap().file_name().to_str().unwrap())).collect()
        };
        let flows = inside(".github/workflows");
        assert!(flows.len() >= 4, "{flows:?}");
        let code = |c: &&&str| *c != &"flake.lock" && !c.ends_with(".txt");
        let listed = CALLED.iter().filter(code).map(|c| c.to_string());
        let mut missing = std::collections::BTreeSet::new();
        for from in flows.iter().cloned().chain(listed) {
            let text = std::fs::read_to_string(top.join(&from)).unwrap_or_else(|e| panic!("{from}: {e}"));
            for to in called_in(&from, &text) {
                let left = |p: &str| to == p || to.strip_prefix(p).is_some_and(|r| r.starts_with('/'));
                if !guards(&to) && to != MODELS && !LEFT_OUT.iter().any(|(p, _)| left(p)) {
                    missing.insert(format!("{to}({from} が呼ぶ)"));
                }
            }
        }
        assert!(missing.is_empty(), "検査が呼ぶのに、守りの一覧(CALLED)に無い: {missing:?}");
    }

    const SCRIPT: [&str; 8] = [".sh", ".py", ".js", ".mjs", ".ts", ".rb", ".pl", ".jq"];

    /// `text`(`from` の中身)が読み込むか呼ぶもの。説明の行は見ない。
    ///
    /// `scripts/` の中のものと、[`SCRIPT`] の拡張子のもの(名前だけなら、同じフォルダか、ワークフローなら `scripts/` のもの)。`.nix` では、
    /// `./` か `../` で書いた場所も全部。`scripts/` の外の、ほかの拡張子か、拡張子の無いコマンドは見つけられない
    fn called_in(from: &str, text: &str) -> Vec<String> {
        let part = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
        let own = from.rsplit_once('/').map_or("", |(d, _)| d);
        let dir = if from.starts_with(".github") { "scripts" } else { own };
        let join = |dir: &str, rel: &str| {
            let mut at: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
            for p in rel.split('/').filter(|p| !p.is_empty() && *p != ".") {
                if p == ".." {
                    at.pop();
                } else {
                    at.push(p)
                }
            }
            at.join("/")
        };
        let lines = text.lines().filter(|l| !l.trim_start().starts_with('#'));
        let mut out = Vec::new();
        for w in lines.flat_map(|l| l.split(move |c| !part(c))) {
            // 文の終わりの点は落とす(`./.` は、いちばん上のフォルダ)
            let w = if w.ends_with("/.") { w } else { w.trim_end_matches('.') };
            // `*.test.ts` のような、名前の一部は見ない。`.nix` の `pkgs.jq` は、ファイルでない
            let name = !w.starts_with('.') || w.starts_with("./") || w.starts_with("../");
            let name = name && (w.contains('/') || !from.ends_with(".nix"));
            let script = name && SCRIPT.iter().any(|e| w.ends_with(e) && w.rsplit('/').next() != Some(e));
            let at = w.find("scripts/").filter(|i| *i == 0 || w[..*i].ends_with('/'));
            if let Some(i) = at.filter(|i| w.len() > i + "scripts/".len()) {
                out.push(w[i..].to_string());
            } else if from.ends_with(".nix") && (w.starts_with("./") || w.starts_with("../")) {
                out.push(join(own, w));
            } else if script && !w.trim_start_matches(['.', '/']).contains('/') {
                out.push(join(dir, w));
            } else if script {
                // `${root}/tools/a.sh` は、変数のところで切れて `/tools/a.sh` になる
                out.push(join("", w));
            }
        }
        out.retain(|p| !p.is_empty());
        out
    }

    #[test]
    fn calls_are_found_however_they_are_written() {
        let ci = ".github/workflows/a.yml";
        for (from, text, want) in [
            (ci, "      - run: scripts/a.sh x\n      # scripts/b.sh\n", &["scripts/a.sh"][..]),
            (ci, "        working-directory: scripts\n        run: bash new.sh\n", &["scripts/new.sh"]),
            (ci, "        run: tools/new.py\n", &["tools/new.py"]),
            (ci, "        run: node ${{ github.workspace }}/tools/new.mjs\n", &["tools/new.mjs"]),
            ("scripts/a.sh", "\"${root}/tools/new.sh\"\n", &["tools/new.sh"]),
            ("flake.nix", "bash ${self}/tools/x.sh; python3 ${./scripts}/new.py", &["tools/x.sh", "scripts", "new.py"]),
            ("flake.nix", "x = ${./scripts/a.py}; import ./packaging { };", &["scripts/a.py", "packaging"]),
            ("flake.nix", "root = ./.; src = ./crates; [ pkgs.jq ] rm *.test.ts", &["crates"]),
            ("licenses/default.nix", "-c ${./rust.toml} ../Cargo.lock", &["licenses/rust.toml", "Cargo.lock"]),
            ("scripts/a.sh", "\"$root/scripts/b.sh\"\n\"${root}/scripts/tool\"\n", &["scripts/b.sh", "scripts/tool"]),
            ("scripts/a.sh", "\"$(dirname \"$0\")/new.sh\"\n\"${here}/c.py\"\n", &["scripts/new.sh", "scripts/c.py"]),
        ] {
            assert_eq!(called_in(from, text), want, "{from}: {text}");
        }
    }

    /// 事実の1つの値と、ふつうのマージの条件を満たすか
    type Case<T> = (&'static str, T, bool);

    fn run(step: &str, head: &str, result: &str, more: serde_json::Value) -> serde_json::Value {
        let mut r = json!({"n": 1, "step": step, "head": head, "started_ms": 0, "ended_ms": 1, "result": result});
        r.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        r
    }

    /// CI・検査・実機・レビュー・ファイル・人のほかの答えの、全部の組み合わせで、1つでも欠けたら人に見せ、どれでも、人が言うまで許しにならない
    #[test]
    fn only_the_human_gives_the_permit() {
        let check = |name: &str, required, ok| Check {
            name: name.into(),
            required,
            ok,
            skipped: false,
            cancelled: false,
            started: None,
        };
        let (yes, no) = (Some(true), Some(false));
        let skipped = |required| Check { skipped: true, ..check("b", required, yes) };
        let ci: [Case<(Vec<Check>, usize)>; 10] = [
            ("緑", (vec![check("a", true, yes), check("b", false, yes)], 0), true),
            ("必須が無く緑", (vec![check("a", false, yes)], 0), true),
            ("赤", (vec![check("a", true, no)], 0), false),
            ("必須でないものが赤", (vec![check("a", true, yes), check("b", false, no)], 0), false),
            ("途中", (vec![check("a", true, None)], 0), false),
            ("必須でないものが途中", (vec![check("a", true, yes), check("b", false, None)], 0), false),
            ("必須のものが飛ばされた", (vec![check("a", true, yes), skipped(true)], 0), false),
            ("必須でないものが飛ばされた", (vec![check("a", true, yes), skipped(false)], 0), true),
            ("これから付く", (vec![check("a", true, yes)], 1), false),
            ("無し", (vec![], 0), false),
        ];
        let review = |judged: Option<bool>, important: bool| {
            let severity = if important { "important" } else { "nit" };
            let judgements: Vec<_> = judged.iter().map(|a| json!({"finding": 1, "accept": a, "reason": "r"})).collect();
            json!({"review": {"agent": "claude", "tier": "heavy", "judgements": judgements,
                "findings": [{"severity": severity, "file": "a", "summary": "s", "scenario": "x"}]}})
        };
        let none = json!({"review": {"agent": "claude", "tier": "heavy"}});
        let reviews: [Case<Vec<serde_json::Value>>; 10] = [
            ("指摘なし", vec![run("review", "h", "passed", none.clone())], true),
            ("小さい指摘だけ", vec![run("review", "h", "passed", review(None, false))], true),
            ("重い指摘を見送った", vec![run("review", "h", "passed", review(Some(false), true))], true),
            ("重い指摘を判定していない", vec![run("review", "h", "passed", review(None, true))], false),
            ("採用したまま通った印", vec![run("review", "h", "passed", review(Some(true), true))], false),
            (
                "採用したまま、人が進めた",
                vec![run("review", "h", "failed", review(Some(true), true)), run("review", "h", "waived", json!({}))],
                false,
            ),
            ("前の commit だけ", vec![run("review", "old", "passed", none.clone())], false),
            ("流さずに通した", vec![run("review", "h", "skipped", json!({}))], false),
            ("結果を受け取れない", vec![run("review", "h", "void", json!({}))], false),
            ("無し", vec![], false),
        ];
        let seen = |results: &[&str]| {
            let checks: Vec<_> = results.iter().map(|r| json!({"procedure": 1, "did": "d", "result": r})).collect();
            json!({"verify": {"agent": "claude", "tier": "light", "procedures": ["v.md"], "checks": checks}})
        };
        let waived = || run("verify", "h", "waived", json!({}));
        let verify: [Case<Vec<serde_json::Value>>; 7] = [
            ("通った", vec![run("verify", "h", "passed", seen(&["passed"]))], true),
            ("手順が無い", vec![run("verify", "h", "skipped", json!({}))], true),
            (
                "確かめ残しを人が飛ばした",
                vec![run("verify", "h", "void", seen(&["passed", "unverified"])), waived()],
                false,
            ),
            ("落ちたまま人が進めた", vec![run("verify", "h", "failed", seen(&["failed"])), waived()], false),
            ("結果が無いまま人が進めた", vec![run("verify", "h", "void", json!({})), waived()], false),
            ("前の commit だけ", vec![run("verify", "old", "passed", seen(&["passed"]))], false),
            ("無し", vec![], false),
        ];
        let checks: [Case<Vec<serde_json::Value>>; 4] = [
            ("通った", vec![run("checks", "h", "passed", json!({}))], true),
            (
                "落ちたまま人が進めた",
                vec![run("checks", "h", "failed", json!({})), run("checks", "h", "waived", json!({}))],
                false,
            ),
            ("前の commit だけ", vec![run("checks", "old", "passed", json!({}))], false),
            ("無し", vec![], false),
        ];
        let files: [Case<Option<Vec<String>>>; 5] = [
            ("ふつう", Some(vec!["src/a.rs".into(), "docs/x.md".into()]), true),
            ("CI の設定", Some(vec![".github/workflows/ci.yml".into()]), false),
            ("garenne の方針", Some(vec![".garenne/policy.toml".into()]), false),
            ("守りの文書", Some(vec!["a".into(), "docs/SECURITY.md".into()]), false),
            ("分からない", None, false),
        ];
        // ほかの問いへの答えと、別の commit への許しは、数えない
        let consents = [json!([]), json!([["no_ci", "h"], ["policy", "h"], ["merge", "old"], ["resend", "h"]])];
        let steps = crate::workflow::parse(DEF).unwrap().steps;
        let (mut plain, mut all) = (0, 0);
        for (cn, (list, running), c_ok) in &ci {
            for (rn, r, r_ok) in &reviews {
                for (vn, v, v_ok) in &verify {
                    for (kn, k, k_ok) in &checks {
                        let runs: Vec<_> = [&k[..], v, r].concat();
                        for (consent, (fnm, f, f_ok)) in consents.iter().flat_map(|c| files.iter().map(move |f| (c, f)))
                        {
                            for (pr_head, kept) in [("h", true), ("new", true), ("h", false), ("new", false)] {
                                let flow: Flow = serde_json::from_value(json!({"name": "x", "def": DEF, "at": "merge",
                                    "status": {"state": "ready"}, "runs": runs, "consents": consent}))
                                .unwrap();
                                let pr = Seen {
                                    state: crate::task::PrState::Open,
                                    head: pr_head.into(),
                                    base: "main".into(),
                                    draft: false,
                                    mergeable: "MERGEABLE".into(),
                                    merge_state: "CLEAN".into(),
                                    checks: list.clone(),
                                    queue: false,
                                    running: *running,
                                };
                                let x = Facts {
                                    head: "h",
                                    pr: &pr,
                                    flow: &flow,
                                    steps: &steps,
                                    files: f.as_deref(),
                                    nits_kept: kept,
                                    words: None,
                                };
                                let noted = kept || *rn != "小さい指摘だけ";
                                let want = noted && *c_ok && *r_ok && *v_ok && *k_ok && *f_ok && pr_head == "h";
                                let what = format!(
                                    "CI {cn}・レビュー {rn}・実機 {vn}・検査 {kn}・ファイル {fnm}・PR {pr_head}"
                                );
                                all += 1;
                                plain += usize::from(want);
                                assert_eq!(unusual(&x).is_empty(), want, "{what}: {:?}", unusual(&x));
                                let said = Facts { words: Some("まだ"), ..x };
                                assert!(unusual(&said)[0].contains("まだ"), "{what}");
                                // どの組み合わせでも、人がその commit のマージをよいと言うまで、許しは作れない
                                assert!(Permit::human(&flow, "h").is_none(), "{what}");
                            }
                        }
                    }
                }
            }
        }
        assert!(all == 10 * 10 * 7 * 4 * 2 * 5 * 4 && plain == 3 * 5 * 2 * 2, "{all} {plain}");
    }

    /// 許しは、人がマージをよいと言った commit のものだけで、その commit を指す
    #[test]
    fn a_permit_is_for_the_commit_the_human_said_yes_to() {
        for (consents, head, want) in [
            (json!([["merge", "h"]]), "h", Some("h")),
            (json!([["merge", "old"], ["merge", "h"]]), "h", Some("h")),
            (json!([["merge", "h"]]), "new", None),
            (json!([["no_ci", "h"], ["policy", "h"], ["resend", "h"]]), "h", None),
        ] {
            let flow: Flow = serde_json::from_value(json!({"name": "x", "def": DEF, "at": "merge",
                "status": {"state": "ready"}, "consents": consents}))
            .unwrap();
            let got = Permit::human(&flow, head);
            assert_eq!(got.as_ref().map(Permit::head), want, "{consents} {head}");
        }
    }

    /// マージを人に聞くときは、いまの中身のレビューの記録が無いことと、直していない重い指摘を、必ず並べる
    #[test]
    fn the_human_is_told_what_the_review_left() {
        let (none, open) = ("いまの中身を見て通ったレビューが無い", "直していない重い指摘: s");
        let heavy = json!({"review": {"agent": "claude", "tier": "heavy",
            "judgements": [{"finding": 1, "accept": true, "reason": "r"}],
            "findings": [{"severity": "important", "file": "a", "summary": "s", "scenario": "x"}]}});
        let steps = crate::workflow::parse(DEF).unwrap().steps;
        let pr = Seen {
            state: crate::task::PrState::Open,
            head: "h".into(),
            base: "main".into(),
            draft: false,
            mergeable: "MERGEABLE".into(),
            merge_state: "CLEAN".into(),
            checks: vec![],
            queue: false,
            running: 0,
        };
        // (レビューの段の記録、古い順。言うこと)
        for (runs, want) in [
            (vec![run("review", "h", "passed", json!({"review": {"agent": "claude", "tier": "heavy"}}))], &[][..]),
            // 通ったとあるだけで、レビューの中身が無い
            (vec![run("review", "h", "passed", json!({}))], &[none]),
            // 直さないまま、人が進めると決めた・上限で飛ばした
            (vec![run("review", "h", "failed", heavy.clone()), run("review", "h", "waived", json!({}))], &[open, none]),
            (
                vec![run("review", "h", "failed", heavy.clone()), run("review", "h", "skipped", json!({}))],
                &[open, none],
            ),
        ] {
            let flow: Flow = serde_json::from_value(json!({"name": "x", "def": DEF, "at": "merge",
                "status": {"state": "ready"}, "runs": runs}))
            .unwrap();
            let files = Some(&[][..]);
            let x = Facts { head: "h", pr: &pr, flow: &flow, steps: &steps, files, nits_kept: true, words: None };
            let told: Vec<_> = unusual(&x).into_iter().filter(|l| l == none || l == open).collect();
            assert_eq!(told, want, "{runs:?}");
        }
    }
}
