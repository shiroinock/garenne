//! garenne の本体。
//!
//! 今はセッションどうしの知らせの配達だけを持つ(設計の文書の「6. エージェントの持ち込み」の
//! 「本体とエージェントのつなぎ方」)。知らせは宛て先のセッションごとに JSONL に追記し、
//! そのセッションが `garenne inbox` で読んだところまでを済んだとする。

mod access;
pub mod adapter;
pub mod ask;
pub mod ask_stop;
pub mod ask_words;
pub mod auth;
pub mod blob;
pub mod change;
mod claude_tmp;
pub mod client;
pub mod cloud;
pub mod codex;
pub mod codex_gate;
mod discard;
pub mod disk;
pub mod doctor;
pub mod duties;
pub mod environment;
pub mod far;
pub mod far_serve;
pub mod flow;
pub mod gate;
pub mod git_gate;
pub mod github;
mod leftover;
pub mod load;
pub mod mcp;
pub mod merge;
pub mod models;
pub mod monitor;
pub mod naming;
pub mod operate;
pub mod pace;
pub mod page;
pub mod permission;
pub mod permit;
pub mod phone;
pub mod pick;
pub mod places;
pub mod policy;
mod process;
pub mod profile;
pub mod proto;
pub mod push;
pub mod question;
pub mod queue;
pub mod recall;
pub mod records;
pub mod request;
pub mod review;
pub mod review_cmd;
pub mod room;
pub mod routine;
pub mod runner;
pub mod runs;
pub mod scope;
pub mod screen;
pub mod server;
pub mod session;
pub mod setup;
mod shared;
pub mod since;
mod skill_pack;
pub mod skills;
pub mod skills_view;
pub mod spare;
pub mod spent;
pub mod split;
pub mod stats;
pub mod status;
pub mod store;
pub mod subagents;
mod tailscale;
pub mod target;
pub mod task;
mod terms;
pub mod ticket;
pub mod trial;
pub mod usage;
pub mod verify;
pub mod waits;
pub mod windows;
pub mod workflow;
pub mod worktree;
pub mod wrap;

use std::path::PathBuf;

/// 呼び手のセッションの ID を渡す環境変数(本体がセッションを起動するときに入れる)
pub const SESSION_ENV: &str = "GARENNE_SESSION_ID";

fn absolute_env(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn with_cwd(p: PathBuf) -> PathBuf {
    if p.is_relative() { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) } else { p }
}

fn fallback_root() -> PathBuf {
    PathBuf::from(format!("/tmp/garenne-{}", unsafe { libc::getuid() }))
}

/// 本体のソケット。`GARENNE_CORE_SOCK` で変えられる。既定は `$XDG_RUNTIME_DIR/garenne/core.sock`、
/// 無ければ `$XDG_STATE_HOME/garenne/core.sock`(`~/.local/state/garenne/core.sock`)
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_CORE_SOCK") {
        return with_cwd(PathBuf::from(p));
    }
    absolute_env("XDG_RUNTIME_DIR")
        .or_else(|| absolute_env("XDG_STATE_HOME"))
        .or_else(|| absolute_env("HOME").map(|h| h.join(".local/state")))
        .unwrap_or_else(fallback_root)
        .join("garenne/core.sock")
}

/// 画面用の口のソケット。`GARENNE_SCREEN_SOCK` で変えられる。既定は本体のソケット `core` の隣で、名前の
/// `.sock` の前に `-screen` を足したもの(`core.sock` なら `core-screen.sock`)
pub fn screen_socket_path(core: &std::path::Path) -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_SCREEN_SOCK") {
        return with_cwd(PathBuf::from(p));
    }
    let name = core.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "core.sock".into());
    let stem = name.strip_suffix(".sock").unwrap_or(&name);
    core.with_file_name(format!("{stem}-screen.sock"))
}

/// 本体のデータの置き場。`GARENNE_DATA_DIR` で変えられる。既定は `$XDG_DATA_HOME/garenne`
/// (`~/.local/share/garenne`)
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_DATA_DIR") {
        return with_cwd(PathBuf::from(p));
    }
    absolute_env("XDG_DATA_HOME")
        .or_else(|| absolute_env("HOME").map(|h| h.join(".local/share")))
        .unwrap_or_else(|| fallback_root().join("data"))
        .join("garenne")
}

/// 人が書く設定の置き場。`$XDG_CONFIG_HOME/garenne`(`~/.config/garenne`)。どちらの変数も無ければ None
/// (だれでも書ける /tmp の下には落とさない。設定には、流すコマンドも書けるので)
pub fn config_dir() -> Option<PathBuf> {
    absolute_env("XDG_CONFIG_HOME")
        .or_else(|| absolute_env("HOME").map(|h| h.join(".config")))
        .map(|d| d.join("garenne"))
}

/// 呼んだ人の環境 `env` での、人が書く設定の置き場(`config_dir` と同じ決め方)。どちらの変数も `env` に無ければ、自分の環境で決める
pub fn config_dir_of(env: &std::collections::BTreeMap<String, String>) -> Option<PathBuf> {
    let dir = |k: &str| env.get(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let theirs = dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|h| h.join(".config")));
    theirs.map(|d| d.join("garenne")).or_else(config_dir)
}

