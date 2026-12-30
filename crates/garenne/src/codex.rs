//! Codex とのつなぎ(設計の文書の「6.」の「本体とエージェントのつなぎ方」の Codex)。
//!
//! 本体は Codex のセッションに知らせが届くと、`codex queue` で決まった文面の声かけを Codex 自身のキューに積む。
//! 積む先(Codex のスレッドの ID)は、Codex の SessionStart の hook が本体に届け出る。
//!
//! hook はセッションごとの設定(`codex -c`)で渡す。Codex 0.172.0 は、信頼の登録の無い hook を動かさないので、
//! hook の中身から決まる信頼の印(`trusted_hash`)も `-c hooks.state=…` で一緒に渡す。印の作り方は Codex の
//! `hook_hash`(codex-rs/hooks/src/engine/discovery.rs)と `version_for_toml`(codex-rs/config/src/fingerprint.rs)
//! に合わせる:整えた hook の設定を JSON にし、キーを並べ、空白なしで SHA-256。garenne の hook だけが信頼され、
//! ほかの hook の信頼(`--dangerously-bypass-hook-trust` のような全部を信頼する道)には触らない。

use anyhow::Result;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;

/// garenne が Codex に入れる hook。`name` は設定での名前、`key` は信頼の鍵と印に入る名前、`arg` は
/// `garenne codex` のあとに付けるもの、`timeout` は期限(秒。印に入るので明示する)
pub struct HookEvent {
    pub name: &'static str,
    pub key: &'static str,
    pub arg: &'static str,
    pub timeout: u64,
}

/// SessionStart はスレッドを届け出る。ほかはエージェントの状態を送る(画面の一覧に出す)
pub const EVENTS: &[HookEvent] = &[
    // Codex の SessionStart の既定と同じ期限
    HookEvent { name: "SessionStart", key: "session_start", arg: "session-start", timeout: 600 },
    HookEvent { name: "UserPromptSubmit", key: "user_prompt_submit", arg: "hook user-prompt-submit", timeout: 10 },
    HookEvent { name: "PermissionRequest", key: "permission_request", arg: "hook permission-request", timeout: 10 },
    HookEvent { name: "PostToolUse", key: "post_tool_use", arg: "hook post-tool-use", timeout: 10 },
    HookEvent { name: "Stop", key: "stop", arg: "hook stop", timeout: 10 },
    // 人が割り込んで(Esc)ターンを止めたとき(Stop は来ない)
    // Codex は Interrupt の期限を 3 秒までに切り詰める(印は切り詰めた値で作られる)
    HookEvent { name: "Interrupt", key: "interrupt", arg: "hook interrupt", timeout: 3 },
];

/// セッションごとの設定の層にある hook の、信頼の鍵(Codex の `hook_key` と合成パス `<session-flags>/config.toml`)
fn trust_key(ev: &HookEvent) -> String {
    format!("/<session-flags>/config.toml:{}:0:0", ev.key)
}

/// 本体が `codex queue` で呼ぶ codex。`GARENNE_CODEX_BIN`、無ければ本体の PATH の絶対パスの項目から、
/// 実行できるものを探す(npm 版の Codex は、本体の PATH に node も要る)
pub fn find_codex() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if let Some(p) = std::env::var_os("GARENNE_CODEX_BIN").filter(|s| !s.is_empty()) {
        let p = std::path::PathBuf::from(p);
        return (p.is_absolute() && runnable(&p)).then_some(p);
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|d| d.is_absolute())
        .map(|d| d.join("codex"))
        .find(|p| runnable(p))
}

/// Codex への声かけの文面。本体が決めたセッションの ID と、この本体のソケットとデータの置き場を入れる
/// (Codex がシェルの環境を `include_only` などで絞って、これらの変数が落ちても、声かけを出した本体の知らせを
/// 読めるように)。garenne も絶対パスで書く(Codex のシェルはログインシェルで PATH を作り直すので、
/// 本体が子の PATH の頭に置いた garenne が消える)。ほかのセッションが書いた文は入れない
pub fn nudge(session: &str, sock: &str, data: &str, exe: &str) -> String {
    let q = |v: &str| format!("'{}'", v.replace('\'', r"'\''"));
    format!(
        "本体から知らせが届いた。`{}={session} GARENNE_CORE_SOCK={} GARENNE_DATA_DIR={} {} inbox` で読む。",
        crate::SESSION_ENV,
        q(sock),
        q(data),
        q(exe)
    )
}

/// hook として走らせるコマンド(Codex はシェルを介して起動する)
pub fn hook_command(exe: &Path, ev: &HookEvent) -> String {
    let path = exe.to_string_lossy();
    format!("'{}' codex {}", path.replace('\'', r"'\''"), ev.arg)
}

