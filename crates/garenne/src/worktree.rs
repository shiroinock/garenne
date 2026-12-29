//! タスクの worktree の枠(slot)。
//!
//! 枠は `~/garenne/<リポジトリ>/slot-<N>` に置き、片付けで消さずに使い回す(無視しているファイル、つまり
//! node_modules や target などの依存とビルドの結果を、次のタスクがそのまま使えるように)。次のタスクは、
//! 空いていて、追跡しているファイルにも無視していない新しいファイルにも変更の無い枠を選び、そこで新しい
//! ブランチに切り替える。使える枠が無ければ、新しい枠を `git worktree add` で足す。
//!
//! 置き場所の頭は `GARENNE_WORKTREES` で変えられる(既定は `$HOME/garenne`)。git は `GARENNE_GIT`、無ければ
//! `PATH` の `git` を使う。

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// ネットワークに出る git(fetch・ls-remote)を待つ長さ。過ぎたら止める(つながったまま固まるリモートで、
/// タスクを立てる頼みが待ち続けないように)
const NETWORK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 枠を切り替える・足す git を待つ長さ(hook や LFS の取り込みで固まっても、枠の鍵を持ったまま待ち続けない
/// ように。大きいリポジトリの取り出しも収まるよう、長めにする)
const CHECKOUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// git を動かして、標準出力(終わりの改行を除く)を返す。失敗したら標準エラーを添えて返す
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_within(dir, args, None)
}

/// git を動かす。`timeout` を過ぎたら止めて失敗にする
pub(crate) fn git_within(dir: &Path, args: &[&str], timeout: Option<std::time::Duration>) -> Result<String> {
    let bin = std::env::var_os("GARENNE_GIT").unwrap_or_else(|| "git".into());
    run_git(&bin, dir, args, timeout)
}

fn run_git(bin: &std::ffi::OsStr, dir: &Path, args: &[&str], timeout: Option<std::time::Duration>) -> Result<String> {
    run(git_cmd(bin, dir, args), &format!("git {}", args.join(" ")), timeout)
}

/// git を動かして、標準出力をバイトのまま返す(ファイルの名前を、UTF-8 でなくても崩さずに読むため)
fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let bin = std::env::var_os("GARENNE_GIT").unwrap_or_else(|| "git".into());
    run_bytes(git_cmd(&bin, dir, args), &format!("git {}", args.join(" ")), None)
}

/// `base` から `head` までに変わったファイル(根からの相対パス)。名前を変えたものは、前と後の両方を返す
pub fn changed_files(dir: &Path, base: &str, head: &str) -> Result<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStringExt;
    let args = ["diff", "--name-only", "--no-renames", "--no-relative", "--ignore-submodules=none", "-z", base, head];
    let out = git_bytes(dir, &args)?;
    Ok(out.split(|b| *b == 0).filter(|f| !f.is_empty()).map(|f| std::ffi::OsString::from_vec(f.to_vec())).collect())
}

/// まだコミットしていない変更のあるファイル(根からの相対パス。無視していない新しいファイルを含む)
pub fn uncommitted_files(dir: &Path) -> Result<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStringExt;
    let out = git_bytes(
        dir,
        // 作業中のリードの git とぶつからないよう、index の鍵を取らない
        &["--no-optional-locks", "status", "--porcelain", "-z", "--untracked-files=all", "--no-renames"],
    )?;
    // 1つは「状態の2文字・空白・パス」
    Ok(out.split(|b| *b == 0).filter_map(|e| Some(std::ffi::OsString::from_vec(e.get(3..)?.to_vec()))).collect())
}

/// `base` から `head` までの差分。人の設定の外の diff や textconv を通さず、中身そのものの差分にする。作業フォルダの
/// `.gitattributes` も読まない(`-diff` などで、変えた中身が差分から消えないように)
pub fn diff(dir: &Path, base: &str, head: &str) -> Result<Vec<u8>> {
    let args = ["diff", "--find-renames", "--no-ext-diff", "--no-textconv", "--no-color", "--no-relative"];
    let mut cmd = git_command(dir, &[&args[..], &["--ignore-submodules=none", base, head]].concat());
    // 引数の --attr-source と違い、知らない古い git(2.41 より前)でも、読み飛ばされるだけで差分は取れる
    cmd.env("GIT_ATTR_SOURCE", git(dir, &["hash-object", "-t", "tree", "/dev/null"])?);
    run_bytes(cmd, "git diff", None)
}

/// エージェント向けの決まり(AGENTS.md・CLAUDE.md)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentRules {
    pub files: Vec<RuleFile>,
    /// 見つけたが、中身を渡せないもの(たどれないリンク・`@` で取り込むファイル・`.claude/rules/`)
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFile {
    /// 中身のあるファイル(根からの相対。リンクなら、指す先)
    pub path: String,
    /// 効くフォルダ(根からの相対。空なら、リポジトリの全体)
    pub under: Vec<String>,
    pub text: Vec<u8>,
}

/// `commit` にある決まりのうち、`files` のどれかに効くもの。リンクは、同じ commit の中でたどる
pub fn agent_rules(dir: &Path, commit: &str, files: &[std::ffi::OsString]) -> Result<AgentRules> {
    let tree = git_bytes(dir, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let tree = String::from_utf8_lossy(&tree);
    // <mode> <type> <id>\t<path>
    let entries: std::collections::BTreeMap<&str, (&str, &str)> = tree
        .split('\0')
        .filter_map(|e| {
            let (meta, path) = e.split_once('\t')?;
            let mut words = meta.split(' ');
            Some((path, (words.next()?, words.nth(1)?)))
        })
        .collect();
    let blob = |id: &str| git_bytes(dir, &["cat-file", "blob", id]);
    let applies = |d: &Path| files.iter().any(|f| Path::new(f).starts_with(d));
    let mut out = AgentRules::default();
    for path in entries.keys() {
        let p = Path::new(path);
        let parent = p.parent().unwrap_or(Path::new(""));
        if let Some((d, _)) = format!("/{path}").split_once("/.claude/rules/") {
            if applies(Path::new(d.trim_start_matches('/'))) {
                out.missing.push(path.to_string());
            }
            continue;
        }
        if !p.file_name().is_some_and(|n| n == "AGENTS.md" || n == "CLAUDE.md") {
            continue;
        }
        // `.claude/CLAUDE.md` は、その1つ上のフォルダに効く
        let under = if parent.ends_with(".claude") { parent.parent().unwrap_or(parent) } else { parent };
        if !applies(under) {
            continue;
        }
        let mut at = Some(path.to_string());
        let mut found = None;
        for _ in 0..8 {
            let Some((a, (mode, id))) = at.take().and_then(|a| entries.get(a.as_str()).map(|e| (a, *e))) else { break };
            match mode {
                "120000" => {
                    let to = String::from_utf8_lossy(&blob(id)?).into_owned();
                    at = inside(Path::new(&a).parent().unwrap_or(Path::new("")), &to);
                }
                "100644" | "100755" => {
                    found = Some((a, id));
                    break;
                }
                _ => break,
            }
        }
        let Some((real, id)) = found else {
            out.missing.push(path.to_string());
            continue;
        };
        let under = under.to_string_lossy().into_owned();
        match out.files.iter_mut().find(|f| f.path == real) {
            Some(f) if f.under.contains(&under) => {}
            Some(f) => f.under.push(under),
            None => out.files.push(RuleFile { path: real, under: vec![under], text: blob(id)? }),
        }
    }
    // `@` の取り込みは、たどらずに名前だけを出す
    for f in &out.files {
        let from = Path::new(&f.path).parent().unwrap_or(Path::new(""));
        for word in String::from_utf8_lossy(&f.text).split_whitespace().filter_map(|w| w.strip_prefix('@')) {
            let Some(to) = inside(from, word).filter(|t| entries.contains_key(t.as_str())) else { continue };
            if !out.missing.contains(&to) && !out.files.iter().any(|f| f.path == to) {
                out.missing.push(to);
            }
        }
    }
    Ok(out)
}

/// `head` の変更を比べる元の commit:既定ブランチの先端 `tip` か、始めた元 `start` と分かれたところの、`head` に近い方。
/// `start` がもう無ければ `tip` だけを見る
pub fn fork_point(dir: &Path, head: &str, tip: &str, start: &str) -> Result<String> {
    let base = git(dir, &["merge-base", tip, head])?;
    // 既定ブランチでないところから始めたなら、そのブランチの変更は含めない
    let Ok(own) = git(dir, &["merge-base", start, head]) else { return Ok(base) };
    // head が始めた元に含まれているのは、まだコミットが無いか、もとのブランチに取り込まれたとき。取り込まれたのなら、
    // 既定ブランチから見る
    let unstarted = || git(dir, &["rev-parse", "--verify", &format!("{start}^{{commit}}")]).is_ok_and(|c| c == head);
    let nearer = (own != head || unstarted()) && git(dir, &["merge-base", "--is-ancestor", &base, &own]).is_ok();
    Ok(if nearer { own } else { base })
}

/// フォルダ `dir`(根からの相対)から見た `to` を、根からの相対にする。根の外に出るなら None
fn inside(dir: &Path, to: &str) -> Option<String> {
    use std::path::Component;
    let mut out: Vec<&str> = dir.iter().filter_map(|c| c.to_str()).collect();
    for c in Path::new(to).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()?),
            Component::Normal(c) => out.push(c.to_str()?),
            _ => return None,
        }
    }
    Some(out.join("/"))
}

