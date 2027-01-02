//! エージェントを立てる前の、認証の種類の確かめ(設計の文書(非公開)の「6. エージェントの持ち込み」)。
//!
//! 環境変数を外しても、設定ファイルから API キーが使われることがある。立ててから確かめると、最初のプロンプトで
//! もう要求が出ているので、子に渡すのと同じ環境(garenne の印は除く)と作業フォルダで、立てる前に公式の CLI に聞く。サブスクリプションだと
//! 分からなければ(時間切れ・読めない答えも)、立てない。
//!
//! トークンには触らない。CLI の答えにはメールアドレスや伏せ字のキーも入るので、種類の項目だけを読み、答えそのものは
//! エラーにも記録にも出さない。JSON を読めなかったときのエラーも、値を含みうるので出さない。
//!
//! CLI の答えだけでは分からないもの(Claude Code 2.1.358・Codex 0.172.0 で確かめた):
//! - `claude auth status` は、プロジェクトの設定の `env` にある API キーなどを答えに出さない。公式の文書では、フォルダを
//!   信頼したあとは `env` の大半が効く。立てたあとに本当にそのキーが使われるかは確かめられていないが、使われるものと
//!   みなし、設定の変数名だけを見て断る([`project_vars`])。
//! - `codex login status` は、`model_provider` を差し替えても ChatGPT のログインと答える。確かめるときも立てるときも、
//!   引数で openai に固定する([`crate::session::CODEX_PROVIDER`])。端末の管理設定は `-c` に勝つことがあり、そこで
//!   決めたプロバイダーまでは分からない。
//!
//! 見るのは資格情報の種類だけ。接続先だけを替える設定(`ANTHROPIC_BASE_URL`・Codex の `openai_base_url`)は、ログインの
//! 資格情報のまま、プロキシなどを通すために人が決めたものなので、外しも断りもしない。

use crate::session::{Agent, CLAUDE_AUTH_VARS, CODEX_PROVIDER};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 認証の種類
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    Subscription,
    /// サブスクリプションでないもの。`fix` は次にすること
    Other {
        kind: String,
        fix: String,
    },
    LoggedOut,
    /// 確かめられなかった
    Unknown(String),
}

impl Auth {
    fn other(kind: &str, fix: impl Into<String>) -> Self {
        Auth::Other { kind: kind.into(), fix: fix.into() }
    }

    /// サブスクリプションでなければ、立てない理由と、次にすること
    pub fn refusal(&self, agent: Agent) -> Option<String> {
        let name = agent.name();
        let login = login_command(agent);
        Some(match self {
            Auth::Subscription => return None,
            Auth::Other { kind, fix } => {
                format!("{name} の認証がサブスクリプションでない(種類: {kind})。{fix}")
            }
            Auth::LoggedOut => format!("{name} にログインしていない。`{login}` でログインする"),
            Auth::Unknown(why) => format!(
                "{name} の認証の種類を確かめられない({why})。同じフォルダで `garenne auth check {name}` を流して確かめ、必要なら `{login}` でログインし直す"
            ),
        })
    }
}

fn login_command(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "claude auth login",
        Agent::Codex => "codex login",
    }
}

