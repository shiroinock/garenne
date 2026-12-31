//! GitHub への頼み(`gh` を動かす)。返ってくる題・名前・文は、ほかの人も書けるので、読む材料としてだけ扱う。
//!
//! どのリポジトリに頼むかは、いつも origin から決めて名指しする(`gh` に選ばせると、フォークでは元のリポジトリに
//! 頼むことがあるため)。

use crate::task::PrState;
use crate::worktree::{git, git_within, without_login};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);
/// push を待つ長さ(pre-push の hook が試験を流すことや、LFS の大きいファイルを送ることがある)
const PUSH_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// GitHub のリポジトリ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slug {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl std::fmt::Display for Slug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.host, self.owner, self.repo)
    }
}

/// `https://host/owner/repo(.git)`・`ssh://git@host/owner/repo`・`git@host:owner/repo` を読む
pub fn slug(url: &str) -> Option<Slug> {
    let (host, path) = match url.split_once("://") {
        Some(("https" | "http" | "ssh" | "git", rest)) => rest.split_once('/')?,
        Some(_) => return None,
        // 手元のフォルダ(/a/b や C:\a)でなく、scp の形だけ
        None => url.split_once(':').filter(|(h, _)| !h.contains('/') && h.contains('@'))?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    // 443 番で ssh をつなぐときの名前
    let host = if host == "ssh.github.com" { "github.com".into() } else { host };
    let path = path.trim_matches('/');
    let (owner, repo) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (ok(&host) && ok(owner) && ok(repo)).then(|| Slug { host, owner: owner.into(), repo: repo.into() })
}

/// [`slug`] に、ssh の設定の別名(`git@github-work:…`)をほどくのを足したもの
fn resolved(url: &str) -> Option<Slug> {
    let mut s = slug(url)?;
    // 本物のホストの名前には点がある
    if !s.host.contains('.') && !url.starts_with("http") {
        let out = Command::new("ssh").args(["-G", "--", &s.host]).stdin(std::process::Stdio::null()).output().ok()?;
        let real = String::from_utf8_lossy(&out.stdout);
        let real = real.lines().find_map(|l| l.strip_prefix("hostname "))?.trim().to_lowercase();
        s.host = if real == "ssh.github.com" { "github.com".into() } else { real };
    }
    Some(s)
}

/// `dir` の origin のリポジトリ。push する先が違うか、2つ以上あるなら断る
pub fn origin(dir: &Path) -> Result<Slug> {
    let fetch = git(dir, &["remote", "get-url", "origin"]).context("origin が無い")?;
    // 取ってくるのは https、push は ssh、のように書き方だけが違うものは、同じとみなす
    let push = git(dir, &["remote", "get-url", "--push", "--all", "origin"])?;
    if push != fetch && (push.lines().count() != 1 || resolved(&push).is_none() || resolved(&push) != resolved(&fetch))
    {
        bail!("origin の、取ってくる先と push する先(pushurl)が違うので、どこに PR を出すか決められない");
    }
    // 実際に使われる、置き換え(url.<base>.insteadOf)のあとの URL。読めなければ、書いたままの URL
    let written = git(dir, &["config", "--get", "remote.origin.url"]).unwrap_or_default();
    resolved(&fetch)
        .or_else(|| resolved(&written))
        .with_context(|| format!("origin({})が、GitHub のリポジトリでない", without_login(&fetch)))
}

/// `dir` から push すると行く先の、GitHub のリポジトリ(`url.<base>.insteadOf` などの置き換えのあと)。GitHub でなければ None
pub fn destination(dir: &Path) -> Option<String> {
    let push = git(dir, &["remote", "get-url", "--push", "--all", "origin"]).ok()?;
    let mut all = push.lines();
    let one = all.next().filter(|_| all.next().is_none())?;
    resolved(one).map(|s| s.to_string().to_lowercase())
}

/// タスクを立てるときに覚えておく、push する先。GitHub のリポジトリと書いてあるのに、置き換えで別のところ(手元のフォルダなど)へ行く
/// ときは、その行き先も書いておく(試しのために、わざとそうしたリポジトリでも、変わっていないかを比べられるように)
pub fn meant(dir: &Path) -> Option<String> {
    destination(dir).or_else(|| {
        let written = origin(dir).ok()?.to_string().to_lowercase();
        let push = git(dir, &["remote", "get-url", "--push", "--all", "origin"]).ok()?;
        Some(format!("{written}(行き先は {})", without_login(&push)))
    })
}

/// [`origin`] と同じ。ただし、push する先が、タスクを立てたとき(`was`)と違えば断る(試しの台本などが、worktree で共用している
/// 設定を書き換えていると、別のところへ push する)
pub fn origin_as(dir: &Path, was: Option<&str>) -> Result<Slug> {
    if let Some(was) = was {
        let now = meant(dir);
        if now.as_deref() != Some(was) {
            bail!(
                "push する先が、タスクを立てたとき({was})と違う(今は {})。共用の設定(`.git/config` の remote と url)が書き換わっていないかを見る。\
                 取り違えなら、人かメインエージェントが戻す。今の送り先のほうが正しい(人が決めて変えた、立てたときに書き換わっていた)なら、\
                 このタスクは手で push・マージするか、立て直す",
                now.as_deref().unwrap_or("GitHub のリポジトリでない")
            );
        }
    }
    origin(dir)
}

fn gh(dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new(std::env::var_os("GARENNE_GH").unwrap_or_else(|| "gh".into()));
    cmd.current_dir(dir).args(args).env("GH_PROMPT_DISABLED", "1").env("GIT_TERMINAL_PROMPT", "0");
    crate::worktree::run(
        cmd,
        &format!("gh {}", args.iter().take(2).copied().collect::<Vec<_>>().join(" ")),
        Some(TIMEOUT),
    )
}

/// `gh` でログインしている人
pub fn login(dir: &Path, at: &Slug) -> Result<String> {
    let name = gh(dir, &["api", "user", "--hostname", &at.host, "--jq", ".login"])?;
    if name.trim().is_empty() {
        bail!("gh のログインの名前が分からない");
    }
    Ok(name.trim().into())
}

/// `dir` の origin の、github.com の `持ち主/名前`。書いてある URL でなく、実際の接続先(`insteadOf` などの置き換えのあと)で決める
/// (社内の GitHub の「公開」は、外に公開しているのではないので、github.com だけ)
pub fn on_github(dir: &Path) -> Result<String> {
    let at = origin(dir)?;
    let real = git(dir, &["remote", "get-url", "origin"])?;
    if at.host != "github.com" || resolved(&real).as_ref() != Some(&at) {
        bail!("origin の実際の接続先({})が、github.com のリポジトリでない", without_login(&real));
    }
    Ok(format!("{}/{}", at.owner, at.repo))
}

/// github.com のリポジトリ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hub {
    /// `持ち主/名前`(改名すると変わり、空いた名前は、別のリポジトリにも付けられる)
    pub name: String,
    /// GitHub の付けた番号(改名しても変わらず、使い回されない)
    pub id: u64,
}