/// 人が書く設定のファイルを読む。無ければ None。途中のフォルダも含めて、リンクはあるのに先が無いときは断る
/// (書いたはずの設定が、黙って消えないように)
pub(crate) fn read_setting(p: &std::path::Path) -> anyhow::Result<Option<String>> {
    let is_link = |p: &std::path::Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    match std::fs::read_to_string(p) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !p.ancestors().any(|a| is_link(a) && !a.exists()) => {
            Ok(None)
        }
        Err(e) => Err(anyhow::anyhow!("読めない(リンクなら、その先を確かめる): {e}")),
    }
}

/// 人を表す送り手の印。セッションの ID には使えない
pub const HUMAN: &str = "human";

/// 本体がタスクのことで送る知らせの送り手の印(: を含むので、セッションの ID にも人の印にもならない)
pub const TASK_SENDER: &str = "garenne:task";

/// セッションの ID に使える形。ファイルの名前にするので、小文字の英字・数字と . _ - だけ(大文字と小文字を
/// 区別しないボリュームで、別の ID が同じファイルにならないように)。. で始めない。人の印 human は使えない
pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s != HUMAN
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

pub use garenne_pty::{visible, visible_line};

/// コマンドの出力を、端末に出せる形にする。色や太字の指定(`ESC [ … m`)は抜き、行の終わりの CR も落とし、ほかの制御文字は
/// 見える形にする
pub fn visible_output(out: &[u8]) -> String {
    let text = String::from_utf8_lossy(out).replace("\r\n", "\n");
    let mut plain = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\u{1b}[") {
        plain.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let n = tail.bytes().take_while(|b| b.is_ascii_digit() || matches!(b, b';' | b':')).count();
        if tail[n..].starts_with('m') {
            rest = &tail[n + 1..];
        } else {
            plain.push_str("\u{1b}[");
            rest = tail;
        }
    }
    visible(&(plain + rest))
}

/// 使い終われば消える、自分だけが読めるファイル
pub(crate) struct PrivateFile(PathBuf);

impl PrivateFile {
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = crate::discard::file(&self.0);
    }
}

pub(crate) fn private_file(text: &str) -> anyhow::Result<PrivateFile> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let p = std::env::temp_dir().join(format!("garenne-{}", process::new_mark()?));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
    let file = PrivateFile(p);
    f.write_all(text.as_bytes())?;
    Ok(file)
}

/// この garenne の版(コミットの日とコミット)。Nix の組み立てが、実行ファイルの隣の `share/garenne/version` に書く。
/// cargo で組み立てたものには無い
pub fn version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        let read = || -> Option<String> {
            let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
            let text = std::fs::read_to_string(exe.parent()?.parent()?.join("share/garenne/version")).ok()?;
            Some(text.trim().to_string()).filter(|t| !t.is_empty())
        };
        read().unwrap_or_else(|| "版の記録なし(cargo で組み立てたもの)".into())
    })
}

/// `$XDG_STATE_HOME`、無ければ `~/.local/state`(どちらも絶対パスのときだけ)
pub(crate) fn state_home() -> Option<PathBuf> {
    let abs = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    abs("XDG_STATE_HOME").or_else(|| abs("HOME").map(|h| h.join(".local/state")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_keeps_words_but_not_terminal_controls() {
        let out = b"\x1b[1;31merror\x1b[0m: a\r\n\x1b[2Jb\x07\xff\x1b[38:5:1mc\x1b[";
        assert_eq!(super::visible_output(out), "error: a\n\\u{1b}[2Jb\\u{7}\u{fffd}c\\u{1b}[");
        assert_eq!(super::visible_line("a\nok\tb\u{1b}"), "a\\nok\\tb\\u{1b}");
    }

    /// `server` は、ほかの部品をまとめて使ういちばん上の層。部品のほうから使うと、全部が1つの循環になる。両方で使うものは、
    /// `proto` などの下の部品に置く
    #[test]
    fn parts_do_not_use_the_server() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut seen = 0;
        for f in std::fs::read_dir(src).unwrap().map(|f| f.unwrap().path()) {
            let name = f.file_name().unwrap().to_str().unwrap().to_string();
            // この試験のある lib.rs と、本体を立てる main.rs は除く
            if !f.is_file() || ["server.rs", "lib.rs", "main.rs"].contains(&&*name) {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            // `server`・`server::X`・`server as x`(`server_x` は別のもの)
            let server = |t: &str| {
                t.trim_start()
                    .strip_prefix("server")
                    .is_some_and(|t| !t.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
            };
            let used = text.split("crate::").skip(1).any(|t| match t.strip_prefix('{') {
                Some(group) => group.split(';').next().unwrap().split([',', '{', '}']).any(server),
                None => server(t),
            });
            assert!(!used, "{name} が server を使っている");
            seen += 1;
        }
        assert!(seen > 40, "{seen}");
    }
}