/// Codex が hook に付ける信頼の印
pub fn trusted_hash(ev: &HookEvent, command: &str) -> String {
    // Codex が整えた形:matcher は無し、hooks は1つ、timeout を補い、async は false。値の無い項目は入らない
    let identity = json!({
        "event_name": ev.key,
        "hooks": [{ "async": false, "command": command, "timeout": ev.timeout, "type": "command" }],
    });
    // serde_json の Map はキーの順に並ぶ(preserve_order を使っていない)ので、そのまま書けば並べ替えたものになる
    let bytes = serde_json::to_vec(&identity).expect("JSON にできる");
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// PermissionRequest の hook の入力から、承認を待つ説明を作る(道具の名前と、コマンドの1行目)
pub fn permission_msg(input: &serde_json::Value) -> String {
    let tool = input.get("tool_name").and_then(|v| v.as_str()).unwrap_or("");
    let ti = input.get("tool_input");
    let detail = ["command", "cmd", "file_path", "path"].iter().find_map(|k| {
        let v = ti?.get(*k)?;
        // コマンドは文字列か、引数の並び
        v.as_str()
            .map(String::from)
            .or_else(|| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ")))
    });
    let detail = detail.map(|d| d.lines().next().unwrap_or("").to_string()).filter(|d| !d.is_empty());
    match (tool.is_empty(), detail) {
        (_, Some(d)) if tool.is_empty() => d,
        (false, Some(d)) => format!("{tool}: {d}"),
        _ => tool.to_string(),
    }
}

/// Codex を立てるときに渡す引数(`-c` とその値を交互に)。セッションの ID があれば、Codex がシェルの環境を
/// 絞っても `garenne inbox` が自分の ID で呼べるよう、`shell_environment_policy.set` でも渡す
pub fn args(exe: &Path, session: Option<&str>) -> Result<Vec<String>> {
    // 1行に1つずつ出すので、改行を含む場所は使えない
    if exe.to_string_lossy().contains(['\n', '\r']) {
        anyhow::bail!("garenne の場所に改行がある: {}", exe.display());
    }
    let mut out: Vec<String> = Vec::new();
    let mut trusted = Vec::new();
    for ev in EVENTS {
        let command = hook_command(exe, ev);
        // TOML の基本文字列として書く(JSON の文字列の書き方は、ここで使う範囲では TOML と同じ)
        let quoted = serde_json::to_string(&command)?;
        out.push("-c".into());
        out.push(format!(
            "hooks.{}=[{{hooks=[{{type=\"command\",command={quoted},timeout={}}}]}}]",
            ev.name, ev.timeout
        ));
        trusted.push(format!(
            "{}={{trusted_hash=\"{}\"}}",
            serde_json::to_string(&trust_key(ev))?,
            trusted_hash(ev, &command)
        ));
    }
    out.push("-c".into());
    out.push(format!("hooks.state={{{}}}", trusted.join(",")));
    if let Some(id) = session {
        // MCP の子には環境がそのまま渡らない。つなぎ先も渡し、試しの本体と普段の本体を混ぜない。
        let command = serde_json::to_string(exe)?;
        // 本体だけが落ちて立て直す場合にも、同じ持ち手と置き場を使う
        let vars = serde_json::to_string(&[
            crate::SESSION_ENV,
            "GARENNE_CORE_SOCK",
            "GARENNE_DATA_DIR",
            "GARENNE_PTY_SOCK",
            "GARENNE_SCREEN_SOCK",
            "GARENNE_PTY_BIN",
            "GARENNE_WORKTREES",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "CODEX_HOME",
        ])?;
        out.push("-c".into());
        out.push(format!(r#"mcp_servers.garenne={{command={command},args=["mcp"],env_vars={vars}}}"#));
        out.push("-c".into());
        out.push(format!("shell_environment_policy.set.{}={}", crate::SESSION_ENV, serde_json::to_string(id)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_the_path() {
        assert_eq!(
            hook_command(Path::new("/a b/it's/garenne"), &EVENTS[0]),
            r"'/a b/it'\''s/garenne' codex session-start"
        );
        assert_eq!(hook_command(Path::new("/g"), &EVENTS[4]), "'/g' codex hook stop");
    }

    #[test]
    fn hash_is_over_sorted_compact_json() {
        // 同じ形を手で並べた JSON の SHA-256 と一致する
        let cmd = "'/x/garenne' codex session-start";
        let text = r#"{"event_name":"session_start","hooks":[{"async":false,"command":"'/x/garenne' codex session-start","timeout":600,"type":"command"}]}"#;
        let want: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(trusted_hash(&EVENTS[0], cmd), format!("sha256:{want}"));
        let cmd = "'/x/garenne' codex hook stop";
        let text = r#"{"event_name":"stop","hooks":[{"async":false,"command":"'/x/garenne' codex hook stop","timeout":10,"type":"command"}]}"#;
        let want: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(trusted_hash(&EVENTS[4], cmd), format!("sha256:{want}"));
    }

    #[test]
    fn args_carry_every_hook_and_one_state() {
        let a = args(Path::new("/g"), Some("codex-1")).unwrap();
        for ev in EVENTS {
            assert!(a.iter().any(|x| x.starts_with(&format!("hooks.{}=[", ev.name))), "{}", ev.name);
        }
        let state: Vec<&String> = a.iter().filter(|x| x.starts_with("hooks.state=")).collect();
        assert_eq!(state.len(), 1);
        for ev in EVENTS {
            assert!(state[0].contains(&trust_key(ev)), "{}", ev.key);
        }
    }

    #[test]
    fn permission_msg_from_hook_input() {
        let v = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "rm -rf build\necho"}});
        assert_eq!(permission_msg(&v), "Bash: rm -rf build");
        assert_eq!(permission_msg(&serde_json::json!({"tool_name": "apply_patch"})), "apply_patch");
        assert_eq!(permission_msg(&serde_json::json!({})), "");
    }
}
