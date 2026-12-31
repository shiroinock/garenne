//! チケットの完了条件と、着手前の main で確かめた結果。
use crate::{github, ticket::Ticket, worktree::run};
use anyhow::{Context, Result, bail, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Condition {
    Script { script: String },
    Test { name: String },
    Pr { url: String },
    Human { check: String, reason: String },
    Ai { check: String, reason: String },
    Time { check: String, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Conditions {
    pub items: Vec<Condition>,
    pub human: Option<String>,
    pub by: Option<String>,
    pub why: String,
    pub run: Option<Baseline>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Baseline {
    pub main: String,
    pub hash: String,
    pub results: Vec<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Holds(String),
    Fails(String),
    Unavailable(String),
    Auxiliary,
}

fn line(s: String) -> Result<String> {
    crate::ask::check_note(Some(s))?.context("空でない1行を書く")
}

impl Conditions {
    pub fn new(items: Vec<Condition>, human: Option<String>, by: Option<String>, why: String) -> Result<Self> {
        let human = human.map(line).transpose()?;
        ensure!(items.is_empty() == human.is_some(), "完了条件か、条件なしで始めてよいという人の言葉のどちらかを書く");
        ensure!(items.len() <= 16 && serde_json::to_vec(&items)?.len() <= 16384, "完了条件は16件、合計16 KiBまで");
        for item in &items {
            match item {
                Condition::Script { script } => ensure!(!script.trim().is_empty(), "スクリプトが空"),
                Condition::Test { name } => {
                    line(name.clone())?;
                }
                Condition::Pr { url } => {
                    line(url.clone())?;
                }
                Condition::Human { check, reason }
                | Condition::Ai { check, reason }
                | Condition::Time { check, reason } => {
                    line(check.clone())?;
                    line(reason.clone()).context("決まった計算で判定できない理由を書く")?;
                }
            }
        }
        Ok(Self { items, human, by, why: line(why)?, run: None })
    }

    fn hash(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&self.items)?)))
    }

    pub fn verified(&self) -> Result<()> {
        if self.items.is_empty() && self.human.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            return Ok(());
        }
        let r = self.run.as_ref().context("完了条件を main で確かめる(ticket check)")?;
        ensure!(
            !r.main.is_empty() && r.hash == self.hash()? && r.results.len() == self.items.len(),
            "変更した完了条件を main で確かめ直す"
        );
        let mut failed = false;
        for (i, (item, out)) in self.items.iter().zip(&r.results).enumerate() {
            let n = i + 1;
            match (item, out) {
                (_, Outcome::Holds(_)) => {
                    bail!("完了条件 {n} は main ですでに満たしている。条件とチケットの状態を確認する")
                }
                (_, Outcome::Unavailable(e)) => bail!("完了条件 {n} を main で実行できない。{e}"),
                (Condition::Script { .. } | Condition::Pr { .. } | Condition::Test { .. }, Outcome::Fails(_)) => {
                    failed = true
                }
                (Condition::Ai { .. } | Condition::Human { .. } | Condition::Time { .. }, Outcome::Auxiliary) => {}
                _ => bail!("完了条件と実行結果が合わない"),
            }
        }
        ensure!(failed, "補助の条件だけでは始められない");
        Ok(())
    }

    pub fn check(&mut self, repo: &Path) -> Result<()> {
        ensure!(!self.items.is_empty(), "完了条件が無い");
        let git = crate::worktree::git_command(repo, &["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"]);
        let main = run(git, "origin/main", Some(Duration::from_secs(5)))?;
        let results = self
            .items
            .iter()
            .map(|item| item.evaluate(repo, &main).unwrap_or_else(|e| Outcome::Unavailable(format!("{e:#}"))))
            .collect();
        self.run = Some(Baseline { main, hash: self.hash()?, results });
        Ok(())
    }
}

impl Ticket {
    pub fn require_conditions(&self) -> Result<()> {
        self.conditions.as_ref().context("完了条件が無い。ticket conditions で書く")?.verified()
    }

