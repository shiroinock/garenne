//! garenne の PTY の持ち手。
//!
//! エージェントの PTY を、画面(SwiftUI)や本体とは別の、長く生きるプロセスで持つ。画面や本体を
//! 閉じたり立て直したりしても、セッションは死なない(設計の文書の「4. 構成」)。
//! 画面のターミナル(libghostty)は `garenne-pty attach` を子として起動し、その入出力が
//! 持ち手の PTY につながる。

pub mod client;
mod open;
pub mod proto;
mod screen;
pub mod server;
mod viewers;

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

/// ワークフローの段を流している本体が、自分と持ち手のソケットの場所を、段のコマンドに伝える環境変数(1行に1つ)
pub const STEP_SOCKS_ENV: &str = "GARENNE_STEP_SOCKS";

/// `STEP_SOCKS_ENV` の値
pub fn step_socks(socks: &[&Path]) -> std::ffi::OsString {
    let all: Vec<&std::ffi::OsStr> = socks.iter().map(|p| p.as_os_str()).collect();
    all.join(std::ffi::OsStr::new("\n"))
}

/// 段の中から、その段を流している本体や持ち手を立てようとしていれば断る。段が立てたものは段の終わりに止めるので、
/// 人が使うものを段の中で立てると、中のセッションごと止まる(ほかの場所を指して試しに立てるのはよい)
pub fn refuse_in_step(sock: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let of = std::env::var_os(STEP_SOCKS_ENV).unwrap_or_default();
    if of.as_bytes().split(|b| *b == b'\n').any(|s| s == sock.as_os_str().as_bytes()) {
        return Err(std::io::Error::other(format!(
            "ワークフローの段の中からは立てない(段の終わりに止まるので): {}",
            sock.display()
        )));
    }
    Ok(())
}

/// 標準出力を先に閉じられて終わるときの終了コード
static CLOSED_EXIT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// `garenne asks | head -1` のように、読む側が標準出力を先に閉じたら、panic の文を出さずに終わるようにする
pub fn quit_when_stdout_closes() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // println! は、書けないと panic する。わけは文でしか分からない
        let closed = info
            .payload_as_str()
            .is_some_and(|s| s.starts_with("failed printing to stdout") && s.contains("Broken pipe"));
        if closed {
            std::process::exit(CLOSED_EXIT.load(std::sync::atomic::Ordering::Relaxed));
        }
        default(info);
    }));
}

/// 間違いが見つかったので、このあと標準出力を閉じられても、通ったとはしない。結果を出し始める前に呼ぶ
pub fn fail_if_stdout_closes() {
    CLOSED_EXIT.store(1, std::sync::atomic::Ordering::Relaxed);
}

/// 1行で出すところに入れる文を、見える形にする([`visible`] に加えて、改行とタブも。行や欄を足して見せられないように)
pub fn visible_line(s: &str) -> String {
    visible(s).replace('\n', "\\n").replace('\t', "\\t")
}

/// 端末の制御文字を見える形にする(本文で画面を消したり、見出しを書き換えたりできないように)。改行とタブは通す
pub fn visible(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            // 書式の文字(向きの上書き、幅の無い文字など)も、見えている文と中身がずれるので見える形にする
            // 行と段落の区切り(U+2028・U+2029)も、印の付かない改行に見えるので見える形にする
            let format = matches!(
                c,
                '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
            );
            if (c.is_control() && c != '\n' && c != '\t') || format {
                c.escape_unicode().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}