/// github.com の `repo`(`持ち主/名前`)の番号と、公開か。確かめられなければ Err
pub fn identify(dir: &Path, repo: &str) -> Result<(u64, bool)> {
    let at = format!("repos/{repo}");
    let seen = gh(dir, &["api", "--hostname=github.com", &at, "--jq", r#""\(.id) \(.visibility)""#])?;
    let (id, seen) = seen.trim().split_once(' ').context("gh の答えが読めない")?;
    let public = match seen.to_ascii_lowercase().as_str() {
        "public" => true,
        "private" | "internal" => false,
        _ => bail!("gh の答えが読めない"),
    };
    Ok((id.parse().context("gh の答えの番号が読めない")?, public))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub url: String,
    pub state: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub is_cross_repository: bool,
    #[serde(default)]
    pub is_draft: bool,
}

/// ブランチ `branch` から出した PR(フォークの同じ名前のブランチのものは除く)
pub fn prs_of(dir: &Path, at: &Slug, branch: &str) -> Result<Vec<Listed>> {
    let repo = at.to_string();
    let fields = "url,state,headRefOid,baseRefName,isCrossRepository,isDraft";
    let args = ["pr", "list", "-R", &repo, "--head", branch, "--state", "all", "--limit", "100", "--json", fields];
    let all: Vec<Listed> = serde_json::from_str(&gh(dir, &args)?).context("gh の PR の一覧が読めない")?;
    Ok(all.into_iter().filter(|p| !p.is_cross_repository).collect())
}

/// 前の PR を取り消す、マージ済みの PR
pub struct Revert {
    pub url: String,
    /// 取り消した PR の URL
    pub undone: Vec<String>,
    /// マージされた時刻(ミリ秒)
    pub at_ms: u64,
}

/// 近ごろマージされた、取り消しの PR。GitHub の「Revert」で作ったもの(ブランチの名前か本文に、元の番号が入る)だけが分かる
pub fn reverts(dir: &Path) -> Result<Vec<Revert>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Pr {
        url: String,
        #[serde(default)]
        body: String,
        head_ref_name: String,
        at: u64,
    }
    let at = origin(dir)?;
    let repo = at.to_string();
    let args = ["pr", "list", "-R", &repo, "--state", "merged", "--search", "revert in:title sort:updated-desc"];
    let args = [&args[..], &["--limit", "100", "--json", "url,body,headRefName,mergedAt"]].concat();
    let args = [&args[..], &["--jq", "[.[] | {url, body, headRefName, at: (.mergedAt | fromdateiso8601)}]"]].concat();
    let all: Vec<Pr> = serde_json::from_str(&gh(dir, &args)?).context("gh の PR の一覧が読めない")?;
    // origin の書き方(大文字と小文字・前の名前)でなく、GitHub の返した URL に合わせる
    let made = |p: Pr| {
        let base = p.url.rsplit_once('/')?.0;
        let undone = undone(&at, &p.head_ref_name, &p.body).into_iter().map(|n| format!("{base}/{n}")).collect();
        Some(Revert { undone, at_ms: p.at * 1000, url: p.url })
    };
    Ok(all.into_iter().filter_map(made).filter(|r| !r.undone.is_empty()).collect())
}

/// `.github/workflows/` の `file` が、決まった時刻に動いた近ごろの回と、そのリポジトリ
pub fn scheduled_runs(dir: &Path, file: &str) -> Result<(Slug, Vec<crate::runs::Run>)> {
    let at = origin(dir)?;
    let (repo, file) = (at.to_string(), format!("--workflow={file}"));
    let args = ["run", "list", &file, "-R", &repo, "--event", "schedule", "--limit", "50"];
    let args = [&args[..], &["--json", "number,databaseId,status,conclusion"]].concat();
    let runs = serde_json::from_str(&gh(dir, &args)?).context("gh の実行の一覧が読めない")?;
    Ok((at, runs))
}

/// main の `commit` の CI(`ci.yml`)の、終わった回のログ
pub fn main_ci_log(dir: &Path, commit: &str) -> Result<String> {
    let repo = origin(dir)?.to_string();
    let args = ["run", "list", "-R", &repo, "--branch", "main", "--commit", commit, "--event", "push"];
    let args = [&args[..], &["--workflow", "ci.yml", "--limit", "1", "--json", "databaseId,status"]].concat();
    let runs: serde_json::Value = serde_json::from_str(&gh(dir, &args)?)?;
    ensure!(runs[0]["status"] == "completed", "main の CI が終わっていない");
    let id = runs[0]["databaseId"].as_u64().context("CI の番号が無い")?.to_string();
    gh(dir, &["run", "view", &id, "-R", &repo, "--log"])
}

/// 取り消しの PR のブランチの名前(`revert-<番号>-…`)と、本文(`Reverts owner/repo#<番号>`)から、元の PR の番号を読む
fn undone(at: &Slug, branch: &str, body: &str) -> Vec<u64> {
    let digits = |s: &str| s[..s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len())].parse().ok();
    let mut out: Vec<u64> = branch.strip_prefix("revert-").and_then(digits).into_iter().collect();
    for line in body.lines() {
        let Some((of, n)) = line.trim().strip_prefix("Reverts ").and_then(|r| r.split_once('#')) else { continue };
        if of.is_empty() || of.eq_ignore_ascii_case(&format!("{}/{}", at.owner, at.repo)) {
            out.extend(digits(n));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// `head` を origin の `branch` に push する(force はしない)
pub fn push(dir: &Path, head: &str, branch: &str) -> Result<()> {
    git_within(dir, &["push", "--quiet", "origin", &format!("{head}:refs/heads/{branch}")], Some(PUSH_TIMEOUT))
        .map(drop)
}

/// PR を作り、URL を返す。`body` は本文のファイル。`draft` なら下書きで作る(下書きを使えないリポジトリなら、ふつうに作る)
pub fn create(
    dir: &Path,
    at: &Slug,
    branch: &str,
    base: &str,
    title: &str,
    body: &Path,
    draft: bool,
) -> Result<String> {
    let (repo, body) = (at.to_string(), body.to_str().context("本文のファイルの場所が UTF-8 でない")?);
    // 値が - で始まっても、別の指定に読まれないように、= でつなぐ
    let (title, head, base) = (format!("--title={title}"), format!("--head={branch}"), format!("--base={base}"));
    let args = ["pr", "create", "-R", &repo, &title, &head, &base, "--body-file", body];
    let out = match draft {
        true => gh(dir, &[&args[..2], &["--draft"], &args[2..]].concat())
            .or_else(|e| if no_drafts(&e) { gh(dir, &args) } else { Err(e) }),
        false => gh(dir, &args),
    }?;
    let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("https://") && l.contains("/pull/"));
    url.map(Into::into).with_context(|| format!("gh pr create が、PR の URL を返さなかった: {out}"))
}

/// 下書きを使えないリポジトリなので断られたか(無料の組織の非公開リポジトリなど)
pub fn no_drafts(e: &anyhow::Error) -> bool {
    format!("{e:#}").to_lowercase().contains("draft pull requests are not supported")
}

/// PR の下書きを外す(`draft` なら、下書きに戻す)
pub fn set_draft(dir: &Path, at: &Slug, url: &str, draft: bool) -> Result<()> {
    let (n, repo) = (number(at, url)?.to_string(), at.to_string());
    let mut args = vec!["pr", "ready", &n, "-R", &repo];
    args.extend(draft.then_some("--undo"));
    gh(dir, &args).map(drop)
}

/// GitHub の時刻と、文字のまま比べられる形(UTC の「2026-12-30T09:00:00Z」)
pub fn stamp(ms: u64) -> Option<String> {
    let secs = libc::time_t::try_from(ms / 1000).ok()?;
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::gmtime_r(&secs, &mut t) }.is_null() {
        return None;
    }
    let (y, m, d) = (t.tm_year + 1900, t.tm_mon + 1, t.tm_mday);
    Some(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", t.tm_hour, t.tm_min, t.tm_sec))
}

/// CI の1つ
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: String,
    pub required: bool,
    /// 通った・落ちた。まだなら None
    pub ok: Option<bool>,
    /// GitHub が、流さずに済ませた(`ok` は通ったものとして返る)
    pub skipped: bool,
    /// 途中で取り消された(`ok` は落ちたものとして返る)。新しい回に置き換わる途中のことが多い
    pub cancelled: bool,
    /// 始まった時刻(GitHub が返した形のまま。分からなければ無し)
    pub started: Option<String>,
}

/// 関門が見る、PR の様子(1回の問い合わせで、head と CI を一緒に読む)
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub state: PrState,
    pub head: String,
    pub base: String,
    pub draft: bool,
    /// MERGEABLE・CONFLICTING・UNKNOWN
    pub mergeable: String,
    /// CLEAN・BLOCKED・BEHIND など
    pub merge_state: String,
    pub checks: Vec<Check>,
    /// マージの順番待ち(merge queue)を使う
    pub queue: bool,
    /// まだ終わっていない GitHub Actions のワークフロー(これから CI を足すかもしれない)
    pub running: usize,
}