/// git のコマンド(流し方は呼ぶ側が決める)
fn git_command(dir: &Path, args: &[&str]) -> Command {
    git_cmd(&std::env::var_os("GARENNE_GIT").unwrap_or_else(|| "git".into()), dir, args)
}

/// 見るリポジトリや設定を差し替える変数(`git rev-parse --local-env-vars` と、探す範囲を狭めるもの)
const GIT_REPO_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CEILING_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

/// [`git_command`] を、本体のものでなく `env` の環境で動かすもの。`dir` のリポジトリを見るように、
/// [`GIT_REPO_VARS`] は外す。git の場所は、いつもどおり本体の `GARENNE_GIT` が勝つ
pub(crate) fn git_command_as(env: &std::collections::BTreeMap<String, String>, dir: &Path, args: &[&str]) -> Command {
    let base = git_command(dir, args);
    let mut cmd = Command::new(base.get_program());
    cmd.args(base.get_args()).env_clear();
    cmd.envs(env.iter().filter(|(k, _)| !GIT_REPO_VARS.contains(&k.as_str())));
    cmd.envs(base.get_envs().filter_map(|(k, v)| Some((k, v?))));
    cmd
}

fn git_cmd(bin: &std::ffi::OsStr, dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(bin);
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        // 人の設定の言葉に左右されないよう、出力を読むものは英語にする
        .env("LC_ALL", "C")
        // 認証を対話で聞かない(本体は端末を持たないので、聞かれると止まる)
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

/// コマンドを動かして、標準出力(終わりの改行を除く)を返す。失敗したら標準エラーを添えて返す。`timeout` を
/// 過ぎたら止めて失敗にする
pub(crate) fn run(cmd: Command, what: &str, timeout: Option<std::time::Duration>) -> Result<String> {
    let out = run_bytes(cmd, what, timeout)?;
    Ok(String::from_utf8_lossy(&out).trim_end_matches('\n').to_string())
}

/// コマンドを動かして、標準出力をバイトのまま返す。エラーには、URL のログインの情報を出さない
fn run_bytes(mut cmd: Command, what: &str, timeout: Option<std::time::Duration>) -> Result<Vec<u8>> {
    use std::process::Stdio;
    let what = &without_login(what);
    let bin = cmd.get_program().to_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{what} を動かせない({})", Path::new(&bin).display()))?;
    // 出力は別の糸で少しずつ読んで溜める(溜まって止まらないように)。読み切ったら知らせる
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let bufs: [std::sync::Arc<std::sync::Mutex<Vec<u8>>>; 2] = Default::default();
    for (i, mut pipe) in [
        Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>,
        Box::new(child.stderr.take().unwrap()),
    ]
    .into_iter()
    .enumerate()
    {
        let (tx, buf) = (tx.clone(), bufs[i].clone());
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&chunk[..n]);
            }
            let _ = tx.send(());
        });
    }
    drop(tx);
    let deadline = timeout.map(|t| std::time::Instant::now() + t);
    let status = match deadline {
        None => child.wait()?,
        Some(d) => loop {
            if let Some(st) = child.try_wait()? {
                break st;
            }
            if std::time::Instant::now() >= d {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{what} が {} 秒で終わらなかった", timeout.unwrap().as_secs());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        },
    };
    // git が終わっても、管を受け継いだ子(ssh の ControlMaster など)が残っていると、読み切るのを待ち続けて
    // しまう。期限のあるものは期限まで(少なくとも 1 秒)だけ待ち、それまでに読めた分で答える
    for _ in 0..2 {
        let done = match deadline {
            None => rx.recv().is_ok(),
            Some(d) => {
                let left =
                    d.saturating_duration_since(std::time::Instant::now()).max(std::time::Duration::from_secs(1));
                rx.recv_timeout(left).is_ok()
            }
        };
        if !done {
            break;
        }
    }
    let take = |b: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>| {
        std::mem::take(&mut *b.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let out = std::process::Output { status, stdout: take(&bufs[0]), stderr: take(&bufs[1]) };
    if !out.status.success() {
        bail!("{what} が失敗した: {}", without_login(String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// タスクを立てるリポジトリ
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    /// 元のチェックアウト(worktree でなく、.git を持つほう)の場所
    pub top: PathBuf,
    /// 枠の置き場所の名前(元のチェックアウトのフォルダの名前)
    pub name: String,
    /// git の共有の置き場所(`.git`)。枠がこのリポジトリのものかを、これで見分ける
    pub common: PathBuf,
}

/// 既定ブランチの先端
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Tip {
    pub branch: String,
    pub commit: String,
    pub from: TipFrom,
}

/// 先端をどこで知ったか
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TipFrom {
    /// origin に聞いた
    Origin,
    /// origin に聞かず、手元にある origin のもの(古いかもしれない)
    Offline,
    /// origin が無いので、元のチェックアウトの今のブランチ
    Local,
}

impl Repo {
    /// `dir` を含むリポジトリ(dir が worktree の中でも、元のチェックアウトを返す)
    pub fn find(dir: &Path) -> Result<Repo> {
        let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .with_context(|| format!("{} は git のリポジトリの中でない", dir.display()))?;
        let common = std::fs::canonicalize(&common).with_context(|| format!("{common} が無い"))?;
        if git(dir, &["rev-parse", "--is-bare-repository"])? == "true" {
            bail!("中身の無いリポジトリ(bare)には、タスクを立てられない");
        }
        // 元のチェックアウトは、共有の置き場所(.git)の親
        if common.file_name().is_none_or(|n| n != ".git") {
            bail!("元のチェックアウトが分からない(git の置き場所が {} にある)", common.display());
        }
        let top = common.parent().context("元のチェックアウトが分からない")?.to_path_buf();
        let name = top.file_name().and_then(|n| n.to_str()).context("リポジトリのフォルダの名前が UTF-8 でない")?;
        Ok(Repo { name: name.to_string(), top: top.clone(), common })
    }

    /// 枠を置くフォルダ。同じ名前の別のリポジトリと重ならないよう、フォルダに元のチェックアウトの場所を
    /// 書いておき、違えば `<名前>-2` などにずらす
    pub fn slots_dir(&self, root: &Path) -> Result<PathBuf> {
        let me = self.top.to_string_lossy().into_owned();
        // 記録や git が返す場所と比べられるよう、リンクをたどった場所にする(/tmp と /private/tmp など)
        std::fs::create_dir_all(root).with_context(|| format!("{} を作れない", root.display()))?;
        let root = &std::fs::canonicalize(root)?;
        for n in 1..100 {
            let dir = if n == 1 { root.join(&self.name) } else { root.join(format!("{}-{n}", self.name)) };
            let mark = dir.join(".garenne-repo");
            match std::fs::read_to_string(&mark) {
                Ok(s) if s.trim_end() == me => return Ok(dir),
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // 印の無いフォルダに、ほかのものが入っていれば使わない(人が置いたものに混ぜないように)
                    if dir.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
                        continue;
                    }
                    std::fs::create_dir_all(&dir).with_context(|| format!("{} を作れない", dir.display()))?;
                    std::fs::write(&mark, format!("{me}\n"))?;
                    return Ok(dir);
                }
                Err(e) => return Err(e).with_context(|| format!("{} を読めない", mark.display())),
            }
        }
        bail!("{} の下に、枠を置くフォルダを決められない", root.display())
    }

    /// 作るブランチの頭:origin の持ち主(GitHub の `owner/repo` の owner)、無ければ git の user.name
    pub fn branch_owner(&self) -> Option<String> {
        let from_remote = git(&self.top, &["remote", "get-url", "origin"]).ok().and_then(|u| owner_of(&u));
        from_remote
            .or_else(|| git(&self.top, &["config", "user.name"]).ok().map(|n| slug(&n)).filter(|s| !s.is_empty()))
    }

    /// 枝分かれのもと:`base` を指せばそれ、無ければ origin の既定のブランチ(origin が無いときだけ今のブランチ)。
    /// origin があれば先に取ってきて、`origin/<base>` から分ける。返すのは (ブランチの名前, 分ける元)
    pub fn start_point(&self, base: Option<&str>) -> Result<(String, String)> {
        let has_origin = git(&self.top, &["remote", "get-url", "origin"]).is_ok();
        let base = match base {
            Some(b) => b.to_string(),
            None if has_origin => self.origin_default()?,
            None => git(&self.top, &["symbolic-ref", "--short", "HEAD"]).context("今のブランチが分からない")?,
        };
        // ブランチの名前の形だけを受け付ける(refspec の形 `a:b`・`+a` を fetch に渡して、手元のブランチを
        // 書き換えないように)
        if base.starts_with('-')
            || base.contains([':', '+', '*', '^', '~'])
            || git(&self.top, &["check-ref-format", "--branch", &base]).is_err()
        {
            bail!("分ける元のブランチの名前に使えない: {base}");
        }
        if has_origin {
            // 取ってこられなくても(ネットワークが無い、など)、手元にある origin のものから分ける
            let spec = format!("+refs/heads/{base}:refs/remotes/origin/{base}");
            let _ = git_within(&self.top, &["fetch", "--quiet", "origin", "--", &spec], Some(NETWORK_TIMEOUT));
            let remote = format!("origin/{base}");
            if git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_ok() {
                return Ok((base, remote));
            }
        }
        git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{base}")])
            .with_context(|| format!("分ける元のブランチ {base} が無い"))?;
        Ok((base.clone(), base))
    }

    /// origin の既定のブランチ:手元の `origin/HEAD`、無ければ origin に聞き、聞けなければ手元の `origin/main`・
    /// `origin/master`。どれも無ければ断る(元のチェックアウトの作業中のブランチから、黙って分けないように)
    fn origin_default(&self) -> Result<String> {
        if let Some(h) = self.origin_head() {
            return Ok(h);
        }
        if let Ok(out) = git_within(&self.top, &["ls-remote", "--symref", "origin", "HEAD"], Some(NETWORK_TIMEOUT))
            && let Some(h) = out.lines().find_map(|l| {
                l.strip_prefix("ref: refs/heads/").and_then(|r| r.split_whitespace().next()).map(str::to_string)
            })
        {
            return Ok(h);
        }
        for b in ["main", "master"] {
            if git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{b}")]).is_ok() {
                return Ok(b.to_string());
            }
        }
        bail!("origin の既定のブランチが分からない。--base で分ける元を指す")
    }

    /// 手元の `origin/HEAD` が指すブランチの名前(`--short` は、同じ名前のブランチやタグがあると形が変わるので使わない)
    fn origin_head(&self) -> Option<String> {
        let r = git(&self.top, &["symbolic-ref", "refs/remotes/origin/HEAD"]).ok()?;
        r.strip_prefix("refs/remotes/origin/").map(str::to_string)
    }

    /// 既定ブランチの先端。origin に名前と先端を聞き、手元に無ければ取ってくる。届かなければ断る(古いものを黙って
    /// 使わないように)。`offline` なら origin に聞かず、手元の `origin/HEAD` のものを返す。origin が無ければ、元の
    /// チェックアウトの今のブランチ
    pub fn default_tip(&self, offline: bool) -> Result<Tip> {
        let commit = |r: &str| git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]);
        if git(&self.top, &["remote", "get-url", "origin"]).is_err() {
            // --short は、同じ名前のタグがあると heads/ の付いた名前を返すので使わない
            let head = git(&self.top, &["symbolic-ref", "HEAD"]).context("今のブランチが分からない")?;
            let branch = head.strip_prefix("refs/heads/").context("今のブランチが分からない")?.to_string();
            let commit = commit(&format!("refs/heads/{branch}"))
                .with_context(|| format!("ブランチ {branch} に、まだコミットが無い"))?;
            return Ok(Tip { branch, commit, from: TipFrom::Local });
        }
        if offline {
            let branch = self.origin_head().context(
                "手元の origin/HEAD が無く、既定のブランチが分からない(git remote set-head origin -a で作る)",
            )?;
            let commit = commit(&format!("refs/remotes/origin/{branch}"))
                .with_context(|| format!("手元に origin/{branch} が無い"))?;
            return Ok(Tip { branch, commit, from: TipFrom::Offline });
        }
        let out = git_within(&self.top, &["ls-remote", "--symref", "origin", "HEAD"], Some(NETWORK_TIMEOUT))
            .context("origin に既定のブランチを聞けない")?;
        // HEAD で終わる名前のブランチも並ぶので、名前が HEAD そのものの行だけを見る
        let heads = || out.lines().filter_map(|l| l.strip_suffix("\tHEAD"));
        let (Some(branch), Some(tip)) =
            (heads().find_map(|l| l.strip_prefix("ref: refs/heads/")), heads().find(|l| !l.starts_with("ref: ")))
        else {
            bail!("origin の既定のブランチが分からない");
        };
        let mut tip = tip.to_string();
        if !has_commit(&self.top, &tip) {
            let remote = format!("refs/remotes/origin/{branch}");
            let spec = format!("+refs/heads/{branch}:{remote}");
            git_within(&self.top, &["fetch", "--quiet", "origin", "--", &spec], Some(NETWORK_TIMEOUT))
                .with_context(|| format!("origin から {branch} を取ってこられない"))?;
            // 聞いたあとに進んでいることもあるので、取ってきたものの先端にする
            tip = commit(&remote)?;
        }
        Ok(Tip { branch: branch.to_string(), commit: tip, from: TipFrom::Origin })
    }

    /// `commit` の中の `path`(根からの相対)のファイルの中身。無ければ None。ファイルでないもの(リンクなど)なら断る
    pub fn file_at(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let entry = git(&self.top, &["ls-tree", "--full-tree", commit, "--", path])?;
        // <mode> <type> <id>\t<path>
        let mut words = entry.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            // 途中のフォルダがリンクなどのときも、何も出ない。無いものとして扱わずに断る
            (None, ..) => match path.rsplit_once('/') {
                Some((dir, _)) => {
                    let parent = git(&self.top, &["ls-tree", "--full-tree", commit, "--", dir])?;
                    match parent.split_whitespace().nth(1) {
                        None | Some("tree") => Ok(None),
                        _ => bail!("{dir} がフォルダでない(リンクは読まない)"),
                    }
                }
                None => Ok(None),
            },
            (Some("100644" | "100755"), Some("blob"), Some(id)) => {
                Ok(Some(git_bytes(&self.top, &["cat-file", "blob", id])?))
            }
            _ => bail!("ふつうのファイルでない(リンクやフォルダは読まない)"),
        }
    }

    /// 枠を用意して、新しいブランチ `branch` を `start` から切る。`used` は開いているタスクが使っている枠
    /// (使わない)。使い回せる枠が無ければ、新しい枠を足す。返すのは枠の場所
    pub fn prepare_slot(&self, root: &Path, used: &BTreeSet<PathBuf>, branch: &str, start: &str) -> Result<PathBuf> {
        if git(&self.top, &["check-ref-format", "--branch", branch]).is_err() || branch.starts_with('-') {
            bail!("ブランチの名前に使えない: {branch}");
        }
        if git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
            bail!("ブランチ {branch} はもうある");
        }
        let dir = self.slots_dir(root)?;
        // 今ある枠をすべて見る(人が途中の枠を消していても、そのあとの枠を使い回せるように)
        let mut taken = BTreeSet::new();
        for e in std::fs::read_dir(&dir)? {
            let name = e?.file_name();
            if let Some(n) = name.to_str().and_then(|n| n.strip_prefix("slot-")).and_then(|n| n.parse::<u32>().ok()) {
                taken.insert(n);
            }
        }
        for &n in &taken {
            let slot = dir.join(format!("slot-{n}"));
            if used.contains(&slot) || !self.reusable(&slot) {
                continue;
            }
            // 使い回す:今の中身のまま(無視しているファイルは残る)、新しいブランチに切り替える。切り替えで
            // 無視しているファイルを上書きすることになるなら断らせ、その枠は使わない(人の設定のファイルなどを
            // 黙って消さないように)
            if git_within(
                &slot,
                &["switch", "--quiet", "--no-overwrite-ignore", "--no-track", "-c", branch, start],
                Some(CHECKOUT_TIMEOUT),
            )
            .is_ok()
            {
                return Ok(slot);
            }
        }
        // 開いているタスクの枠は、フォルダが消えていても番号を使わない(同じ所に別のタスクを作らないように)
        let n = (1..).find(|n| !taken.contains(n) && !used.contains(&dir.join(format!("slot-{n}")))).unwrap();
        let slot = dir.join(format!("slot-{n}"));
        let s = slot.to_str().context("枠の場所が UTF-8 でない")?;
        // 人が手で消した枠が git に登録されたまま残っていると足せないので、先に掃除する
        let _ = git(&self.top, &["worktree", "prune"]);
        git_within(
            &self.top,
            &["worktree", "add", "--quiet", "--no-track", "-b", branch, s, start],
            Some(CHECKOUT_TIMEOUT),
        )?;
        Ok(slot)
    }

    /// 使い回せる枠か:このリポジトリの worktree で、変更(追跡しているファイルと、無視していない新しいファイル)が
    /// 無く、操作の途中(rebase・merge など)でもない
    fn reusable(&self, slot: &Path) -> bool {
        let mine = git(slot, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .ok()
            .and_then(|c| std::fs::canonicalize(c).ok())
            .is_some_and(|c| c == self.common);
        // 枠の中に、さらに git のリポジトリを置いていない(worktree の頭が枠そのもの)
        let top = git(slot, &["rev-parse", "--show-toplevel"])
            .ok()
            .and_then(|t| std::fs::canonicalize(t).ok())
            .zip(std::fs::canonicalize(slot).ok())
            .is_some_and(|(t, s)| t == s);
        let clean = git(slot, &["status", "--porcelain", "--untracked-files=all"]).is_ok_and(|s| s.is_empty());
        let busy = !in_progress(slot).is_empty();
        mine && top && clean && !busy
    }
}

