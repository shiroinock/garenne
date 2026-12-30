//! garenne が立てる Claude Code の、一時フォルダの置き場。
//!
//! Claude Code は、メモ・画面の写し・背景の作業の出力などを `/tmp/claude-<uid>` に書き、だれも片付けないので膨らみ続ける。garenne が
//! 立てる分は、公式の環境変数 [`ENV`] で管理下([`root`])に移し、立てた Claude ごとに1つのフォルダにする(どの仕事のものか分かるように)。
//! 人が直接開いた Claude には付けない。続きを開いた会話は、フォルダがあればそれを使い、無ければ([`ENV`] を付ける前から続いている
//! 会話など)前からの場所のままにする(会話の中に、前の場所が書いてあるので)。立てた Claude が Bash から呼ぶ `claude -p` などは、
//! 同じ仕事のものなので、同じフォルダに入る。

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
    anyhow::ensure!(dir.is_dir(), "フォルダでない: {s}");
    Ok(s.into())
}

/// 人がペインで開く Claude に渡すもの:garenne が立てた会話の続きなら、そのフォルダ。`id` は garenne の ID、`resume` は、続きを開く
/// 会話の ID(`garenne stop` を通さずに終えたものは、ID が新しくなるので、会話で引く)
pub fn of(id: &str, resume: Option<&str>) -> Option<PathBuf> {
    find(&root()?, id, resume)
}

fn find(root: &Path, id: &str, resume: Option<&str>) -> Option<PathBuf> {
    let mine = root.join(id);
    if mine.is_dir() {
        return Some(mine);
    }
    let talk = resume.filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))?;
    // `<フォルダ>/claude-<uid>/<プロジェクト>/<会話の ID>`
    let kids = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    kids(root).into_iter().find(|d| kids(d).iter().flat_map(|u| kids(u)).any(|p| p.join(talk).is_dir()))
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
        // 同じ名前のファイルがあれば、付けない
        std::fs::write(root.join(ONCE), "").unwrap();
        assert!(make(&root, ONCE).is_err());
        // 続きを開いた会話は、garenne の ID が新しくなっていても、会話で引く
        std::fs::create_dir_all(Path::new(&a).join("claude-501/-w/31211364-3c64")).unwrap();
        let at = |id: &str, r: Option<&str>| find(&root, id, r).map(|p| p.to_str().unwrap().to_string());
        assert_eq!(at("claude-abc123", None), Some(a.clone()));
        assert_eq!(at("claude-new000", Some("31211364-3c64")), Some(a));
        assert_eq!((at("claude-new000", Some("other")), at("claude-new000", Some("../.."))), (None, None));
        assert_eq!(at("claude-new000", None), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