/// ほかの人が付けた名前を、文の中に1行で出せる形にする
pub fn one_line(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(100).collect();
    crate::visible(&s)
}

const QUERY: &str = "query($owner:String!,$repo:String!,$n:Int!){repository(owner:$owner,name:$repo){pullRequest(number:$n){\
state headRefOid baseRefName isDraft mergeable mergeStateStatus isMergeQueueEnabled commits(last:1){nodes{commit{oid \
checkSuites(first:100){pageInfo{hasNextPage} nodes{status workflowRun{id}}} \
statusCheckRollup{contexts(first:100){pageInfo{hasNextPage} nodes{__typename \
... on CheckRun{name status conclusion startedAt completedAt isRequired(pullRequestNumber:$n) checkSuite{id workflowRun{event workflow{name}}}} \
... on StatusContext{context state createdAt isRequired(pullRequestNumber:$n)}}}}}}}}}}";

/// リポジトリ `at` の PR の番号。ほかのリポジトリの PR なら断る(番号だけで見ると、同じ番号の別の PR と取り違える)
pub fn number(at: &Slug, url: &str) -> Result<u64> {
    let (repo, n) = url.trim_end_matches('/').rsplit_once("/pull/").context("PR の URL でない")?;
    let same = slug(repo).is_some_and(|s| s.to_string().eq_ignore_ascii_case(&at.to_string()));
    if !same {
        bail!("PR {} は、origin({at})の PR でない", without_login(url));
    }
    n.parse().with_context(|| format!("PR の URL でない: {}", without_login(url)))
}