/// GitHub の PR の様子
#[derive(Debug, Clone, PartialEq)]
pub struct GhPr {
    pub url: String,
    pub state: crate::task::PrState,
    pub head: Option<String>,
}

/// GitHub の PR `pr`(番号か URL)の様子を `gh` で聞く。`dir` はリポジトリの中(番号から PR を引くのに使う)。
/// `gh` は `GARENNE_GH`、無ければ `PATH` の `gh` を使う
pub fn gh_pr(dir: &Path, pr: &str) -> Result<GhPr> {
    use crate::task::PrState;
    if pr.is_empty() || pr.starts_with('-') || pr.chars().any(char::is_whitespace) {
        // URL なら、ログインの情報が空白で切れて入っていることもあるので、書かれたものを出さない
        if pr.contains("://") {
            bail!("PR の URL に、空白などの使えない文字が入っている");
        }
        bail!("PR の番号か URL でない: {pr:?}");
    }
    let bin = std::env::var_os("GARENNE_GH").unwrap_or_else(|| "gh".into());
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir)
        .args(["pr", "view", pr, "--json", "url,state,headRefOid"])
        // 対話で聞かない(本体は端末を持たないので、聞かれると止まる)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = run(cmd, &format!("gh pr view {pr}"), Some(NETWORK_TIMEOUT))?;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct View {
        url: String,
        state: String,
        #[serde(default)]
        head_ref_oid: Option<String>,
    }
    let v: View = serde_json::from_str(&out).with_context(|| format!("gh の答えが読めない: {out}"))?;
    let state = match v.state.as_str() {
        "OPEN" => PrState::Open,
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        s => bail!("gh が知らない PR の状態を返した: {s}"),
    };
    Ok(GhPr { url: v.url, state, head: v.head_ref_oid.filter(|h| !h.is_empty()) })
}

