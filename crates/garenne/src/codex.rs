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
//!
//! - `app_server` — `codex app-server` とのやり取り(キューの一覧と削除・使用量)

pub mod app_server;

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

/// Codex が立ち上がりに「このフォルダを信用しますか」と聞いて止まるなら、聞かれるフォルダ。設定(`config.toml` の `projects`)を
/// 読むだけで、書かない(信用するのは人)。`dirs` は、作業フォルダ・ワークツリーの頭・元のリポジトリの順で、Codex と同じく、
/// 初めに見つかったもので決める(0.180.0 の `tui/src/config_update.rs` の `read_remote_project_trust`。`untrusted` と
/// 書いてあっても、手元では聞く)。設定が無いか読めなければ、分からないので None
pub fn untrusted<'a>(home: &Path, dirs: &[&'a Path]) -> Option<&'a Path> {
    let config: toml::Table = toml::from_str(&std::fs::read_to_string(home.join("config.toml")).ok()?).ok()?;
    let projects = config.get("projects").and_then(|p| p.as_table());
    let level = |p: &Path| projects?.get(p.to_str()?)?.get("trust_level")?.as_str();
    let known = dirs.iter().find_map(|d| {
        let real = std::fs::canonicalize(d).ok();
        Some((*d, real.as_deref().and_then(level).or_else(|| level(d))?))
    });
    match known {
        Some((_, "trusted")) => None,
        Some((d, _)) => Some(d),
        None => dirs.last().copied(),
    }
}

/// Codex への声かけの文面。本体が決めたセッションの ID と、この本体のソケットとデータの置き場を入れる
/// (Codex がシェルの環境を `include_only` などで絞って、これらの変数が落ちても、声かけを出した本体の知らせを
/// 読めるように)。garenne も絶対パスで書く(Codex のシェルはログインシェルで PATH を作り直すので、
/// 本体が子の PATH の頭に置いた garenne が消える)。ほかのセッションが書いた文は入れない
pub fn nudge(session: &str, sock: &str, data: &str, exe: &str) -> String {
    format!(
        "本体から通知が届いた。`{}={session} GARENNE_CORE_SOCK={} GARENNE_DATA_DIR={} {} inbox` で読む。",
        crate::SESSION_ENV,
        quote(sock),
        quote(data),
        quote(exe)
    )
}

/// シェルの1つの語になるように、引用符で囲む
fn quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