/// 確かめの全部(git と CLI)にかけてよい長さ。画面が `garenne start` を待つ 10 秒より短くする
fn time_limit() -> Duration {
    let ms = std::env::var("GARENNE_AUTH_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(8000);
    Duration::from_millis(ms)
}

/// `agent` を `env` と `cwd` で立てたときの認証の種類。`env` は、認証の変数を外したあとの、子に渡すもの
pub fn check(agent: Agent, env: &BTreeMap<String, String>, cwd: &Path) -> Auth {
    check_within(agent, env, cwd, Limit::new(time_limit()))
}

fn check_within(agent: Agent, env: &BTreeMap<String, String>, cwd: &Path, limit: Limit) -> Auth {
    let args: &[&str] = match agent {
        Agent::Claude => {
            match project_vars(cwd, env, limit) {
                Ok(None) => {}
                Ok(Some((file, vars))) => {
                    let vars = vars.join("・");
                    return Auth::other(
                        "プロジェクトの設定の env",
                        format!(
                            "{} の env から {vars} を外す(値は読まないので、空や \"0\" でも、名前があれば立てない)",
                            file.display()
                        ),
                    );
                }
                Err(why) => return Auth::Unknown(why),
            }
            &["auth", "status"]
        }
        Agent::Codex => &["-c", CODEX_PROVIDER, "login", "status"],
    };
    let command = &crate::adapter::Adapter::of(agent).command;
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]).args(args).env_clear().envs(env).current_dir(cwd);
    match ask(cmd, limit) {
        Ok(a) => match agent {
            Agent::Claude => claude_answer(&a),
            Agent::Codex => codex_answer(&a),
        },
        Err(why) => Auth::Unknown(why),
    }
}

/// 期限と、そこまでの長さ(断る文に出す)
#[derive(Clone, Copy)]
pub(crate) struct Limit {
    until: Instant,
    len: Duration,
    /// 答えとして取っておく長さ
    max: u64,
}

impl Limit {
    pub(crate) fn new(len: Duration) -> Self {
        Limit { until: Instant::now() + len, len, max: MAX_ANSWER }
    }

    /// 長い答えを取るもの
    pub(crate) fn long(self, max: u64) -> Self {
        Limit { max, ..self }
    }
}

pub(crate) struct Answer {
    pub(crate) ok: bool,
    /// 終了コード(シグナルで終わったら無い)
    pub(crate) code: Option<i32>,
    pub(crate) out: Vec<u8>,
    pub(crate) err: Vec<u8>,
}

/// 答えとして取っておく長さの上限。残りは読み捨てる(読むのをやめると、書いている側が SIGPIPE で落ちる)
const MAX_ANSWER: u64 = 64 << 10;

/// コマンドを流して答えを受け取る。時間切れなら、子ごと止める
pub(crate) fn ask(cmd: Command, limit: Limit) -> Result<Answer, String> {
    ask_from(cmd, Stdio::null(), limit)
}

/// 同じく。`input` を標準入力に渡す(パイプだと、読まずに終わるコマンドで詰まるので、`dir` に作ってすぐ名前を消したファイルで渡す)
pub(crate) fn ask_with(cmd: Command, input: &[u8], dir: &Path, limit: Limit) -> Result<Answer, String> {
    use std::io::{Seek, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let file = || -> std::io::Result<std::fs::File> {
        let path = dir.join(format!("ask-{}.in", crate::session::random_base36(8).map_err(std::io::Error::other)?));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&path)?;
        let _ = crate::discard::file(&path);
        f.write_all(input)?;
        f.rewind()?;
        Ok(f)
    };
    ask_from(cmd, file().map_err(|e| format!("渡すものを書けない: {e}"))?.into(), limit)
}

fn ask_from(mut cmd: Command, input: Stdio, limit: Limit) -> Result<Answer, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{name} を流せない: {e}"))?;
    let read = |from: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let Some(mut f) = from else {
                let _ = tx.send(buf);
                return;
            };
            let _ = f.by_ref().take(limit.max).read_to_end(&mut buf);
            let _ = tx.send(buf);
            let _ = std::io::copy(&mut f, &mut std::io::sink());
        });
        rx
    };
    let out = read(child.stdout.take().map(|s| Box::new(s) as _));
    let err = read(child.stderr.take().map(|s| Box::new(s) as _));
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if Instant::now() < limit.until => std::thread::sleep(Duration::from_millis(10)),
            _ => break None,
        }
    };
    // 残った子も止める(管を持ち続けて、読み終わらないことが無いように)
    crate::runner::kill_group(child.id());
    let Some(status) = status else {
        let _ = child.wait();
        return Err(format!("{name} が時間内({} 秒)に答えない", limit.len.as_secs_f32()));
    };
    let get = |rx: std::sync::mpsc::Receiver<Vec<u8>>| {
        rx.recv_timeout(Duration::from_secs(1)).map_err(|_| format!("{name} の答えを読み切れない"))
    };
    Ok(Answer { ok: status.success(), code: status.code(), out: get(out)?, err: get(err)? })
}