pub fn see(dir: &Path, at: &Slug, url: &str) -> Result<Seen> {
    let (owner, repo) = (format!("owner={}", at.owner), format!("repo={}", at.repo));
    let (n, q) = (format!("n={}", number(at, url)?), format!("query={QUERY}"));
    let args = ["api", "graphql", "--hostname", &at.host, "-f", &owner, "-f", &repo, "-F", &n, "-f", &q];
    read_seen(&gh(dir, &args)?)
}

fn read_seen(out: &str) -> Result<Seen> {
    let v: serde_json::Value = serde_json::from_str(out).context("gh の答えが読めない")?;
    let pr = &v["data"]["repository"]["pullRequest"];
    let text = |v: &serde_json::Value, k: &str| {
        v[k].as_str().map(String::from).with_context(|| format!("gh の答えに {k} が無い"))
    };
    let state = match text(pr, "state")?.as_str() {
        "OPEN" => PrState::Open,
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        s => bail!("gh が知らない PR の状態を返した: {s}"),
    };
    let head = text(pr, "headRefOid")?;
    let commit = &pr["commits"]["nodes"][0]["commit"];
    // 読んだ CI が、別の commit のものなら使わない
    if state == PrState::Open && commit["oid"].as_str() != Some(&head) {
        bail!("PR の head と、CI の付いた commit が食い違っている");
    }
    let suites = &commit["checkSuites"];
    let contexts = &commit["statusCheckRollup"]["contexts"];
    // 読み切れないものを、通ったことにしない
    if [suites, contexts].iter().any(|c| c["pageInfo"]["hasNextPage"] == true) {
        bail!("CI が 100 を超えていて、全部は確かめられない");
    }
    let list = |v: &serde_json::Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let mut checks = Vec::new();
    let contexts = list(contexts);
    for c in &contexts {
        // 同じワークフローの同じ検査が、同じ commit でもう一度流れていれば、新しい方だけを見る(古い方は、途中で
        // 取り消されていることがある)。まだ始まっていないものは、いちばん新しい
        let key = |c: &serde_json::Value| {
            let run = &c["checkSuite"]["workflowRun"];
            run["workflow"]["name"].as_str().map(|w| (w.to_string(), run["event"].clone(), c["name"].clone()))
        };
        let newer =
            |a: &serde_json::Value, b: &serde_json::Value| match (a["startedAt"].as_str(), b["startedAt"].as_str()) {
                (a, Some(b)) => a.is_none_or(|a| a > b),
                (_, None) => false,
            };
        // 流し直しは、前の回が終わってから始まる。同じ回の中で、前が終わる前に始まったものは、名前が同じだけの別のジョブ
        let beside = |o: &serde_json::Value| {
            let suite = |x: &serde_json::Value| x["checkSuite"]["id"].as_str().map(String::from);
            let started = o["startedAt"].as_str();
            suite(o).is_some()
                && suite(o) == suite(c)
                && started.is_some_and(|s| c["completedAt"].as_str().is_none_or(|end| s < end))
        };
        if key(c).is_some() && contexts.iter().any(|o| key(o) == key(c) && newer(o, c) && !beside(o)) {
            continue;
        }
        let required = c["isRequired"].as_bool().context("gh の答えに isRequired が無い")?;
        let (name, ok) = if c["__typename"] == "CheckRun" {
            let ok = (text(c, "status")? == "COMPLETED")
                .then(|| matches!(c["conclusion"].as_str(), Some("SUCCESS" | "NEUTRAL" | "SKIPPED")));
            (text(c, "name")?, ok)
        } else {
            let ok = match text(c, "state")?.as_str() {
                "SUCCESS" => Some(true),
                "PENDING" | "EXPECTED" => None,
                _ => Some(false),
            };
            (text(c, "context")?, ok)
        };
        let started = c["startedAt"].as_str().or(c["createdAt"].as_str()).map(Into::into);
        let skipped = matches!(c["conclusion"].as_str(), Some("NEUTRAL" | "SKIPPED"));
        let cancelled = c["conclusion"] == "CANCELLED";
        // 見せる形にして変わった名前は、方針に書いた別の名前と同じにならないように印を付ける
        let shown = one_line(&name);
        let name = if shown == name { shown } else { shown + "…" };
        checks.push(Check { name, required, ok, skipped, cancelled, started });
    }
    let running = list(suites).iter().filter(|s| !s["workflowRun"].is_null() && s["status"] != "COMPLETED").count();
    Ok(Seen {
        state,
        head,
        base: text(pr, "baseRefName")?,
        draft: pr["isDraft"].as_bool().unwrap_or(false),
        mergeable: text(pr, "mergeable")?,
        merge_state: text(pr, "mergeStateStatus")?,
        queue: pr["isMergeQueueEnabled"].as_bool().context("gh の答えに isMergeQueueEnabled が無い")?,
        checks,
        running,
    })
}