/// PR の URL(`https://<host>/<owner>/<repo>/pull/<番号>`)が、`top` の origin と同じリポジトリのものかを
/// 確かめる(よそのリポジトリのマージされた PR を結び付けて、作業が届いたとみなさないように)
pub fn check_same_repo(top: &Path, pr_url: &str) -> Result<()> {
    let origin = git(top, &["remote", "get-url", "origin"]).context("origin が無いので、PR を結び付けられない")?;
    let pr = pr_url.trim_end_matches('/');
    let pr = pr.rsplit_once("/pull/").map(|(a, _)| a).with_context(|| format!("PR の URL でない: {pr_url}"))?;
    let (a, b) = (owner_repo(pr), owner_repo(&origin));
    if a.is_none() || a != b {
        bail!("{pr_url} は、このタスクのリポジトリ(origin は {})の PR でない", without_login(&origin));
    }
    Ok(())
}

/// 文の中の URL から、ログインの情報(`https://名前:トークン@…` の `@` まで)を抜く。エラーや記録に出さないように。
/// トークンには `/` や引用符がそのまま入っていることもあるので、見分けずに、空白までのいちばん後ろの `@` まで抜く
/// (道の中の `@` で抜きすぎても、エラーの文なので困らない)
pub(crate) fn without_login(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let url = &tail[..tail.find(char::is_whitespace).unwrap_or(tail.len())];
        rest = url.rfind('@').map_or(tail, |at| &tail[at + 1..]);
    }
    out + rest
}

/// URL の最後の2つ(`owner/repo`)を、小文字で取り出す
fn owner_repo(url: &str) -> Option<(String, String)> {
    let path = url.trim_end_matches('/').trim_end_matches(".git");
    let path = path.rsplit_once(':').map(|(a, b)| if a.contains("//") { path } else { b }).unwrap_or(path);
    let mut parts = path.rsplit('/');
    let repo = parts.next().filter(|s| !s.is_empty())?.to_lowercase();
    let owner = parts.next().filter(|s| !s.is_empty())?.to_lowercase();
    Some((owner, repo))
}

/// 片付けの前に確かめる、枠に残った変更
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Leftovers {
    /// 変更のあるファイル(`git status --porcelain` の行)と、途中の操作(rebase など)。多ければ頭の分だけ
    pub dirty: Vec<String>,
    /// どこにも届いていない commit(`<短い SHA> <題>`。多ければ頭の分だけ)
    pub unpushed: Vec<String>,
    /// この様子の印(捨ててよいと答えたあとに様子が変われば、答えは効かない)
    pub digest: String,
}

