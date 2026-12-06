//! エージェントの状態を、PTY の持ち手に送る(hook が `garenne status …` で呼ぶ)。
//!
//! 送り先は持ち手のソケット(`GARENNE_PTY_SOCK`)で、セッションごとの印(`GARENNE_STATUS_TOKEN`)を添える。
//! 持ち手は印からセッションを引く。PTY には書かない(エージェントの TUI の出力と入り混じらないように)。
//! garenne のセッションの印(`GARENNE_SESSION_ID`・`GARENNE_PTY_SOCK`・`GARENNE_STATUS_TOKEN`)のどれかが
//! 無ければ、何もせずに終わる。送れないときも黙って終わる(hook の失敗でエージェントを止めないように)。

use garenne_pty::proto::{AgentStatus, MAX_STATUS_TEXT, Op};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum State {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    /// 記録を消す
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

/// 送るのを待つ上限(持ち手が答えなくても、hook を長く止めない)
const SEND_WAIT: Duration = Duration::from_millis(500);

fn name<T: clap::ValueEnum>(v: T) -> String {
    v.to_possible_value().map(|p| p.get_name().to_string()).unwrap_or_default()
}

/// 制御文字を空白にした1行に詰め、長ければ切る
fn one_line(s: &str) -> Option<String> {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let t: String = t.trim().chars().take(MAX_STATUS_TEXT).collect();
    (!t.is_empty()).then_some(t)
}

pub fn status(state: State, kind: Option<BlockedKind>, msg: Option<&str>, title: Option<&str>) -> AgentStatus {
    AgentStatus {
        state: name(state),
        kind: kind.map(name),
        msg: msg.and_then(one_line),
        title: title.and_then(one_line),
    }
}

/// 送る。garenne のセッションでなければ何もしない
pub async fn send(st: AgentStatus) {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (Some(_), Some(sock), Some(token)) =
        (get(crate::SESSION_ENV), get("GARENNE_PTY_SOCK"), get("GARENNE_STATUS_TOKEN"))
    else {
        return;
    };
    // 送れなくても黙る(セッションの端末に出さないように)
    let req = garenne_pty::client::request(std::path::Path::new(&sock), Op::Status { token, status: st });
    let _ = tokio::time::timeout(SEND_WAIT, req).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_one_short_line() {
        let s = status(State::Blocked, Some(BlockedKind::Permission), Some("rm を\n流したい"), Some(&"あ".repeat(500)));
        assert_eq!(s.state, "blocked");
        assert_eq!(s.kind.as_deref(), Some("permission"));
        assert_eq!(s.msg.as_deref(), Some("rm を 流したい"));
        assert_eq!(s.title.unwrap().chars().count(), MAX_STATUS_TEXT);
        assert!(status(State::Idle, None, Some(" \n "), None).msg.is_none());
    }

    #[test]
    fn built_status_passes_the_holder_check() {
        status(State::Working, None, Some(&"x".repeat(10_000)), None).check().unwrap();
        status(State::Blocked, Some(BlockedKind::Question), None, None).check().unwrap();
    }
}