/// 人に見せる、PR の様子
#[derive(Debug, Clone)]
pub struct PrCard {
    pub url: String,
    pub title: String,
    pub seen: Seen,
    /// 変えたファイル
    pub files: Vec<String>,
    /// 名前を変えたものの、元の名前
    pub before: Vec<String>,
}

/// PR `url` を、GitHub から読む。読むあいだに head が動いたか、読み切れなければ断る
pub fn card(dir: &Path, url: &str) -> Result<PrCard> {
    let at =
        url.trim_end_matches('/').rsplit_once("/pull/").and_then(|(repo, _)| slug(repo)).context("PR の URL でない")?;
    let n = number(&at, url)?;
    let path = format!("repos/{}/{}/pulls/{n}", at.owner, at.repo);
    let pr = gh(dir, &["api", &path, "--hostname", &at.host])?;
    let pr: serde_json::Value = serde_json::from_str(&pr).context("gh の答えが読めない")?;
    let list = format!("{path}/files?per_page=100");
    let names = ".[] | [.filename, .previous_filename // empty]";
    let out = gh(dir, &["api", &list, "--hostname", &at.host, "--paginate", "--jq", &format!("{names} | tojson")])?;
    let rows = out.lines().filter(|l| !l.trim().is_empty()).map(serde_json::from_str::<Vec<String>>);
    let rows = rows.collect::<std::result::Result<Vec<_>, _>>().context("gh の、変えたファイルの一覧が読めない")?;
    if pr["changed_files"].as_u64() != Some(rows.len() as u64) {
        bail!("PR の変えたファイルを、全部は読めない({} 個まで読めた)", rows.len());
    }
    let seen = see(dir, &at, url)?;
    if pr["head"]["sha"].as_str() != Some(&seen.head) {
        bail!("読んでいるあいだに、PR の head が動いた。もう一度頼む");
    }
    let title = pr["title"].as_str().context("gh の答えに、題が無い")?.to_string();
    let (mut files, mut before) = (Vec::new(), Vec::new());
    for row in rows {
        let mut row = row.into_iter();
        files.extend(row.next());
        before.extend(row);
    }
    // 渡された URL には、ログインの情報や、余計な語が付いていることがある
    Ok(PrCard { url: format!("https://{at}/pull/{n}"), title, seen, files, before })
}