impl Leftovers {
    pub fn is_empty(&self) -> bool {
        self.dirty.is_empty() && self.unpushed.is_empty()
    }
}

/// 途中の操作の印(rebase・merge など)
const IN_PROGRESS: [&str; 6] =
    ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"];

pub(crate) fn in_progress(slot: &Path) -> Vec<&'static str> {
    IN_PROGRESS
        .iter()
        .copied()
        .filter(|f| {
            git(slot, &["rev-parse", "--path-format=absolute", "--git-path", f]).is_ok_and(|p| Path::new(&p).exists())
        })
        .collect()
}

/// origin を取り直した結果
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Synced {
    /// origin を取ってこられた(origin のブランチを、届いた先に数えてよい)。origin が無ければ true
    pub remotes: bool,
    /// 手元に無く、取ってこられなかった、マージされた PR の番号
    pub missing: Vec<u64>,
}

/// origin を取ってきて、消えたブランチの参照を落とす。マージされた PR の head(`merged` の (番号, head))が
/// 手元に無ければ、`refs/pull/<番号>/head` を取ってくる
pub fn sync_origin(dir: &Path, merged: &[(u64, String)]) -> Synced {
    if git(dir, &["remote", "get-url", "origin"]).is_err() {
        return Synced { remotes: true, missing: Vec::new() };
    }
    let remotes = git_within(dir, &["fetch", "--quiet", "--prune", "origin"], Some(NETWORK_TIMEOUT)).is_ok();
    let mut missing = Vec::new();
    for (n, head) in merged {
        if !has_commit(dir, head) {
            let r = format!("refs/pull/{n}/head");
            let _ = git_within(dir, &["fetch", "--quiet", "origin", &r], Some(NETWORK_TIMEOUT));
            if !has_commit(dir, head) {
                missing.push(*n);
            }
        }
    }
    Synced { remotes, missing }
}

fn has_commit(dir: &Path, r: &str) -> bool {
    git(dir, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).is_ok()
}

/// 枠に残った変更を調べる。`worktree` なら `dir` は枠で、変更のあるファイルと今の HEAD も見る(枠が消えて
/// いれば、`dir` は元のチェックアウトで、タスクのブランチ `branch` の先だけを見る)。commit は、分けた元
/// (`start`)・origin のブランチ(`remotes` のときだけ)・マージされた PR の head(`merged`)のどれかに入って
/// いれば届いているとみなす(squash でマージされてリモートの枝が消えても、PR の head に入っていれば失わない)
pub fn leftovers(
    dir: &Path,
    worktree: bool,
    branch: &str,
    start: &str,
    merged: &[&str],
    remotes: bool,
) -> Result<Leftovers> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut dirty = Vec::new();
    let mut tips = Vec::new();
    if worktree {
        dirty = git(dir, &["status", "--porcelain", "--untracked-files=all"])?.lines().map(str::to_string).collect();
        dirty.extend(in_progress(dir).into_iter().map(|f| format!("(操作の途中: {f})")));
        tips.push(git(dir, &["rev-parse", "--verify", "HEAD"])?);
        // 中身も印に入れる(捨ててよいと答えたあとに、同じファイルへ書き足したものまで捨てないように)
        // 人の設定の外の diff や textconv を通さず、中身そのものの差分にする
        h.update(git_bytes(
            dir,
            &["diff", "HEAD", "--binary", "--no-ext-diff", "--no-textconv", "--no-color", "--ignore-submodules=none"],
        )?);
        use std::os::unix::ffi::OsStrExt;
        let others = git_bytes(dir, &["ls-files", "--others", "--exclude-standard", "-z"])?;
        for f in others.split(|&b| b == 0).filter(|f| !f.is_empty()) {
            h.update(f);
            let f = f.strip_suffix(b"/").unwrap_or(f);
            hash_tree(&dir.join(std::ffi::OsStr::from_bytes(f)), &mut h)?;
        }
    }
    if let Ok(b) = git(dir, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]) {
        tips.push(b);
    }
    let mut all = Vec::new();
    if !tips.is_empty() {
        let mut args: Vec<String> = vec!["log".into(), "--format=%h %s".into()];
        args.extend(tips.iter().cloned());
        args.push("--not".into());
        if remotes {
            args.push("--remotes=origin".into());
        }
        // 消えた元・手元に無い head は外す(在る分だけで見る)
        for r in std::iter::once(start).chain(merged.iter().copied()) {
            if has_commit(dir, r) {
                args.push(r.to_string());
            }
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        all = git(dir, &a)?.lines().map(str::to_string).collect();
    }
    for part in tips.iter().chain(dirty.iter()).chain(all.iter()) {
        h.update(part.as_bytes());
        h.update(b"\n");
    }
    let digest = h.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    // 出すのは頭の分だけ(知らせの本文が長くなりすぎないように。印は全部で作ってある)
    let cap = |mut v: Vec<String>| {
        if v.len() > 20 {
            let more = v.len() - 20;
            v.truncate(20);
            v.push(format!("(ほか {more} 個)"));
        }
        v
    };
    Ok(Leftovers { dirty: cap(dirty), unpushed: cap(all), digest })
}

/// `p` の中身を印に入れる。フォルダ(追跡していない入れ子のリポジトリなど)は、中をたどって、名前と中身を入れる。
/// 読めないものがあれば失敗にする(中身の分からないまま、捨ててよいの答えを効かせないように)
fn hash_tree(p: &Path, h: &mut sha2::Sha256) -> Result<()> {
    use sha2::Digest;
    let unreadable = |e: std::io::Error| anyhow::anyhow!("{} を読めない: {e}", p.display());
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => {
            h.update(b"l");
            h.update(std::fs::read_link(p).map_err(unreadable)?.into_os_string().into_encoded_bytes());
        }
        Ok(m) if m.is_dir() => {
            h.update(b"d");
            let mut names = Vec::new();
            for e in std::fs::read_dir(p).map_err(unreadable)? {
                names.push(e.map_err(unreadable)?.file_name());
            }
            names.sort();
            for n in names {
                h.update(n.as_encoded_bytes());
                h.update(b"/");
                hash_tree(&p.join(&n), h)?;
            }
        }
        Ok(_) => {
            h.update(b"f");
            h.update(std::fs::read(p).map_err(unreadable)?);
        }
        // 調べるあいだに消えた
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => h.update(b"-"),
        Err(e) => return Err(unreadable(e)),
    }
    h.update(b"\0");
    Ok(())
}

/// 枠にまだ手が付いていないか:変更が無く、HEAD に分けた元(`start`)に無い commit が無いか(分けた元が
/// あとで進んでいても、手を付けていなければ true)。枠が無ければ true、調べられなければ false
pub fn untouched(slot: &Path, start: &str) -> bool {
    if !slot.is_dir() {
        return true;
    }
    let clean = git(slot, &["status", "--porcelain", "--untracked-files=all"]).is_ok_and(|s| s.is_empty());
    let ahead = git(slot, &["rev-list", "--count", &format!("{start}..HEAD")]).ok();
    clean && ahead.as_deref() == Some("0")
}

/// 枠が消えたタスクのブランチを、元のチェックアウト `top` から消す
pub fn drop_branch(top: &Path, branch: &str) -> Result<()> {
    let _ = git(top, &["worktree", "prune"]);
    if git(top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
        git(top, &["branch", "--quiet", "-D", "--", branch])?;
    }
    Ok(())
}

