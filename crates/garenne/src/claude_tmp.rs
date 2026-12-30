//! garenne が立てる Claude Code の、一時フォルダの置き場。
//!
//! Claude Code は、メモ・画面の写し・背景の作業の出力などを `/tmp/claude-<uid>` に書き、だれも片付けないので膨らみ続ける。garenne が
//! 立てる分は、公式の環境変数 [`ENV`] で管理下([`root`])に移し、会話ごとに1つのフォルダにする(どの仕事のものか分かるように)。
//! 人が直接開いた Claude には付けない。続きを開いた会話は、フォルダがあればそれを使い、無ければ([`ENV`] を付ける前から続いている
//! 会話など)前からの場所のままにする(会話の中に、前の場所が書いてあるので)。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const ENV: &str = "CLAUDE_CODE_TMPDIR";
/// 段のエージェントなど、1回で終わるものが使うフォルダ
pub const ONCE: &str = "once";
/// macOS の Unix ソケットの場所の上限(終わりの NUL を除く)。Linux は 107 だが、同じにする
const SOCKET_MAX: usize = 103;
/// Claude Code が、この下に作るソケット(PID は7桁までみる)
const SOCKET: &str = "cc-socks/1234567.sock";

/// 置き場:`$XDG_STATE_HOME/garenne/claude-tmp`、無ければ `~/.local/state/garenne/claude-tmp`
fn root() -> Option<PathBuf> {
    Some(crate::state_home()?.join("garenne/claude-tmp"))
}

/// `name` のフォルダを作って、`env` に入れる。作れないか、ソケットの場所が長くなりすぎるなら、付けない(前からの場所を使う)
pub fn give(env: &mut BTreeMap<String, String>, name: &str) {
    match root().map(|r| make(&r, name)) {
        Some(Ok(dir)) => _ = env.insert(ENV.into(), dir),
        Some(Err(e)) => eprintln!("garenne: Claude の一時フォルダを移さない({name}): {e:#}"),
        None => {}
    }
}

fn make(root: &Path, name: &str) -> anyhow::Result<String> {
    let dir = root.join(name);
    let s = dir.to_str().ok_or_else(|| anyhow::anyhow!("場所が UTF-8 でない"))?;
    let long = s.len() + 1 + SOCKET.len();
    anyhow::ensure!(long <= SOCKET_MAX, "場所が長く、ソケットを作れない({long} バイト): {s}");
    garenne_pty::create_private_dir(root)?;
    garenne_pty::create_private_dir(&dir)?;
    Ok(s.into())
}

/// garenne が立てた会話 `id` のフォルダ(人がペインで続きを開いたときに使う)。無ければ無し
pub fn of(id: &str) -> Option<PathBuf> {
    Some(root()?.join(id)).filter(|d| d.is_dir())
}

/// garenne が付けたものか(garenne の中から立てるほかのものに、受け継がせないために見る。人が自分で付けたものは残す)
pub fn ours(value: &str) -> bool {
    Path::new(value).parent().is_some_and(|p| p.ends_with("garenne/claude-tmp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn each_conversation_gets_its_own_private_folder() {
        let base = PathBuf::from("/tmp").join(format!("gct-{}", std::process::id()));
        let root = base.join("garenne/claude-tmp");
        std::fs::create_dir_all(base.join("garenne")).unwrap();
        let a = make(&root, "claude-abc123").unwrap();
        assert_eq!(a, make(&root, "claude-abc123").unwrap());
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(ours(&a) && !ours("/tmp") && !ours("/tmp/mine"));
        // 長すぎると、ソケットを作れずに落ちるので、付けない
        let far = base.join("x".repeat(60)).join("garenne/claude-tmp");
        assert!(make(&far, "claude-abc123").is_err() && !far.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