/// PR `url` の今の head(閉じたか、マージされていれば None)
pub fn open_head(dir: &Path, url: &str) -> Result<Option<String>> {
    let g = crate::worktree::gh_pr(dir, url)?;
    Ok(g.head.filter(|_| g.state == PrState::Open))
}

/// PR をマージする(マージコミットだけ。許しの commit から動いていたら、GitHub が断る)
pub fn merge(dir: &Path, at: &Slug, url: &str, permit: &crate::permit::Permit) -> Result<()> {
    let n = number(at, url)?.to_string();
    gh(dir, &["pr", "merge", &n, "-R", &at.to_string(), "--merge", "--match-head-commit", permit.head()]).map(drop)
}

/// PR のブランチの更新を頼んだ結果
#[derive(Debug, PartialEq)]
pub enum Update {
    /// 頼めた(PR のブランチ)
    Asked(String),
    /// 向き先の新しい分は、もう入っている
    Already,
    /// 向き先が、既定ブランチでない(下の PR のブランチが消えると、GitHub が変える)
    Base(String),
    /// 進めているワークフローのブランチなので、頼まない
    Held,
    /// やり直しても変わらないわけ
    Left(String),
}

/// PR のブランチを、向き先の新しい分で更新するよう頼む(GitHub がマージコミットを作る。ぶつかれば何も変えない)。自分の
/// リポジトリのものだけ。`flow` なら、`dir` がいまいるブランチの
/// PR には頼まない(head が動くと、段がやり直しになる)。あとで頼み直せば済むかもしれない失敗は Err
pub fn update_branch(dir: &Path, url: &str, flow: bool) -> Result<Update> {
    let at = origin(dir)?;
    let n = number(&at, url)?;
    if !login(dir, &at)?.eq_ignore_ascii_case(&at.owner) {
        return Ok(Update::Left(format!("{at} の持ち主が、gh のログインと違う")));
    }
    let path = format!("repos/{}/{}/pulls/{n}", at.owner, at.repo);
    let pr = gh(dir, &["api", &path, "--hostname", &at.host])?;
    let pr: serde_json::Value = serde_json::from_str(&pr).context("gh の答えが読めない")?;
    let word = |v: &serde_json::Value| v.as_str().map(str::to_string).context("gh の答えに、向き先か head が無い");
    let base = word(&pr["base"]["ref"])?;
    if Some(base.as_str()) != pr["base"]["repo"]["default_branch"].as_str() {
        return Ok(Update::Base(one_line(&base)));
    }
    let branch = word(&pr["head"]["ref"])?;
    if pr["head"]["repo"]["full_name"] != pr["base"]["repo"]["full_name"] {
        return Ok(Update::Left("フォークからの PR".into()));
    }
    if flow {
        // rebase の途中などでブランチにいなければ、どれを触っているか分からないので、頼まない
        let here = git(dir, &["branch", "--show-current"])?;
        if here.is_empty() || here == branch {
            return Ok(Update::Held);
        }
    }
    // 見た head から動いていたら、GitHub が断る
    let head = format!("expected_head_sha={}", word(&pr["head"]["sha"])?);
    let path = format!("{path}/update-branch");
    let Err(e) = gh(dir, &["api", &path, "--hostname", &at.host, "-X", "PUT", "-f", &head]) else {
        return Ok(Update::Asked(branch));
    };
    let said = format!("{e:#}").to_lowercase();
    match () {
        _ if said.contains("no new commits") => Ok(Update::Already),
        _ if said.contains("merge conflict") => Ok(Update::Left("向き先とぶつかる".into())),
        _ => Err(e),
    }
}