/// `claude auth status` の答えのうち、種類の項目
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeStatus {
    logged_in: bool,
    auth_method: String,
    api_provider: Option<String>,
    api_key_source: Option<String>,
    subscription_type: Option<String>,
}

/// 読めなかったわけ。答えの中身と serde のエラーの文は、メールアドレスなどが入りうるので出さない
fn unread(a: &Answer, e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let end = a.code.map_or("シグナルで終わった".into(), |c| format!("終了コード {c}"));
    let why = match e.classify() {
        Category::Eof if a.out.is_empty() => "答えが空",
        Category::Eof => "途中で切れている",
        Category::Syntax => "JSON でない",
        Category::Data => "項目の形が違う",
        Category::Io => "読み込みの失敗",
    };
    // 上限より長い分は読み捨てているので、全体の長さは分からない
    let len = |b: &[u8]| format!("{} バイト{}", b.len(), if b.len() as u64 >= MAX_ANSWER { "以上" } else { "" });
    let (out, err) = (len(&a.out), len(&a.err));
    format!("{why}。{} 行 {} バイト目、{end}、標準出力 {out}、標準エラー {err}", e.line(), e.column())
}

fn claude_answer(a: &Answer) -> Auth {
    let s = match serde_json::from_slice::<ClaudeStatus>(&a.out) {
        Ok(s) => s,
        Err(e) => return Auth::Unknown(format!("claude auth status の答えを読めない。{}", unread(a, &e))),
    };
    if !s.logged_in {
        return Auth::LoggedOut;
    }
    let vars = || CLAUDE_AUTH_VARS.join("・");
    match s.auth_method.as_str() {
        "third_party" => Auth::other(
            "ほかのプロバイダー(Bedrock・Vertex など)",
            "Claude Code の設定の env から、CLAUDE_CODE_USE_ で始まる変数を外す",
        ),
        "api_key_helper" => Auth::other("apiKeyHelper", "Claude Code の設定から apiKeyHelper を外す"),
        "api_key" => Auth::other(
            "API キー",
            "Claude Code の設定の env から ANTHROPIC_API_KEY を外す。Console でログインしているなら、`claude auth login` で claude.ai にログインし直す",
        ),
        "oauth_token" => Auth::other(
            "環境変数のトークン",
            "Claude Code の設定の env から ANTHROPIC_AUTH_TOKEN・CLAUDE_CODE_OAUTH_TOKEN を外す",
        ),
        "claude.ai" if s.api_key_source.is_some() => {
            Auth::other("API キー", format!("Claude Code の設定から、apiKeyHelper と、env の {} を外す", vars()))
        }
        "claude.ai"
            if a.ok
                && s.api_provider.as_deref() == Some("firstParty")
                && s.subscription_type.is_some_and(|t| !t.is_empty()) =>
        {
            Auth::Subscription
        }
        "claude.ai" => Auth::Unknown("claude.ai のログインだが、プランが分からない".into()),
        // 知らない種類。答えの文字は出さない
        _ => Auth::Unknown("claude auth status が知らない種類を答えた".into()),
    }
}