/// 枠を空ける:残った変更を捨て(`discard` のときだけ。無視しているファイルは残す)、次のタスクが使い回せる
/// (変更の無い)形になっているかを確かめてから、ブランチから外して、タスクのブランチ `branch` を消す
pub fn free_slot(slot: &Path, branch: &str, discard: bool) -> Result<()> {
    if discard {
        for f in in_progress(slot) {
            let abort: &[&str] = match f {
                "rebase-merge" | "rebase-apply" => &["rebase", "--abort"],
                "MERGE_HEAD" => &["merge", "--abort"],
                "CHERRY_PICK_HEAD" => &["cherry-pick", "--abort"],
                "REVERT_HEAD" => &["revert", "--abort"],
                _ => &["bisect", "reset"],
            };
            let _ = git(slot, abort);
        }
        git_within(slot, &["reset", "--hard", "--quiet"], Some(CHECKOUT_TIMEOUT))?;
        // -x を付けない(無視しているファイル、つまり依存とビルドの結果は残す)。-f を2つ付けて、追跡していない
        // 入れ子のリポジトリも消す
        git(slot, &["clean", "-f", "-f", "-d", "--quiet"])?;
    }
    // ブランチを消す前に、変更が無いことを確かめる(ブランチだけ消して断り、片付けを頼み直しても進めない形に
    // しないように)
    let left = git(slot, &["status", "--porcelain", "--untracked-files=all"])?;
    if !left.is_empty() || !in_progress(slot).is_empty() {
        bail!("{} に変更が残っているので空けない:\n{left}", slot.display());
    }
    git(slot, &["switch", "--quiet", "--detach"])?;
    if git(slot, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
        git(slot, &["branch", "--quiet", "-D", "--", branch])?;
    }
    trim_target(slot);
    Ok(())
}

/// 枠の cargo の置き場から、もう要らない途中のファイル(`deps` の `.o`)だけを消し、減った量を返す。macOS の既定では、組み立てる
/// たびに名前を変えて残り続ける。デバッガが行を引くのに使うだけなので、消しても組み立て直しは起きない(依存や incremental を
/// 消すと、次の組み立てが遅くなり、書き込みも増える)。組み立てているあいだは、何もしない
pub fn trim_target(slot: &Path) -> u64 {
    let target = slot.join("target");
    if !target.join("CACHEDIR.TAG").is_file() || std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_symlink()) {
        return 0;
    }
    let mut sum = 0;
    for p in std::fs::read_dir(&target).into_iter().flatten().flatten().map(|e| e.path()) {
        // cargo は、組み立てるあいだ、`.cargo-lock`(新しい版は `.cargo-build-lock` なども)に鍵を掛ける。1つでも取れなければ、触らない
        let names = std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path());
        let is_lock = |f: &PathBuf| {
            f.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".cargo") && n.ends_with("lock"))
        };
        let locks: Vec<_> = names.filter(is_lock).collect();
        let held: Vec<_> =
            locks.iter().filter_map(|l| std::fs::File::open(l).ok().filter(|f| f.try_lock().is_ok())).collect();
        // 閉じるだけだと、ちょうど立てている途中の子が、鍵を持ったままになることがある
        let unlock = |held: Vec<std::fs::File>| held.iter().for_each(|f| _ = f.unlock());
        if locks.is_empty() || held.len() != locks.len() {
            unlock(held);
            continue;
        }
        for f in std::fs::read_dir(p.join("deps")).into_iter().flatten().flatten().map(|e| e.path()) {
            // incremental と同じ実体のもの(リンクが2つ以上)は、消しても空かないので数えない
            let size = std::fs::symlink_metadata(&f).ok().filter(|m| m.is_file()).map(|m| {
                use std::os::unix::fs::MetadataExt;
                if m.nlink() > 1 { 0 } else { m.blocks() * 512 }
            });
            if f.extension().is_some_and(|e| e == "o") && std::fs::remove_file(&f).is_ok() {
                sum += size.unwrap_or(0);
            }
        }
        unlock(held);
    }
    sum
}

/// 枠の置き場所の頭(`GARENNE_WORKTREES`、無ければ `$HOME/garenne`)
pub fn root() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("GARENNE_WORKTREES").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).context("HOME が分からない")?;
    Ok(home.join("garenne"))
}

/// git の remote の URL から、持ち主(`owner/repo` の owner)を取り出す
fn owner_of(url: &str) -> Option<String> {
    let path = url.trim_end_matches('/').trim_end_matches(".git");
    // https://host/owner/repo、ssh://git@host/owner/repo、git@host:owner/repo。URL なら、ホストまで(ログインの情報も
    // 入っている)を外す
    let path = match path.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => path.rsplit_once(':').map_or(path, |(_, b)| b),
    };
    let mut parts = path.rsplit('/');
    let _repo = parts.next()?;
    let owner = parts.next()?;
    let s = slug(owner);
    (!s.is_empty()).then_some(s)
}