/// issue `n` の、`mark` の入った自分のコメントの URL
pub fn comment_with(dir: &Path, at: &Slug, n: u64, mark: &str) -> Result<Option<String>> {
    let me = login(dir, at)?;
    let path = format!("repos/{}/{}/issues/{n}/comments?per_page=100", at.owner, at.repo);
    let out = gh(
        dir,
        &["api", &path, "--hostname", &at.host, "--paginate", "--jq", ".[] | {body, html_url, login: .user.login}"],
    )?;
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        let c: serde_json::Value = serde_json::from_str(line).context("gh のコメントの一覧が読めない")?;
        // 印は誰でも書けるので、自分のものだけを見る
        if c["login"] == me.as_str() && c["body"].as_str().is_some_and(|b| b.contains(mark)) {
            return Ok(Some(c["html_url"].as_str().unwrap_or_default().into()));
        }
    }
    Ok(None)
}

/// 開いている issue `n` にコメントを書き、URL を返す
pub fn comment(dir: &Path, at: &Slug, n: u64, body: &str) -> Result<String> {
    let path = format!("repos/{}/{}/issues/{n}", at.owner, at.repo);
    let kind = gh(
        dir,
        &["api", &path, "--hostname", &at.host, "--jq", ".state + (if .pull_request then \" pr\" else \"\" end)"],
    )?;
    if kind.trim() != "open" {
        bail!("#{n} は、開いている issue でない");
    }
    let file = crate::private_file(body)?;
    let arg = format!("body=@{}", file.path().display());
    gh(
        dir,
        &["api", &format!("{path}/comments"), "--hostname", &at.host, "-X", "POST", "-F", &arg, "--jq", ".html_url"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revert_names_what_it_undoes() {
        let at = slug("https://github.com/o/r").unwrap();
        assert_eq!(undone(&at, "revert-12-fix", "Reverts o/r#12"), [12]);
        assert_eq!(undone(&at, "undo", "わけ\nReverts o/r#7\nReverts #8"), [7, 8]);
        // よそのリポジトリの番号や、ただ番号が出てくるだけのものは、取り違えない
        assert!(undone(&at, "revert-fix", "Reverts other/r#12\nsee #3").is_empty());
    }

    #[test]
    fn repositories_are_read_from_urls() {
        let is = |u: &str| slug(u).map(|s| s.to_string());
        let want = Some("github.com/me/a.b".to_string());
        for u in [
            "https://github.com/me/a.b.git",
            "https://user:tok@GitHub.com/me/a.b/",
            "ssh://git@github.com:22/me/a.b.git",
            "git@github.com:me/a.b.git",
        ] {
            assert_eq!(is(u), want, "{u}");
        }
        for u in [
            "/tmp/x/origin.git",
            "file:///tmp/a/b",
            "https://github.com/me",
            "git@github.com:me/a/b",
            "https://github.com/-R/b",
        ] {
            assert_eq!(is(u), None, "{u}");
        }
    }

    #[test]
    fn a_pr_of_another_repository_is_refused() {
        let at = slug("https://github.com/me/proj").unwrap();
        assert_eq!(number(&at, "https://github.com/Me/proj/pull/7").unwrap(), 7);
        assert!(number(&at, "https://github.com/other/proj/pull/7").is_err());
        assert!(number(&at, "https://ghe.example.com/me/proj/pull/7").is_err());
    }

    #[test]
    fn what_cannot_be_read_is_not_taken_as_passed() {
        let pr = |oid: &str, more: bool, nodes: &str| {
            format!(
                r#"{{"data":{{"repository":{{"pullRequest":{{"state":"OPEN","headRefOid":"h","baseRefName":"main","isDraft":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isMergeQueueEnabled":false,"commits":{{"nodes":[{{"commit":{{"oid":"{oid}","checkSuites":{{"pageInfo":{{"hasNextPage":false}},"nodes":[{{"status":"QUEUED","workflowRun":null}},{{"status":"IN_PROGRESS","workflowRun":{{"id":"x"}}}}]}},"statusCheckRollup":{{"contexts":{{"pageInfo":{{"hasNextPage":{more}}},"nodes":[{nodes}]}}}}}}}}]}}}}}}}}}}"#
            )
        };
        let run = r#"{"__typename":"CheckRun","name":"a","status":"COMPLETED","conclusion":"CANCELLED","isRequired":true},
            {"__typename":"CheckRun","name":"b","status":"QUEUED","conclusion":null,"isRequired":false},
            {"__typename":"StatusContext","context":"c","state":"SUCCESS","isRequired":false}"#;
        let s = read_seen(&pr("h", false, run)).unwrap();
        assert_eq!(s.checks.iter().map(|c| c.ok).collect::<Vec<_>>(), [Some(false), None, Some(true)]);
        assert_eq!(s.running, 1);
        assert!(read_seen(&pr("old", false, run)).is_err());
        // 同じ検査は新しい方だけ。別のワークフローの同じ名前のものは、どちらも見る
        let one = |w: &str, at: &str, end: &str| {
            format!(
                r#"{{"__typename":"CheckRun","name":"nix\nx","status":"COMPLETED","conclusion":"{end}","startedAt":"{at}","isRequired":false,"checkSuite":{{"workflowRun":{{"event":"pull_request","workflow":{{"name":"{w}"}}}}}}}}"#
            )
        };
        let two = [one("CI", "2026-01-01", "CANCELLED"), one("CI", "2026-01-02", "SUCCESS")].join(",");
        let s = read_seen(&pr("h", false, &two)).unwrap();
        assert_eq!(s.checks.iter().map(|c| (c.name.as_str(), c.ok)).collect::<Vec<_>>(), [("nix x…", Some(true))]);
        let two = [one("CI", "2026-01-01", "FAILURE"), one("other", "2026-01-02", "SUCCESS")].join(",");
        assert_eq!(read_seen(&pr("h", false, &two)).unwrap().checks.len(), 2);
        // 同じ回の中で、前のものが終わる前に始まったものは、名前が同じだけの別のジョブ。どちらも見る
        let job = |suite: &str, start: &str, end: &str, how: &str| {
            let end = if end.is_empty() { "null".into() } else { format!("\"{end}\"") };
            one("CI", start, how)
                .replace("\"checkSuite\":{", &format!("\"completedAt\":{end},\"checkSuite\":{{\"id\":\"{suite}\","))
        };
        let seen = |a: String, b: String| read_seen(&pr("h", false, &[a, b].join(","))).unwrap().checks.len();
        let next = || job("s", "2026-01-03", "2026-01-04", "SUCCESS");
        assert_eq!(seen(job("s", "2026-01-01", "2026-01-05", "FAILURE"), next()), 2);
        // 終わってから始まったものと、別の回のものは、流し直し
        assert_eq!(seen(job("s", "2026-01-01", "2026-01-02", "FAILURE"), next()), 1);
        assert_eq!(seen(job("t", "2026-01-01", "2026-01-05", "CANCELLED"), next()), 1);
        assert!(read_seen(&pr("h", true, run)).is_err());
        assert!(read_seen(r#"{"data":{"repository":{"pullRequest":null}}}"#).is_err());
    }

    #[test]
    fn a_push_goes_only_where_the_task_was_made_for() {
        let d = std::env::temp_dir().join(format!("garenne-origin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let run = |args: &[&str]| git(&d, args).unwrap();
        run(&["init", "-q"]);
        assert_eq!(destination(&d), None);
        run(&["remote", "add", "origin", "https://github.com/me/proj"]);
        let was = destination(&d);
        assert!(was.as_deref().is_some_and(|w| w.ends_with("me/proj")), "{was:?}");
        let ok = || origin_as(&d, was.as_deref()).is_ok();
        assert!(ok());
        // 書き方だけが違うものは、同じ
        run(&["remote", "set-url", "origin", "git@github.com:Me/proj.git"]);
        assert!(ok());
        // 置き換えで、別のところへ行く(`origin` だけでは分からない)
        run(&["config", "url./tmp/fake.git.insteadOf", "git@github.com:Me/proj.git"]);
        assert!(origin(&d).is_ok() && !ok());
        // 試しのために、わざと置き換えてから立てたタスクは、変わらなければ通す
        let toy = meant(&d);
        assert!(toy.as_deref().is_some_and(|t| t.contains("/tmp/fake.git")) && origin_as(&d, toy.as_deref()).is_ok());
        run(&["config", "--unset", "url./tmp/fake.git.insteadOf"]);
        run(&["remote", "set-url", "origin", "https://github.com/me/other"]);
        assert!(!ok() && origin_as(&d, None).is_ok() && origin_as(&d, toy.as_deref()).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