/// `codex login status` は、決まった文を標準エラーに書く(警告などの行が混ざりうるので、行ごとに見る)
fn codex_answer(a: &Answer) -> Auth {
    let text = [&a.out[..], b"\n", &a.err[..]].concat();
    let text = String::from_utf8_lossy(&text);
    let has = |s: &str| text.lines().any(|l| l.trim().starts_with(s));
    let relogin = "`codex login` で ChatGPT にログインし直す";
    if has("API key configured") {
        Auth::other("API キー", relogin)
    } else if has("Not logged in") {
        Auth::LoggedOut
    } else if a.ok && text.lines().any(|l| l.trim() == "Logged in using ChatGPT") {
        Auth::Subscription
    } else if has("Logged in using ChatGPT") {
        Auth::Unknown("codex login status が、ログインしていると答えたのに失敗で終わった".into())
    } else if has("Logged in using") {
        Auth::other("ChatGPT のログインでないもの", relogin)
    } else {
        Auth::Unknown("codex login status の答えを読めない".into())
    }
}

/// `cwd` で立てた Claude Code が読む、プロジェクトの設定。共有のものは作業フォルダ、手元のものは作業フォルダ・
/// リポジトリの根・(worktree なら)元のチェックアウトの根から読まれる。根がホームなら、作業フォルダのものだけ
/// (公式の文書の settings)
fn project_settings(cwd: &Path, env: &BTreeMap<String, String>, limit: Limit) -> Result<Vec<PathBuf>, String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    // リンクの先のリポジトリを見落とさないように、たどってから探す
    let cwd = real(cwd);
    let local = ".claude/settings.local.json";
    let mut files = vec![cwd.join(".claude/settings.json"), cwd.join(local)];
    // リポジトリの外なら、作業フォルダのものだけ
    if !cwd.ancestors().any(|d| d.join(".git").exists()) {
        return Ok(files);
    }
    let git = |args: &[&str]| {
        let a = ask(crate::worktree::git_command_as(env, &cwd, args), limit)?;
        Ok::<_, String>((a.ok, String::from_utf8_lossy(&a.out).into_owned()))
    };
    let unknown = || format!("{} のリポジトリの根が分からない", cwd.display());
    let mut roots = Vec::new();
    // 作業ツリーの無いところ(bare のリポジトリと worktree を並べたフォルダなど)には、根が無い
    let (ok, top) = git(&["rev-parse", "--is-inside-work-tree", "--show-toplevel"])?;
    match (ok, top.trim_end().split_once('\n')) {
        (true, Some(("true", top))) => roots.push(top.to_string()),
        _ if top.trim_end() == "false" => {}
        _ => return Err(unknown()),
    }
    // 一覧の最初は、いつも元のチェックアウト
    let (ok, list) = git(&["worktree", "list", "--porcelain"])?;
    if !ok {
        return Err(unknown());
    }
    roots.extend(list.lines().next().and_then(|l| l.strip_prefix("worktree ")).map(String::from));
    let home = env.get("HOME").map(|h| real(Path::new(h)));
    files.extend(roots.iter().map(|r| real(Path::new(r))).filter(|r| Some(r) != home.as_ref()).map(|r| r.join(local)));
    Ok(files)
}

/// プロジェクトの設定の `env` にあっても、`claude auth status` が答えに出す変数(2.1.358 で、1つずつ確かめた)
const REPORTED: &[&str] = &[
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];

/// プロジェクトの設定の `env` にあるのに、`claude auth status` が答えに出さない認証の変数か
fn hidden(var: &str) -> bool {
    CLAUDE_AUTH_VARS.contains(&var) && !REPORTED.contains(&var)
}