/// ブランチの名前に使う形(英小文字・数字・- だけ。続く - は1つにまとめ、40 文字まで)
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_comes_from_the_remote_url() {
        assert_eq!(owner_of("https://github.com/shiroinock/garenne.git").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("git@github.com:shiroinock/garenne.git").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("ssh://git@github.com/Shiroinock/garenne").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("garenne"), None);
    }

    #[test]
    fn pr_urls_are_matched_to_the_origin() {
        assert_eq!(
            owner_repo("https://github.com/O/R/pull/3".rsplit_once("/pull/").unwrap().0),
            owner_repo("git@github.com:o/r.git")
        );
        assert_ne!(owner_repo("https://github.com/x/r"), owner_repo("https://github.com/o/r.git"));
        assert_eq!(owner_repo("r"), None);
        // ログインの情報は、エラーに出す前に抜く
        for (url, want) in [
            ("https://me:gh@p_x@github.com/o/r.git", "https://github.com/o/r.git"),
            ("https://tok@github.com", "https://github.com"),
            ("'ssh://git@h/o' https://h/a", "'ssh://h/o' https://h/a"),
            ("git@github.com:o/r.git", "git@github.com:o/r.git"),
            ("https://me:ab/c?d#e@h/o/r は", "https://h/o/r は"),
            ("https://h:8080/a", "https://h:8080/a"),
            ("https://me:p@ss/wd@h/o/r", "https://h/o/r"),
            ("https://me:12/ab@h/o/r https://to/ken@h/o", "https://h/o/r https://h/o"),
            ("https://me:p'w\"x@h/o/r が無い", "https://h/o/r が無い"),
        ] {
            assert_eq!(without_login(url), want);
        }
        for (url, want) in [
            ("https://me:tok@h/Own/r.git", Some("own")),
            ("ssh://git@h:22/own/r", Some("own")),
            ("git@h:own/r.git", Some("own")),
            ("https://tok@gist.github.com/abc.git", None),
        ] {
            assert_eq!(owner_of(url).as_deref(), want, "{url}");
        }
        for pr in ["https://me:tok@h/o/r/pull/5", "https://me:tok@h/o/r/pull/5 ", "https://me:a tok@h/o/r/pull/5"] {
            let e = gh_pr(Path::new("/nonexistent"), pr).unwrap_err();
            assert!(!format!("{e:#}").contains("tok"), "{e:#}");
        }
    }

    #[test]
    fn slug_keeps_ascii_words() {
        assert_eq!(slug("Fix the Task cleanup!"), "fix-the-task-cleanup");
        assert_eq!(slug("タスクの片付け"), "");
        assert_eq!(slug("片付け: cleanup 2"), "cleanup-2");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn repo(dir: &Path) -> Repo {
        let top = dir.join("proj");
        std::fs::create_dir_all(&top).unwrap();
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.name", "Tester"],
            &["config", "user.email", "t@example.com"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(&top, args).unwrap();
        }
        std::fs::write(top.join(".gitignore"), "deps/\n").unwrap();
        std::fs::write(top.join("a.txt"), "a\n").unwrap();
        git(&top, &["add", "."]).unwrap();
        git(&top, &["commit", "--quiet", "-m", "first"]).unwrap();
        Repo::find(&top).unwrap()
    }

    #[test]
    fn leftovers_count_commits_not_in_any_pr_and_free_slot_keeps_ignored_files() {
        let d = scratch("left");
        let r = repo(&d);
        let origin = d.join("origin.git");
        git(&d, &["init", "--quiet", "--bare", origin.to_str().unwrap()]).unwrap();
        git(&r.top, &["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        git(&r.top, &["push", "--quiet", "origin", "main"]).unwrap();
        let (_, start) = r.start_point(Some("main")).unwrap();
        assert_eq!(start, "origin/main");
        let root = d.join("slots");
        let b = "tester/left-aaaa";
        let s1 = r.prepare_slot(&root, &BTreeSet::new(), b, &start).unwrap();
        // 何もしていなければ、残りは無い。無視しているファイルは数えない
        std::fs::create_dir_all(s1.join("deps")).unwrap();
        std::fs::write(s1.join("deps/lib"), "built\n").unwrap();
        assert!(leftovers(&s1, true, b, &start, &[], true).unwrap().is_empty());
        // 変更と、新しいファイル
        std::fs::write(s1.join("a.txt"), "changed\n").unwrap();
        std::fs::write(s1.join("new.txt"), "n\n").unwrap();
        let l = leftovers(&s1, true, b, &start, &[], true).unwrap();
        assert_eq!(l.dirty.len(), 2, "{l:?}");
        assert!(l.unpushed.is_empty());
        // 同じファイルに書き足せば、様子の印が変わる
        std::fs::write(s1.join("new.txt"), "n\nmore\n").unwrap();
        assert_ne!(leftovers(&s1, true, b, &start, &[], true).unwrap().digest, l.digest);
        // commit すると、どこにも届いていない commit になる
        git(&s1, &["add", "."]).unwrap();
        git(&s1, &["commit", "--quiet", "-m", "work"]).unwrap();
        let l1 = leftovers(&s1, true, b, &start, &[], true).unwrap();
        assert!(l1.dirty.is_empty());
        assert_eq!(l1.unpushed.len(), 1, "{l1:?}");
        assert!(l1.unpushed[0].ends_with(" work"), "{l1:?}");
        // push すれば届いている
        git(&s1, &["push", "--quiet", "origin", b]).unwrap();
        assert!(leftovers(&s1, true, b, &start, &[], true).unwrap().is_empty());
        // squash でマージされてリモートの枝が消えた(手元にはまだ古い参照がある)。取り直すと、古い参照は数えない
        git(&origin, &["branch", "-D", b]).unwrap();
        assert!(leftovers(&s1, true, b, &start, &[], true).unwrap().is_empty());
        assert_eq!(sync_origin(&s1, &[]), Synced { remotes: true, missing: vec![] });
        let head = git(&s1, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(leftovers(&s1, true, b, &start, &[], true).unwrap().digest, l1.digest);
        assert!(leftovers(&s1, true, b, &start, &[&head], true).unwrap().is_empty());
        // 枠が消えていれば、元のチェックアウトでブランチの先だけを見る
        let top = leftovers(&r.top, false, b, &start, &[], true).unwrap();
        assert!(top.dirty.is_empty() && top.unpushed.len() == 1, "{top:?}");
        // 手元に無い head は外して見る
        let missing = "0123456789012345678901234567890123456789";
        assert_eq!(leftovers(&s1, true, b, &start, &[missing], true).unwrap().unpushed.len(), 1);
        // さらに commit すると、様子の印が変わる
        std::fs::write(s1.join("b.txt"), "b\n").unwrap();
        git(&s1, &["add", "."]).unwrap();
        git(&s1, &["commit", "--quiet", "-m", "more"]).unwrap();
        let l2 = leftovers(&s1, true, b, &start, &[&head], true).unwrap();
        assert_eq!(l2.unpushed.len(), 1, "{l2:?}");
        assert_ne!(l2.digest, l1.digest);

        // 変更を残したまま空けると、捨てなければ断る
        std::fs::write(s1.join("a.txt"), "dirty\n").unwrap();
        std::fs::write(s1.join("junk.txt"), "j\n").unwrap();
        assert!(free_slot(&s1, b, false).is_err());
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), b);
        // 追跡していない入れ子のリポジトリも捨てる
        std::fs::create_dir_all(s1.join("vendor/x")).unwrap();
        git(&s1.join("vendor/x"), &["init", "--quiet"]).unwrap();
        let before = leftovers(&s1, true, b, &start, &[&head], true).unwrap().digest;
        std::fs::write(s1.join("vendor/x/new.rs"), "work\n").unwrap();
        assert_ne!(leftovers(&s1, true, b, &start, &[&head], true).unwrap().digest, before);
        // 捨てて空ける:変更と新しいファイルは消え、無視しているファイルは残り、ブランチは消える
        free_slot(&s1, b, true).unwrap();
        assert!(!s1.join("junk.txt").exists() && !s1.join("vendor").exists());
        assert_eq!(std::fs::read_to_string(s1.join("deps/lib")).unwrap(), "built\n");
        assert!(git(&r.top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_err());
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), "");
        // 空けた枠は、次のタスクが使い回す
        let s2 = r.prepare_slot(&root, &BTreeSet::new(), "tester/next-bbbb", &start).unwrap();
        assert_eq!(s2, s1);
        assert_eq!(std::fs::read_to_string(s2.join("deps/lib")).unwrap(), "built\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_slot_is_untouched_until_it_gets_its_own_commit_or_changes() {
        let d = scratch("untouched");
        let r = repo(&d);
        let root = d.join("slots");
        let s1 = r.prepare_slot(&root, &BTreeSet::new(), "tester/u-aaaa", "main").unwrap();
        assert!(untouched(&s1, "main"));
        // 分けた元が先に進んでも、手を付けていなければ true
        std::fs::write(r.top.join("m.txt"), "m\n").unwrap();
        git(&r.top, &["add", "."]).unwrap();
        git(&r.top, &["commit", "--quiet", "-m", "main moves"]).unwrap();
        assert!(untouched(&s1, "main"));
        // 変更があれば false
        std::fs::write(s1.join("x.txt"), "x\n").unwrap();
        assert!(!untouched(&s1, "main"));
        // 自分の commit があれば false
        git(&s1, &["add", "."]).unwrap();
        git(&s1, &["commit", "--quiet", "-m", "mine"]).unwrap();
        assert!(!untouched(&s1, "main"));
        // 枠が無ければ true
        assert!(untouched(&d.join("nowhere"), "main"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 枠の target からは、要らない途中のファイルだけを消す。cargo が動いているあいだと、cargo の置き場でないものには触らない
    #[test]
    fn only_leftover_objects_are_trimmed_and_never_during_a_build() {
        let dir = std::env::temp_dir().join(format!("garenne-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |p: &str| dir.join("target").join(p);
        std::fs::create_dir_all(at("debug/deps")).unwrap();
        std::fs::create_dir_all(at("debug/incremental/a")).unwrap();
        std::fs::write(at("debug/.cargo-lock"), "").unwrap();
        let lock = std::fs::File::create(at("debug/.cargo-build-lock")).unwrap();
        for f in ["debug/deps/a.1.o", "debug/deps/liba.rlib", "debug/incremental/a/x.o"] {
            std::fs::write(at(f), vec![1; 50_000]).unwrap();
        }
        assert_eq!(trim_target(&dir), 0);
        std::fs::write(at("CACHEDIR.TAG"), "x").unwrap();
        lock.lock().unwrap();
        assert_eq!(trim_target(&dir), 0);
        assert!(at("debug/deps/a.1.o").exists());
        lock.unlock().unwrap();
        assert!(trim_target(&dir) >= 50_000);
        assert!(!at("debug/deps/a.1.o").exists());
        assert!(at("debug/deps/liba.rlib").exists() && at("debug/incremental/a/x.o").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn slots_are_reused_with_their_ignored_files() {
        let d = scratch("reuse");
        let r = repo(&d);
        assert_eq!(r.name, "proj");
        // worktree の中からでも、元のチェックアウトが分かる
        let root = d.join("slots");
        let (base, start) = r.start_point(None).unwrap();
        assert_eq!((base.as_str(), start.as_str()), ("main", "main"));
        assert_eq!(r.branch_owner().as_deref(), Some("tester"));

        let s1 = r.prepare_slot(&root, &BTreeSet::new(), "tester/one-aaaa", &start).unwrap();
        assert_eq!(s1, root.join("proj/slot-1"));
        assert_eq!(Repo::find(&s1).unwrap(), r);
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), "tester/one-aaaa");
        // 依存(無視しているファイル)を置く
        std::fs::create_dir_all(s1.join("deps")).unwrap();
        std::fs::write(s1.join("deps/lib"), "built\n").unwrap();

        // 使っている枠は使わず、新しい枠を足す
        let used: BTreeSet<PathBuf> = [s1.clone()].into();
        let s2 = r.prepare_slot(&root, &used, "tester/two-bbbb", &start).unwrap();
        assert_eq!(s2, root.join("proj/slot-2"));

        // 空いた枠は、依存を残したまま使い回す
        let s = r.prepare_slot(&root, &[s2.clone()].into(), "tester/three-cccc", &start).unwrap();
        assert_eq!(s, s1);
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), "tester/three-cccc");
        assert_eq!(std::fs::read_to_string(s1.join("deps/lib")).unwrap(), "built\n");

        // 変更の残る枠(無視していない新しいファイル)は使い回さない
        std::fs::write(s1.join("new.txt"), "x\n").unwrap();
        let s3 = r.prepare_slot(&root, &[s2.clone()].into(), "tester/four-dddd", &start).unwrap();
        assert_eq!(s3, root.join("proj/slot-3"));

        // 同じブランチは作り直さない
        let err = r.prepare_slot(&root, &BTreeSet::new(), "tester/four-dddd", &start).unwrap_err();
        assert!(err.to_string().contains("もうある"), "{err:#}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn start_point_uses_the_origin_default_and_refuses_refspecs() {
        let d = scratch("origin");
        let origin = repo(&d.join("o"));
        let work = d.join("work");
        git(&d, &["clone", "--quiet", origin.top.to_str().unwrap(), work.to_str().unwrap()]).unwrap();
        for args in [
            &["config", "user.name", "Tester"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(&work, args).unwrap();
        }
        // 手元に origin/HEAD が無く、作業中のブランチに公開していないコミットがある
        git(&work, &["remote", "set-head", "origin", "-d"]).unwrap();
        git(&work, &["switch", "--quiet", "-c", "feature"]).unwrap();
        git(&work, &["commit", "--quiet", "--allow-empty", "-m", "wip"]).unwrap();
        let r = Repo::find(&work).unwrap();
        assert_eq!(r.start_point(None).unwrap(), ("main".to_string(), "origin/main".to_string()));
        // refspec の形は、fetch に渡す前に断る(手元のブランチを作ったり書き換えたりしない)
        for bad in ["main:refs/heads/evil", "+main:refs/heads/feature", "-x", "ma*in"] {
            assert!(r.start_point(Some(bad)).is_err(), "{bad}");
        }
        assert!(git(&work, &["rev-parse", "--verify", "--quiet", "refs/heads/evil"]).is_err());
        assert_eq!(git(&work, &["log", "-1", "--format=%s", "feature"]).unwrap(), "wip");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn removed_slots_are_rebuilt_and_later_slots_still_reused() {
        let d = scratch("removed");
        let r = repo(&d);
        let root = d.join("slots");
        let s1 = r.prepare_slot(&root, &BTreeSet::new(), "tester/a-1", "main").unwrap();
        let s2 = r.prepare_slot(&root, &[s1.clone()].into(), "tester/b-2", "main").unwrap();
        // 人が slot-1 を消しても、そのあとの slot-2 は使い回す
        std::fs::remove_dir_all(&s1).unwrap();
        assert_eq!(r.prepare_slot(&root, &BTreeSet::new(), "tester/c-3", "main").unwrap(), s2);
        // 空きが無ければ、消された slot-1 を作り直す(git に登録が残っていても)
        assert_eq!(r.prepare_slot(&root, &[s2.clone()].into(), "tester/d-4", "main").unwrap(), s1);
        // 開いているタスクの枠が消されていても、その番号には作らない
        std::fs::remove_dir_all(&s1).unwrap();
        let s3 = r.prepare_slot(&root, &[s1.clone(), s2.clone()].into(), "tester/e-5", "main").unwrap();
        assert_eq!(s3, root.join("proj/slot-3"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn slots_whose_ignored_files_would_be_overwritten_are_skipped() {
        let d = scratch("ignored");
        let r = repo(&d);
        // other では、main で無視している config.local を追跡している
        std::fs::write(r.top.join("config.local"), "tracked\n").unwrap();
        git(&r.top, &["switch", "--quiet", "-c", "other"]).unwrap();
        std::fs::write(r.top.join(".gitignore"), "deps/\n").unwrap();
        git(&r.top, &["add", "."]).unwrap();
        git(&r.top, &["commit", "--quiet", "-m", "track config"]).unwrap();
        git(&r.top, &["switch", "--quiet", "main"]).unwrap();
        let root = d.join("slots");
        let s1 = r.prepare_slot(&root, &BTreeSet::new(), "tester/a-1", "main").unwrap();
        std::fs::write(s1.join(".gitignore"), "deps/\nconfig.local\n").unwrap();
        git(&s1, &["commit", "--quiet", "-am", "ignore config"]).unwrap();
        std::fs::write(s1.join("config.local"), "MINE\n").unwrap();
        // slot-1 で other に切り替えると config.local を上書きするので、slot-1 は使わない
        let s = r.prepare_slot(&root, &BTreeSet::new(), "tester/b-2", "other").unwrap();
        assert_eq!(s, root.join("proj/slot-2"));
        assert_eq!(std::fs::read_to_string(s1.join("config.local")).unwrap(), "MINE\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_child_that_keeps_the_pipes_does_not_hold_the_answer() {
        // git が、管を受け継いだ子(ssh の ControlMaster のようなもの)を残して終わる
        let d = scratch("pipes");
        let fake = d.join("fake-git");
        std::fs::write(&fake, "#!/bin/sh\n(sleep 60) &\necho done\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // ほかの試しと並ぶので、GARENNE_GIT を変えずに直に呼ぶ。書いた直後のスクリプトは、ほかの試しの fork が
        // 書き込みの口を持っているあいだ起こせない(Text file busy)ので、起こせなければ少し待ってやり直す
        let mut tries = 0;
        // 通るときは期限いっぱいまで必ず待つので、期限は短くする。混んでいて、そのあいだに偽の git が終わらないか
        // 出力を読めなければ、期限を延ばして1度だけやり直す
        let mut limit = std::time::Duration::from_secs(4);
        let long = std::time::Duration::from_secs(20);
        let (got, took) = loop {
            let t = std::time::Instant::now();
            let got = run_git(fake.as_os_str(), &d, &["fetch"], Some(limit));
            match got {
                Err(e) if tries < 5 && e.to_string().contains("動かせない") => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(e) if limit < long && e.to_string().contains("終わらなかった") => limit = long,
                Ok(o) if limit < long && o.is_empty() => limit = long,
                got => break (got, t.elapsed()),
            }
        };
        assert_eq!(got.map_err(|e| format!("{e:#}")).unwrap(), "done");
        // 子は 60 秒残る。混んでいると偽の git が立つのにも時間がかかるので、余裕を持って比べる
        assert!(took < std::time::Duration::from_secs(40), "{took:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_same_named_repo_gets_its_own_folder() {
        let d = scratch("names");
        let a = repo(&d.join("a"));
        let b = repo(&d.join("b"));
        let root = d.join("slots");
        assert_eq!(a.slots_dir(&root).unwrap(), root.join("proj"));
        assert_eq!(b.slots_dir(&root).unwrap(), root.join("proj-2"));
        assert_eq!(a.slots_dir(&root).unwrap(), root.join("proj"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