    pub fn check_worker(&self, session: &str) -> Result<()> {
        ensure!(
            self.conditions.as_ref().and_then(|c| c.by.as_deref()) != Some(session),
            "完了条件を書いたセッションには渡せない"
        );
        Ok(())
    }

    pub fn check_writer(&self, session: Option<&str>) -> Result<()> {
        if let Some(s) = session {
            ensure!(
                !self.moves.iter().any(|m| m.assignee.as_ref().and_then(|a| a.lead.as_deref()) == Some(s))
                    && self.cloud.as_ref().and_then(|o| o.ran.sent.as_deref()) != Some(s),
                "完了条件を書くセッションと作業するセッションを分ける"
            );
        }
        Ok(())
    }
}

impl Condition {
    fn evaluate(&self, repo: &Path, main: &str) -> Result<Outcome> {
        match self {
            Self::Script { script } => script_on_main(repo, main, script),
            Self::Pr { url } => {
                let at = github::origin(repo)?;
                let seen = github::see(repo, &at, url)?;
                ensure!(seen.base == "main", "main 宛ての PR を指定する");
                Ok(if seen.state == crate::task::PrState::Merged {
                    Outcome::Holds(url.clone())
                } else {
                    Outcome::Fails(url.clone())
                })
            }
            Self::Test { name } => {
                let at = github::origin(repo)?.to_string();
                let runs = github::gh(
                    repo,
                    &[
                        "run",
                        "list",
                        "-R",
                        &at,
                        "--branch",
                        "main",
                        "--commit",
                        main,
                        "--event",
                        "push",
                        "--workflow",
                        "ci.yml",
                        "--limit",
                        "1",
                        "--json",
                        "databaseId,status",
                    ],
                )?;
                let runs: serde_json::Value = serde_json::from_str(&runs)?;
                ensure!(runs[0]["status"] == "completed", "main の CI が終わっていない");
                let id = runs[0]["databaseId"].as_u64().context("CI の番号が無い")?.to_string();
                let log = github::gh(repo, &["run", "view", &id, "-R", &at, "--log"])?;
                test_result(&log, name)
            }
            _ => Ok(Outcome::Auxiliary),
        }
    }
}

fn test_result(log: &str, name: &str) -> Result<Outcome> {
    let ok = format!("test {name} ... ok");
    let failed = format!("test {name} ... FAILED");
    let mut passed = false;
    for line in log.lines() {
        if line.ends_with(&failed) {
            return Ok(Outcome::Fails(name.into()));
        }
        passed |= line.ends_with(&ok);
    }
    ensure!(passed, "テスト {name} の実行結果が無い");
    Ok(Outcome::Holds(name.into()))
}

// 作業中のファイルと .git は渡さない。隔離できない場合も実行できなかったものとする。
fn script_on_main(repo: &Path, main: &str, script: &str) -> Result<Outcome> {
    use std::os::unix::fs::DirBuilderExt;
    let temp = std::env::temp_dir().canonicalize()?.join(crate::process::new_mark()?);
    std::fs::DirBuilder::new().mode(0o700).create(&temp)?;
    let result = (|| {
        let tree = temp.join("tree");
        std::fs::create_dir(&tree)?;
        let archive = temp.join("main.tar");
        let mut git = crate::worktree::git_command(repo, &["archive", "--format=tar", "-o"]);
        git.arg(&archive).arg(main);
        let limit = Some(Duration::from_secs(5));
        run(git, "main の取得", limit)?;
        let mut tar = Command::new("tar");
        tar.current_dir(&tree).arg("-xf").arg(&archive);
        run(tar, "main の展開", limit)?;
        let mut cmd = sandbox(&tree);
        // 隔離の開始に失敗したときの終了コードと、条件が成立しなかったときの 1 を区別する。
        cmd.current_dir(&tree).env_clear().env("PATH", "/usr/bin:/bin").args([
            "/bin/sh",
            "-c",
            r#"/bin/sh -ec "$1"
case $? in
0) printf '\nok';;
1) printf '\nfailed';;
*) exit 2;;
esac"#,
            "check",
            script,
        ]);
        let answer = temp.join("stdout");
        let files =
            crate::runner::Files { output: &temp.join("stderr"), input: None, answer: Some(&answer), shrink: false };
        let started = std::time::Instant::now();
        let (end, left) = crate::runner::supervise(
            cmd,
            files,
            64 * 1024,
            None,
            |_| {},
            || started.elapsed() >= Duration::from_secs(5),
        )?;
        ensure!(end == crate::runner::Ended::Exit(0) && left.is_empty(), "完了条件を実行できない({end:?})");
        let out = std::fs::read_to_string(answer)?;
        let (text, status) = out.rsplit_once('\n').context("終了コードが無い")?;
        let evidence = text.chars().take(512).collect();
        match status {
            "ok" => Ok(Outcome::Holds(evidence)),
            "failed" => Ok(Outcome::Fails(evidence)),
            _ => bail!("終了コードが不明"),
        }
    })();
    std::fs::remove_dir_all(temp)?;
    result
}