/// プロジェクトの設定の `env` にある、認証の変数の名前。値は読み捨てる。CLI が答えに出すもの([`REPORTED`])は、
/// 切ってあるか("0")まで CLI が見分けるので、ここでは見ない。ほかは、空や "0" でも名前があれば返す
fn project_vars(
    cwd: &Path,
    env: &BTreeMap<String, String>,
    limit: Limit,
) -> Result<Option<(PathBuf, Vec<String>)>, String> {
    #[derive(Deserialize)]
    struct Settings {
        env: Option<BTreeMap<String, serde::de::IgnoredAny>>,
    }
    for file in project_settings(cwd, env, limit)? {
        let text = match std::fs::read(&file) {
            Ok(t) => t,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => continue,
            Err(e) => return Err(format!("{} を読めない: {e}", file.display())),
        };
        // BOM の付いたものと空のものは、Claude Code も受け付ける
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
        if text.trim_ascii().is_empty() {
            continue;
        }
        let s: Settings =
            serde_json::from_slice(text).map_err(|_| format!("{} を JSON の設定として読めない", file.display()))?;
        let vars: Vec<String> = s.env.unwrap_or_default().into_keys().filter(|k| hidden(k)).collect();
        if !vars.is_empty() {
            return Ok(Some((file, vars)));
        }
    }
    Ok(None)
}

