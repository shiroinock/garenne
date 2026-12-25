//! garenne の本体。
//!
//! 今はセッションどうしの知らせの配達だけを持つ(設計の文書の「6. エージェントの持ち込み」の
//! 「本体とエージェントのつなぎ方」)。知らせは宛て先のセッションごとに JSONL に追記し、
//! そのセッションが `garenne inbox` で読んだところまでを済んだとする。

mod access;
pub mod ask;
pub mod blob;
pub mod client;
pub mod codex;
pub mod flow;
pub mod policy;
mod process;
pub mod proto;
pub mod runner;
pub mod screen;
pub mod server;
pub mod session;
pub mod status;
pub mod store;
pub mod task;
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
