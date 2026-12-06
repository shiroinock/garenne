//! garenne の PTY の持ち手。
//!
//! エージェントの PTY を、画面(SwiftUI)や本体とは別の、長く生きるプロセスで持つ。画面や本体を
//! 閉じたり立て直したりしても、セッションは死なない(設計の文書の「4. 構成」)。
//! 画面のターミナル(libghostty)は `garenne-pty attach` を子として起動し、その入出力が
//! 持ち手の PTY につながる。

pub mod client;
pub mod proto;
pub mod server;

use std::path::{Path, PathBuf};

/// 持ち手のフォルダを作る。新しく作るフォルダは 0700 にする(指された既存のフォルダの権限は変えない)
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if !dir.exists() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    // /tmp の下の逃げ場は、ほかのユーザーが先に作れる。自分の持ち物で、ほかの人が書けないことを確かめる
    let root = fallback_root();
    if dir.starts_with(&root) {
        let m = std::fs::symlink_metadata(&root)?;
        if !m.is_dir() || m.uid() != unsafe { libc::getuid() } || m.mode() & 0o022 != 0 {
            return Err(std::io::Error::other(format!(
                "{} が自分だけのフォルダでない(ほかのユーザーが作ったかもしれない)",
                root.display()
            )));
        }
    }
    Ok(())
}

/// HOME も XDG も無いときの逃げ場(ユーザーごとの /tmp の下)
fn fallback_root() -> PathBuf {
    PathBuf::from(format!("/tmp/garenne-{}", unsafe { libc::getuid() }))
}

/// 持ち手のソケットの場所。`GARENNE_PTY_SOCK` で変えられる。
/// 既定は `$XDG_RUNTIME_DIR/garenne/pty.sock`、無ければ `$XDG_STATE_HOME/garenne/pty.sock`
/// (`~/.local/state/garenne/pty.sock`)
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_PTY_SOCK") {
        // 相対パスは呼んだ人の作業フォルダで解決する(持ち手は / で立つので、そのまま渡すと別の場所になる)
        let p = PathBuf::from(p);
        return if p.is_relative() { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) } else { p };
    }
    // XDG の値が空か相対パスなら使わない(XDG の決まり。持ち手は / で立つので、相対だと場所がずれる)
    let absolute = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute("XDG_RUNTIME_DIR")
        .or_else(|| absolute("XDG_STATE_HOME"))
        .or_else(|| absolute("HOME").map(|h| h.join(".local/state")))
        // HOME も無ければ(env -i など)、ユーザーごとの /tmp の下にする(相対パスにしない)
        .unwrap_or_else(fallback_root);
    base.join("garenne/pty.sock")
}