/// 本体や `garenne review` が直に流す、非対話のエージェントの環境。認証がサブスクリプションでなければ断る
pub(crate) fn step_env(
    agent: crate::session::Agent,
    worktree: &str,
) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
    let mut env = crate::session::clean_env(
        &std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect(),
    );
    env.insert(crate::session::AGENT_ENV.into(), "1".into());
    env.insert("PWD".into(), worktree.into());
    env.remove("OLDPWD");
    if let Some(why) = check(agent, &env, Path::new(worktree)).refusal(agent) {
        anyhow::bail!("{why}");
    }
    if agent == crate::session::Agent::Claude {
        crate::claude_tmp::give(&mut env, crate::claude_tmp::ONCE);
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(json: &str) -> Auth {
        claude_answer(&Answer { ok: true, code: None, out: json.into(), err: Vec::new() })
    }

    fn codex(ok: bool, err: &str) -> Auth {
        codex_answer(&Answer { ok, code: None, out: Vec::new(), err: err.into() })
    }

    fn vars(cwd: &Path, home: Option<&Path>) -> Result<Option<(PathBuf, Vec<String>)>, String> {
        let mut env: BTreeMap<String, String> = std::env::vars().filter(|(k, _)| k != "HOME").collect();
        env.extend(home.map(|h| ("HOME".into(), h.to_str().unwrap().into())));
        vars_as(cwd, &env)
    }

    fn vars_as(cwd: &Path, env: &BTreeMap<String, String>) -> Result<Option<(PathBuf, Vec<String>)>, String> {
        project_vars(cwd, env, Limit::new(Duration::from_secs(30)))
    }

    fn kind(a: &Auth) -> &str {
        match a {
            Auth::Other { kind, .. } => kind,
            _ => panic!("{a:?}"),
        }
    }

    #[test]
    fn claude_kinds() {
        let sub = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"a@example.com","subscriptionType":"max"}"#;
        assert_eq!(claude(sub), Auth::Subscription);
        // 失敗で終わったら、答えがサブスクリプションでも通さない
        let failed = claude_answer(&Answer { ok: false, code: None, out: sub.into(), err: Vec::new() });
        assert!(matches!(failed, Auth::Unknown(_)));
        assert_eq!(claude(r#"{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}"#), Auth::LoggedOut);
        for (method, want) in
            [("api_key", "API キー"), ("api_key_helper", "apiKeyHelper"), ("oauth_token", "環境変数のトークン")]
        {
            let a = claude(&format!(r#"{{"loggedIn":true,"authMethod":"{method}","apiProvider":"firstParty"}}"#));
            assert_eq!(kind(&a), want);
        }
        let a = claude(r#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#);
        assert!(kind(&a).contains("Bedrock"));
        let a = claude(
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max","apiKeySource":"x"}"#,
        );
        assert_eq!(kind(&a), "API キー");
        // プランの無いログイン・知らない種類・読めない答えは、サブスクリプションとみなさない
        for s in [
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":null}"#,
            r#"{"loggedIn":true,"authMethod":"sk-secret","apiProvider":"firstParty"}"#,
            r#"{"loggedIn":"sk-secret"}"#,
            "sk-secret",
            "",
        ] {
            let a = claude(s);
            assert!(matches!(a, Auth::Unknown(_)), "{s}: {a:?}");
            // 答えの中身を、断る文に出さない
            assert!(!a.refusal(Agent::Claude).unwrap().contains("sk-secret"));
        }
    }

    #[test]
    fn an_unreadable_answer_tells_how_it_ended_but_not_what_it_said() {
        let why = |code, out: &str| {
            claude_answer(&Answer { ok: false, code, out: out.into(), err: b"sk-secret".into() })
                .refusal(Agent::Claude)
                .unwrap()
        };
        for (code, out, want) in [
            (Some(0), "", "答えが空。1 行 0 バイト目、終了コード 0、標準出力 0 バイト、標準エラー 9 バイト"),
            (None, r#"{"loggedIn":true,"email":"a@exa"#, "途中で切れている。1 行 31 バイト目、シグナルで終わった"),
            (Some(1), "sk-secret", "JSON でない"),
            (Some(0), r#"{"loggedIn":"a@example.com"}"#, "項目の形が違う"),
        ] {
            let got = why(code, out);
            assert!(got.contains(want), "{got}");
            assert!(!got.contains("sk-secret") && !got.contains("a@exa"), "{got}");
        }
        let cut = why(Some(0), &" ".repeat(MAX_ANSWER as usize));
        assert!(cut.contains("標準出力 65536 バイト以上"), "{cut}");
    }

    #[test]
    fn codex_kinds() {
        assert_eq!(codex(true, "Logged in using ChatGPT\n"), Auth::Subscription);
        assert_eq!(codex(true, "WARN 何か\nLogged in using ChatGPT\n"), Auth::Subscription);
        assert!(matches!(codex(false, "Logged in using ChatGPT\n"), Auth::Unknown(_)));
        assert_eq!(codex(false, "Not logged in\n"), Auth::LoggedOut);
        let a = codex(true, "API key configured - sk-secret\nAuthentication is checked when you send a request.\n");
        assert_eq!(kind(&a), "API キー");
        assert!(!a.refusal(Agent::Codex).unwrap().contains("sk-secret"));
        assert!(matches!(codex(true, "Logged in using access token\n"), Auth::Other { .. }));
        assert!(matches!(codex(true, ""), Auth::Unknown(_)));
    }

    #[test]
    fn ask_stops_at_the_limit_even_if_a_child_keeps_the_pipe() {
        let sh = |s: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", s]);
            c
        };
        let t = Instant::now();
        assert!(ask(sh("sleep 30"), Limit::new(Duration::from_millis(200))).is_err_and(|e| e.contains("答えない")));
        let a = ask(sh("sleep 30 & echo hi; echo no >&2; exit 3"), Limit::new(Duration::from_secs(20))).unwrap();
        assert_eq!((a.ok, &a.out[..], &a.err[..]), (false, &b"hi\n"[..], &b"no\n"[..]));
        // 長い答えは頭だけを取っておき、書いている側は落とさない
        let long = ask(sh("head -c 1000000 /dev/zero && echo done >&2"), Limit::new(Duration::from_secs(20))).unwrap();
        assert_eq!((long.ok, long.out.len() as u64, &long.err[..]), (true, MAX_ANSWER, &b"done\n"[..]));
        assert!(t.elapsed() < Duration::from_secs(20));
        assert!(ask(Command::new("/nonexistent/claude"), Limit::new(Duration::from_secs(1))).is_err());
    }

    /// 認証を聞かれたら `sh` を流す振りの CLI で確かめて、断る文を返す(断らなければ None)
    fn refused(name: &str, agent: Agent, sh: &str, limit: Duration) -> Option<String> {
        let dir = std::env::temp_dir().join(format!("garenne-login-{name}-{}-{}", agent.name(), std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 自分で書くと、同時に立った別の子が書き込みの口を持っているあいだ起こせない(Text file busy)ので、別のプロセスに書かせる
        let write = r#"printf '#!/bin/sh\n%s\n' "$1" > "$2" && chmod 755 "$2""#;
        let bin = dir.join(agent.name());
        assert!(Command::new("sh").args(["-c", write, "sh", sh]).arg(&bin).status().unwrap().success());
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default());
        let env = BTreeMap::from([("PATH".to_string(), path)]);
        let auth = check_within(agent, &env, &dir, Limit::new(limit));
        std::fs::remove_dir_all(&dir).unwrap();
        auth.refusal(agent)
    }

    #[test]
    fn a_login_check_that_times_out_is_refused_with_a_reason() {
        for agent in [Agent::Claude, Agent::Codex] {
            let begun = Instant::now();
            let why = refused("slow", agent, "exec sleep 60", Duration::from_millis(500)).expect("断らない");
            assert!(begun.elapsed() < Duration::from_secs(30), "待ち続けた");
            let name = agent.name();
            for want in [
                format!("{name} の認証の種類を確かめられない({name} が時間内(0.5 秒)に答えない)"),
                format!("`garenne auth check {name}`"),
                format!("`{}`", login_command(agent)),
            ] {
                assert!(why.contains(&want), "{want}: {why}");
            }
        }
    }

    #[test]
    fn a_login_answer_that_cannot_be_read_is_refused_with_a_reason() {
        for (agent, of) in [(Agent::Claude, "claude auth status"), (Agent::Codex, "codex login status")] {
            let sh = "echo sk-secret; echo sk-secret >&2; exit 0";
            let why = refused("odd", agent, sh, Duration::from_secs(30)).expect("断らない");
            let name = agent.name();
            for want in [
                format!("{name} の認証の種類を確かめられない({of} の答えを読めない"),
                format!("`garenne auth check {name}`"),
                format!("`{}`", login_command(agent)),
            ] {
                assert!(why.contains(&want), "{want}: {why}");
            }
            // 答えの中身は出さない
            assert!(!why.contains("sk-secret"), "{why}");
        }
    }

    #[test]
    fn project_settings_are_checked_by_name_only() {
        let dir = std::env::temp_dir().join(format!("garenne-auth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 見つけたファイルは、リンクをたどった場所で返る(macOS の /tmp はリンク)
        let dir = dir.canonicalize().unwrap();
        let (main, wt) = (dir.join("main"), dir.join("wt"));
        for d in [&main, &wt] {
            std::fs::create_dir_all(d.join(".claude")).unwrap();
        }
        assert_eq!(vars(&wt, None), Ok(None));
        let shared = wt.join(".claude/settings.json");
        // 空のもの・BOM の付いたものは、Claude Code と同じに受け付ける
        for fine in ["", " \n", "\u{feff}{}"] {
            std::fs::write(&shared, fine).unwrap();
            assert_eq!(vars(&wt, None), Ok(None), "{fine:?}");
        }
        // CLI が答えに出すものは、CLI に任せる(切ってあるものを断らないように)
        std::fs::write(&shared, r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"0"}}"#).unwrap();
        assert_eq!(vars(&wt, None), Ok(None));
        // Claude Code の認証に使わない変数は構わない
        std::fs::write(&shared, r#"{"env":{"OPENAI_API_KEY":"sk-secret","FOO":"1"},"model":"opus"}"#).unwrap();
        assert_eq!(vars(&wt, None), Ok(None));
        std::fs::write(&shared, r#"{"env":{"ANTHROPIC_API_KEY":"sk-secret"}}"#).unwrap();
        assert_eq!(vars(&wt, None), Ok(Some((shared.clone(), vec!["ANTHROPIC_API_KEY".into()]))));
        // 値は読まないので、空や "0" でも断る
        std::fs::write(&shared, r#"{"env":{"ANTHROPIC_API_KEY":"","CLAUDE_CODE_USE_GATEWAY":"0"}}"#).unwrap();
        assert_eq!(vars(&wt, None).unwrap().unwrap().1, ["ANTHROPIC_API_KEY", "CLAUDE_CODE_USE_GATEWAY"]);
        for broken in [r#"{"env":"sk-secret"}"#, "sk-secret"] {
            std::fs::write(&shared, broken).unwrap();
            assert!(vars(&wt, None).is_err_and(|e| !e.contains("sk-secret")));
        }
        std::fs::remove_file(&shared).unwrap();
        // worktree では、元のチェックアウトの手元の設定も読まれる
        let git = |d: &Path, a: &[&str]| crate::worktree::git(d, a).unwrap();
        git(&main, &["init", "-q"]);
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        git(&main, &[&who[..], &["commit", "-q", "--allow-empty", "-m", "x"]].concat());
        std::fs::remove_dir_all(&wt).unwrap();
        git(&main, &["worktree", "add", "-q", wt.to_str().unwrap()]);
        assert_eq!(vars(&wt, None), Ok(None));
        std::fs::write(main.join(".claude/settings.local.json"), r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"x"}}"#).unwrap();
        assert_eq!(vars(&wt, None).unwrap().unwrap().1, ["ANTHROPIC_AUTH_TOKEN"]);
        // 頼んだ人の環境に別のリポジトリを指す変数があっても、作業フォルダのリポジトリを見る
        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "-q"]);
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        env.insert("GIT_DIR".into(), other.join(".git").to_str().unwrap().into());
        env.insert("GIT_WORK_TREE".into(), other.to_str().unwrap().into());
        assert_eq!(vars_as(&wt, &env).unwrap().unwrap().1, ["ANTHROPIC_AUTH_TOKEN"]);
        // git は、頼んだ人の PATH から探す
        if std::env::var_os("GARENNE_GIT").is_none() {
            env.insert("PATH".into(), other.to_str().unwrap().into());
            assert!(vars_as(&wt, &env).is_err_and(|e| e.contains("git を流せない")));
        }
        // worktree の一覧が長くても(MAX_ANSWER を超えても)見つける
        for i in 0..500 {
            let d = main.join(format!(".git/worktrees/many{i}"));
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("gitdir"), format!("/nonexistent/{}/{i}/.git\n", "x".repeat(200))).unwrap();
            std::fs::write(d.join("HEAD"), format!("ref: refs/heads/many{i}\n")).unwrap();
            std::fs::write(d.join("commondir"), "../..\n").unwrap();
        }
        assert!(git(&main, &["worktree", "list", "--porcelain"]).len() as u64 > MAX_ANSWER);
        assert_eq!(vars(&wt, None).unwrap().unwrap().1, ["ANTHROPIC_AUTH_TOKEN"]);
        std::fs::create_dir(wt.join("sub")).unwrap();
        assert!(vars(&wt.join("sub"), None).unwrap().is_some());
        // リポジトリの中を指すリンクでも見落とさない
        std::os::unix::fs::symlink(wt.join("sub"), dir.join("link")).unwrap();
        assert!(vars(&dir.join("link"), None).unwrap().is_some());
        // 根がホームなら、Claude Code は根の手元の設定を読まない
        std::fs::create_dir(main.join("sub")).unwrap();
        assert!(vars(&main.join("sub"), None).unwrap().is_some());
        assert_eq!(vars(&main.join("sub"), Some(&main)), Ok(None));
        // bare のリポジトリと worktree を並べたフォルダ
        let proj = dir.join("proj");
        std::fs::create_dir(&proj).unwrap();
        git(&proj, &["init", "-q", "--bare", ".bare"]);
        std::fs::write(proj.join(".git"), "gitdir: ./.bare\n").unwrap();
        assert_eq!(vars(&proj, None), Ok(None));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