/// `text` の全体が、この本体(`sock`・`data`)がセッション `session` に積んだ声かけの文面([`nudge`])か。前のバージョンが積んだものも
/// 当たるように、garenne の場所だけは、どの絶対パスでもよい。人が引用して書き足した文には当たらない
pub fn is_nudge(text: &str, session: &str, sock: &str, data: &str) -> bool {
    let ours = nudge(session, sock, data, "\0");
    let (head, tail) = ours.split_once('\0').expect("garenne の場所が1つある");
    // 「知らせ」は、2026-12-31 より前の文面
    [head.to_string(), head.replacen("通知", "知らせ", 1)].iter().any(|head| {
        let exe = text.strip_prefix(head.as_str()).and_then(|t| t.strip_suffix(tail));
        // 引用符やバッククォートや改行があれば、場所のほかに何かが書いてある
        exe.is_some_and(|e| e.starts_with('/') && !e.contains(|c: char| c == '\'' || c == '`' || c.is_control()))
    })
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

/// 権限の要る操作を、だれが審査するか
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reviewer {
    Person,
    /// Codex の自動の審査(`approvals_reviewer = "auto_review"`)
    Auto,
}

/// PermissionRequest の hook の入力から、だれが審査するか。hook は審査の前に来て、入力に審査する側は入っていないので
/// (0.180.0 で確かめた)、Codex が会話の記録(`transcript_path`)に書く、そのターンに効いている設定を読む。分からなければ人とする
/// (人を待っているのに黙っているより、待っていないのに言うほうがよい)。`config.toml` は、立てたときの指定やプロファイルで
/// 変わっていることがあるので、代わりにしない
pub fn reviewer(input: &serde_json::Value) -> Reviewer {
    // MCP の道具は、サーバーや道具ごとに審査する側を変えられ、それは会話の記録に出ない
    if input["tool_name"].as_str().is_none_or(|t| t.starts_with("mcp__")) {
        return Reviewer::Person;
    }
    let (Some(path), Some(turn)) = (input["transcript_path"].as_str(), input["turn_id"].as_str()) else {
        return Reviewer::Person;
    };
    if auto_in(Path::new(path), turn) == Some(true) { Reviewer::Auto } else { Reviewer::Person }
}

/// 設定 `v` で、権限の要る操作が自動の審査に回るか。`approvals_reviewer` のほかに、承認の方針も要る(`untrusted` などでは、
/// 自動の審査を指していても、人に聞く)
fn is_auto(v: &serde_json::Value) -> bool {
    // 前の名前(guardian_subagent)も、同じ自動の審査
    let reviewer = matches!(v["approvals_reviewer"].as_str(), Some("auto_review" | "guardian_subagent"));
    let policy = &v["approval_policy"];
    reviewer && (policy == "on-request" || policy["granular"].is_object())
}

/// 会話の記録の、終わりから読む長さ。hook は 10 秒で切られ、Codex はそのあいだ待つので、長い会話を全部は読まない
const TAIL: u64 = 32 << 20;

/// 会話の記録から、ターン `turn` の操作が自動の審査に回るか。そのターンの設定(`turn_context`)と、そのあとの設定の変更
/// (`thread_settings_applied`)の、どれか1つでも人なら人とする(途中の変更が、いまのターンから効くかは分からないので)。
/// そのターンの設定が、終わりの [`TAIL`] の中に無ければ、分からない。会話の中身は読み解かない
fn auto_in(path: &Path, turn: &str) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let from = file.metadata().ok()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail).ok()?;
    let key = b"\"approvals_reviewer\"";
    let mut auto = None;
    // 途中から読んだ1行めは、JSON として読めないので飛ぶ
    for line in tail.split(|b| *b == b'\n').filter(|l| l.windows(key.len()).any(|w| w == key)) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else { continue };
        let p = &v["payload"];
        match (v["type"].as_str(), p["type"].as_str()) {
            (Some("turn_context"), _) if p["turn_id"] == turn => auto = Some(auto.unwrap_or(true) && is_auto(p)),
            (Some("event_msg"), Some("thread_settings_applied")) => {
                auto = auto.map(|a| a && is_auto(&p["thread_settings"]));
            }
            _ => {}
        }
    }
    auto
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
    fn an_automatic_review_is_not_waiting_for_a_person() {
        let d = std::env::temp_dir().join(format!("garenne-reviewer-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("rollout.jsonl");
        let input = json!({"transcript_path": log, "turn_id": "t2", "tool_name": "Bash"});
        let with = |r: &str, policy: serde_json::Value| json!({"approvals_reviewer": r, "approval_policy": policy});
        let turn = |id: &str, mut set: serde_json::Value| {
            set["turn_id"] = id.into();
            json!({"type": "turn_context", "payload": set})
        };
        let change = |set: serde_json::Value| json!({"type": "event_msg", "payload": {"type": "thread_settings_applied", "thread_settings": set}});
        let (auto, person) = (with("auto_review", "on-request".into()), with("user", "on-request".into()));
        // 会話の中に、設定らしい文があっても数えない
        let talk = json!({"type": "response_item", "payload": {"text": "\"approvals_reviewer\"", "approvals_reviewer": "user"}});
        let said = |lines: &[serde_json::Value]| {
            std::fs::write(&log, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            reviewer(&input)
        };
        let (a, p) = (Reviewer::Auto, Reviewer::Person);
        assert_eq!(
            said(&[turn("t1", person.clone()), change(auto.clone()), turn("t2", auto.clone()), talk.clone()]),
            a
        );
        // ターンの途中の変更は、いまのターンに効くか分からないので、どちらかが人なら人
        assert_eq!(said(&[turn("t2", person.clone()), change(auto.clone())]), p);
        assert_eq!(said(&[turn("t2", auto.clone()), change(person.clone()), talk]), p);
        // 自動の審査を指していても、承認の方針によっては、人に聞く
        assert_eq!(said(&[turn("t2", with("auto_review", "untrusted".into()))]), p);
        assert_eq!(said(&[turn("t2", with("auto_review", json!({"granular": {"rules": true}})))]), a);
        // 途中で人に変えたあと、同じターンの設定がもう一度書かれても、人のまま
        assert_eq!(said(&[turn("t2", auto.clone()), change(person), turn("t2", auto.clone())]), p);
        // このターンの設定がまだ無ければ、前のターンのものでは決めない
        assert_eq!(said(&[turn("t1", auto)]), p);
        // MCP の道具は、道具ごとの設定が分からないので人
        said(&[turn("t2", with("auto_review", "on-request".into()))]);
        assert_eq!(reviewer(&input), a);
        assert_eq!(reviewer(&json!({"transcript_path": log, "turn_id": "t2", "tool_name": "mcp__x__y"})), p);
        // 記録や入力が読めなければ人
        std::fs::remove_file(&log).unwrap();
        assert_eq!(reviewer(&input), p);
        assert_eq!(reviewer(&serde_json::Value::Null), p);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_folder_codex_would_ask_about() {
        let d = std::env::temp_dir().join(format!("garenne-trust-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (cwd, top, root) = (Path::new("/w/slot-1/sub"), Path::new("/w/slot-1"), Path::new("/w/repo"));
        let ask = |config: &str| {
            std::fs::write(d.join("config.toml"), config).unwrap();
            untrusted(&d, &[cwd, top, root])
        };
        let table = |p: &str, level: &str| format!("[projects.\"{p}\"]\ntrust_level = \"{level}\"\n");
        assert_eq!(ask("model = \"x\"\n"), Some(root));
        for p in ["/w/repo", "/w/slot-1", "/w/slot-1/sub"] {
            assert_eq!(ask(&table(p, "trusted")), None, "{p}");
        }
        assert_eq!(ask(&table("/w/repo", "untrusted")), Some(root));
        // 上のフォルダを信用していても、下までは広がらない
        assert_eq!(ask(&table("/w", "trusted")), Some(root));
        // 近いほうで決まり、聞かれるのも、そのフォルダ
        assert_eq!(ask(&(table("/w/slot-1", "untrusted") + &table("/w/repo", "trusted"))), Some(top));
        // 読めない・無いなら、分からない
        assert_eq!(ask("[["), None);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(untrusted(&d, &[cwd, top, root]), None);
    }

    #[test]
    fn only_a_nudge_to_the_same_session_is_a_nudge() {
        let now = nudge("lead-a", "/it's/core.sock", "/d", "/g/garenne");
        let is = |text: &str| is_nudge(text, "lead-a", "/it's/core.sock", "/d");
        assert!(is(&now) && is(&now.replace("通知", "知らせ")));
        assert!(is(&nudge("lead-a", "/it's/core.sock", "/d", "/nix/store/old/garenne")));
        for id in ["lead", "lead-a2", "ead-a"] {
            assert!(!is_nudge(&now, id, "/it's/core.sock", "/d"), "{id}");
        }
        // 別の garenne のもの
        assert!(!is_nudge(&now, "lead-a", "/other.sock", "/d") && !is_nudge(&now, "lead-a", "/it's/core.sock", "/d2"));
        // 人が、文の前後や、2つの引用のあいだに書き足したもの
        for text in [
            format!("{now}\n終わったら報告して"),
            format!("次のとおりに: {now}"),
            format!("{now}調べて{now}"),
            format!("{now}\n調べて\n{now}"),
        ] {
            assert!(!is(&text), "{text}");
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