#[cfg(not(target_os = "macos"))]
fn sandbox(tree: &Path) -> Command {
    let mut cmd = Command::new("bwrap");
    cmd.args(["--unshare-all", "--die-with-parent", "--new-session"]);
    for dir in ["/usr", "/bin", "/lib", "/lib64", "/nix/store"] {
        cmd.args(["--ro-bind-try", dir, dir]);
    }
    cmd.arg("--ro-bind").arg(tree).args(["/main", "--chdir", "/main"]);
    cmd
}

#[cfg(target_os = "macos")]
fn sandbox(tree: &Path) -> Command {
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    cmd.arg("-D").arg(format!("TREE={}",tree.display())).args(["-p",r#"
(version 1)
(deny default)
(allow process-exec process-fork sysctl-read)
(allow file-read* (subpath (param "TREE")) (subpath "/bin") (subpath "/usr/bin") (subpath "/usr/lib") (subpath "/System"))
"#]);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(out: Outcome) -> Conditions {
        let mut c = Conditions::new(
            vec![Condition::Script { script: "test -f result".into() }],
            None,
            None,
            "成果物の確認".into(),
        )
        .unwrap();
        c.run = Some(Baseline { main: "abc".into(), hash: c.hash().unwrap(), results: vec![out] });
        c
    }

    #[test]
    fn a_condition_that_already_holds_on_main_is_refused() {
        assert!(checked(Outcome::Holds("結果".into())).verified().is_err());
    }

    #[test]
    fn a_condition_that_could_not_run_is_not_a_failure_on_main() {
        assert!(checked(Outcome::Unavailable("時間切れ".into())).verified().is_err());
    }

    #[test]
    fn changing_a_condition_needs_a_new_run_on_main() {
        let mut c = checked(Outcome::Fails(String::new()));
        c.verified().unwrap();
        c.items[0] = Condition::Script { script: "test -s result".into() };
        assert!(c.verified().is_err());
        c.run.as_mut().unwrap().hash = c.hash().unwrap();
        c.verified().unwrap();
    }

    #[test]
    fn a_condition_judged_by_ai_needs_a_reason() {
        let ai = Condition::Ai { check: "訳の確認".into(), reason: " ".into() };
        assert!(Conditions::new(vec![ai], None, None, "翻訳".into()).is_err());
    }

    #[test]
    fn a_condition_judged_by_time_needs_a_reason() {
        let time = Condition::Time { check: "10分待つ".into(), reason: String::new() };
        assert!(Conditions::new(vec![time], None, None, "待機".into()).is_err());
    }

    #[test]
    fn only_a_test_that_ran_counts() {
        assert!(test_result("test x ... ignored\ntest xx ... ok", "x").is_err());
        assert!(matches!(test_result("test x ... ok", "x"), Ok(Outcome::Holds(_))));
        assert!(matches!(test_result("test x ... FAILED", "x"), Ok(Outcome::Fails(_))));
    }
}
