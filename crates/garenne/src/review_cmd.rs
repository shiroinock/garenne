//! `garenne review`:いまの作業場所のコミット済みの変更を、ほかのエージェントに1回だけレビューさせる。
//!
//! 材料・頼みの文・読むだけの設定は、ワークフローの `review` の段と同じもの([`crate::review`])。ワークフローは進めず、判定も
//! 記録しない。本体は使わない。頼んだエージェントの会話は、どちらの CLI の履歴にも残さない。

use crate::flow::Review;
use crate::pick::Why;
use crate::profile::Profile;
use crate::review::{self, Purpose, Reviewer, Since};
use crate::session::Agent;
use crate::workflow::Tier;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub struct Ask {
    /// 見せるエージェント(指していなければ Codex)
    pub agent: Option<Agent>,
    pub tier: Tier,
    /// 比べる元のブランチ(積んだ PR で、下のブランチの変更を含めないとき)
    pub base: Option<String>,
    pub purpose: Vec<String>,
    pub timeout: Duration,
}

/// 終わったら消す、材料のフォルダ。答えを読めなかったときだけ、わけを見られるように残す
struct Place(PathBuf, bool);

impl Drop for Place {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// `agent` に見せるときの、モデルと頑張り。プロファイルのレビューの役から、近い重さのものを探す。無ければ CLI の既定
fn reviewer(profile: Option<&Profile>, tier: Tier, allowed: &[Tier], agent: Option<Agent>) -> Reviewer {
    let why = Why::of(Some(agent.is_some()));
    let agent = agent.unwrap_or(Agent::Codex);
    let first = review::reviewer(profile, tier, allowed, None);
    let found = if first.agent == agent {
        first
    } else {
        profile.and_then(|p| review::of_agent(p, tier, allowed, agent)).unwrap_or_else(|| Reviewer::plain(agent))
    };
    Reviewer { why, ..found }
}

pub fn run(cwd: &Path, data: &Path, ask: Ask) -> Result<Review> {
    let git = |args: &[&str]| crate::worktree::git(cwd, args);
    let dir = PathBuf::from(git(&["rev-parse", "--show-toplevel"]).context("git のリポジトリの中で流す")?);
    let head = git(&["rev-parse", "HEAD"])?;
    // 見せる相手は、差分のほかに作業フォルダのファイルも読む。コミットしていない変更があると、差分と食い違う
    let dirty = || git(&["status", "--porcelain", "--untracked-files=all"]).map(|s| !s.is_empty());
    if dirty()? {
        bail!("コミットしていない変更がある。見せるのはコミットしたものなので、コミットしてから流す");
    }
    let since = ask.base.as_deref().map_or(Since::Main, Since::From);
    let m = review::gather(&dir, &head, since, ask.tier, crate::policy::user_file().as_deref())?;
    let profiles = crate::profile::load()?;
    let profile = profiles.as_ref().map(|p| p.pick(None)).transpose()?.map(|(_, p)| p);
    let who = reviewer(profile, m.tier, &m.allowed, ask.agent);
    let mut env = crate::auth::step_env(who.agent, &dir.to_string_lossy())?;
    garenne_pty::create_private_dir(data)?;
    // 見せた相手が、さらに codex を呼んだり窓を出したりしても、ほかのエージェントと同じに扱う
    let now = |k: &str| env.get(k).map(String::as_str);
    let more = crate::windows::step_env(data, &std::env::current_exe()?, now("PATH"), now("NODE_OPTIONS"))?;
    env.extend(more.into_iter().map(|(k, v)| (k.to_string(), v)));
    let mut at = Place(data.join(format!("review-{}", crate::session::random_base36(8)?)), false);
    m.write(&at.0)?;
    let place = at.0.clone();
    let file = |name: &str| place.join(name);
    std::fs::write(file("schema.json"), review::schema().to_string())?;
    std::fs::write(file("prompt.txt"), m.prompt(&at.0, &Purpose(ask.purpose), &[], false, &[]))?;
    let argv = who.argv(&at.0, &file("schema.json"))?;
    let (program, args) = argv.split_first().context("流すコマンドが無い")?;
    let model = who.model.as_deref().map(|m| format!("、モデル {m}")).unwrap_or_default();
    eprintln!("garenne: {}{model}、重さ {} に見せる(数分かかる)", who.agent.name(), m.tier.name());
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env)
        .current_dir(&dir)
        .stdin(std::fs::File::open(file("prompt.txt"))?)
        .stdout(std::fs::File::create(file("answer"))?)
        .stderr(std::fs::File::create(file("log"))?)
        .spawn()
        .with_context(|| format!("{} を立てられない", who.agent.name()))?;
    let begin = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if begin.elapsed() >= ask.timeout {
            // 調べるために流しているコマンドも、まとめて止める
            let root = crate::process::process_start(child.id()).map(|s| (child.id(), s));
            let left = crate::process::Family::new(root, None).stop(Duration::from_secs(10));
            let _ = child.kill();
            let _ = child.wait();
            if !left.is_empty() {
                eprintln!(
                    "garenne: 止め切れなかったものがある(PID {:?})",
                    left.iter().map(|l| l.0).collect::<Vec<_>>()
                );
            }
            bail!("{} 分たっても終わらないので、止めた(--timeout で延ばせる)", ask.timeout.as_secs() / 60);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let out = std::fs::read(file("answer")).unwrap_or_default();
    let log = std::fs::read(file("log")).unwrap_or_default();
    // 出力には、読んだファイルの中身が入りうるので、エラーには写さず、場所だけを出す
    let kept = |at: &mut Place| {
        at.1 = true;
        format!("出力は {} に残した(見終わったら、フォルダごと消してよい)", at.0.display())
    };
    if !status.success() {
        bail!("{} が失敗した({status})。{}", who.agent.name(), kept(&mut at));
    }
    let report = match who.answer(&out, m.aspects.len()) {
        Ok(r) => r,
        Err(e) => return Err(e.context(format!("答えを読めない。{}", kept(&mut at)))),
    };
    // 見せているあいだに変わると、担当は、差分と食い違うファイルを読んだかもしれない
    if git(&["rev-parse", "HEAD"])? != head || dirty()? {
        eprintln!(
            "garenne: 見せているあいだに、作業フォルダが変わった。指摘は {} の差分へのものだが、変わったあとのファイルを読んで書いたかもしれない",
            &head[..head.len().min(9)]
        );
    }
    let mut findings = report.findings;
    findings.sort_by_key(|f| f.severity != review::Severity::Important);
    Ok(Review {
        agent: who.agent,
        model: who.model.clone(),
        tier: m.tier.name().into(),
        pick: Some(who.pick(m.tier)),
        aspects: m.aspects.into_iter().map(|(a, _)| a).collect(),
        findings,
        judgements: Vec::new(),
        ask_human: report.ask_human.clone(),
        usage: review::usage(who.agent, &out, &log),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_says_whether_the_agent_was_named() {
        let of = |agent| {
            let r = reviewer(None, Tier::Standard, &[Tier::Standard], agent);
            (r.agent, r.why)
        };
        assert_eq!(of(Some(Agent::Claude)), (Agent::Claude, Why::Named));
        assert_eq!(of(Some(Agent::Codex)), (Agent::Codex, Why::Named));
        assert_eq!(of(None), (Agent::Codex, Why::Default));
        let text = r#"default = "p"
[profile.p]
light = { agent = "claude", model = "c" }
standard = { agent = "claude", model = "c" }
heavy = { agent = "claude", model = "c" }
"#;
        let all = crate::profile::parse(text).unwrap();
        let p = all.pick(Some("p")).unwrap().1;
        let r = reviewer(Some(p), Tier::Standard, &[Tier::Standard], Some(Agent::Claude));
        assert_eq!((r.model.as_deref(), r.why), (Some("c"), Why::Named));
    }
}
