use super::{Cmd, CodexCmd, CodexHookEvent};
use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, codex, visible};
use std::io::Read;
use std::path::Path;

pub(crate) async fn run(sock: &Path, data: &Path, cmd: &Cmd) -> Result<()> {
    match cmd {
        // 本体には頼まない(hook から速く終わるように)。失敗しても 0 で終わる
        Cmd::Status { state, kind, msg, title } => {
            use clap::ValueEnum;
            let state = garenne::status::State::from_str(state, true).ok();
            let kind = kind.as_deref().map(|k| garenne::status::BlockedKind::from_str(k, true).ok());
            use garenne::status::State::Blocked;
            let st = match (state, kind) {
                (Some(Blocked), Some(Some(k))) => {
                    Some(garenne::status::status(Blocked, Some(k), msg.as_deref(), title.as_deref()))
                }
                (Some(s), None) if s != Blocked => {
                    Some(garenne::status::status(s, None, msg.as_deref(), title.as_deref()))
                }
                _ => None,
            };
            // 違えば何もしない(セッションの端末に出さないよう、黙る)
            if let Some(st) = st {
                garenne::status::send(st).await;
            }
            Ok(())
        }
        Cmd::Codex { cmd: CodexCmd::Args } => {
            let session = client::caller_session();
            // Codex が立ってから hook の届け出で断られるより先に、ここで断る
            if let Some(id) = &session
                && !garenne::valid_session_id(id)
            {
                bail!("セッションの ID に使えない: {id:?}");
            }
            for a in codex::args(&std::env::current_exe()?, session.as_deref())? {
                println!("{a}");
            }
            Ok(())
        }
        Cmd::Codex { cmd: CodexCmd::Hook { event } } => {
            // 標準入力の JSON を読む(読めなくても状態は送る)。何も出力しない(PermissionRequest の出力は、
            // Codex に承認の答えとして読まれるので)
            // 読み終えるのを待つのは 1 秒まで(Codex が標準入力を閉じなくても、状態は送る)
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut raw = String::new();
                let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
                let _ = tx.send(raw);
            });
            let raw = rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap_or_default();
            let input: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            use garenne::status::{BlockedKind, State, status};
            let st = match event {
                CodexHookEvent::UserPromptSubmit | CodexHookEvent::PostToolUse => {
                    status(State::Working, None, None, None)
                }
                // Codex の自動の審査に回るものは、人を待っていない。何も送らない(並んで動く別の道具が人を待っていたら、
                // working で消さないように。待っていなければ、もう working になっている)
                CodexHookEvent::PermissionRequest => match codex::reviewer(&input) {
                    codex::Reviewer::Auto => return Ok(()),
                    codex::Reviewer::Person => {
                        let msg = codex::permission_msg(&input);
                        status(State::Blocked, Some(BlockedKind::Permission), Some(&msg), None)
                    }
                },
                CodexHookEvent::Stop | CodexHookEvent::Interrupt => status(State::Idle, None, None, None),
            };
            garenne::status::send(st).await;
            // 最初の頼みを受け取った(2回めからは、本体が何もしない)。頼みが1つだけのセッションでも届くように、道具が
            // 済んだとき・ターンが終わったときにも送る
            let begun =
                matches!(event, CodexHookEvent::UserPromptSubmit | CodexHookEvent::PostToolUse | CodexHookEvent::Stop);
            if begun && client::caller_session().is_some() {
                // ターンの終わりに、実際に使ったモデルを届ける(書いてなければ、届けない)
                if let (CodexHookEvent::Stop, Some(model)) = (&event, input["model"].as_str()) {
                    let tell = client::request(sock, Op::Model { model: model.into() });
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(500), tell).await;
                }
                let begun = client::request(sock, Op::Begun);
                // 本体が遅いあいだ、道具のたびに Codex を待たせないように短く切る(届かなければ、次の hook で届く)
                let _ = tokio::time::timeout(std::time::Duration::from_millis(500), begun).await;
            }
            // 窓口なら、人の送信に、本体が作った要約(送り手・種類・件数。本文は入れない)を添える。窓口かと、前に
            // 添えたあと新しく届いたかは、本体が決める。聞けなければ添えない(hook の失敗で Codex を止めないように)
            if matches!(event, CodexHookEvent::UserPromptSubmit)
                && client::caller_session().is_some()
                && let Ok(Ok((res, _))) =
                    tokio::time::timeout(std::time::Duration::from_secs(3), client::request(sock, Op::TakeSummary))
                        .await
                && let Some(text) = res.summary
            {
                let out = serde_json::json!({
                    "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": text }
                });
                println!("{out}");
                // 出せたあとで、渡したとする(出す前に期限が切れたら、次の送信で添え直す)
                if std::io::Write::flush(&mut std::io::stdout()).is_ok()
                    && let Some(st) = res.status
                {
                    let shown = client::request(sock, Op::SummaryShown { upto: st.arrived });
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), shown).await;
                }
            }
            Ok(())
        }
        Cmd::Remind => {
            let mut raw = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
            remind(sock, &serde_json::from_str(&raw).unwrap_or_default()).await;
            Ok(())
        }
        Cmd::Model => {
            let mut raw = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
            let input: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            // 届かなくても、次のターンの終わりに届く。Claude Code を待たせず、本体も立てない
            if let (Some(_), Some(model)) = (client::caller_session(), input["model"].as_str()) {
                let tell = client::request(sock, Op::Model { model: model.into() });
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), tell).await;
            }
            Ok(())
        }
        Cmd::AskStop => {
            // うまくいかなければ、止めずに通す(人への返事が出なくなるのを防ぐ)。本体も立てない
            if let Some(me) = client::caller_session()
                && let Some(out) = garenne::ask_stop::hook(sock, data, &me, garenne::ask_stop::input()).await
            {
                println!("{out}");
            }
            Ok(())
        }
        Cmd::Codex { cmd: CodexCmd::SessionStart } => {
            // hook の失敗で Codex を止めないよう、いつも 0 で終わる(うまくいかなければ知らせるだけ)
            if let Err(e) = codex_session_start(sock, data).await {
                eprintln!("garenne: Codex のスレッドを届け出られない: {}", visible(&format!("{e:#}")));
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}

/// SessionStart の hook の入力を見て、会話が圧縮されたか続きから始まったのなら、足し直す文を出す(標準出力が、そのまま文脈に入る)。
/// 聞けなければ、何も出さない(セッションを止めないように)
async fn remind(sock: &std::path::Path, input: &serde_json::Value) {
    let source = input.get("source").and_then(|v| v.as_str()).and_then(garenne::duties::Source::read);
    let (Some(source), Some(_)) = (source, client::caller_session()) else { return };
    let ask = client::request(sock, Op::Remind { source });
    match tokio::time::timeout(std::time::Duration::from_secs(5), ask).await {
        Ok(Ok((res, _))) => {
            if let Some(t) = res.text {
                println!("{}", visible(&t));
            }
        }
        Ok(Err(e)) => eprintln!("garenne: 決まりを足し直せない: {}", visible(&format!("{e:#}"))),
        Err(_) => eprintln!("garenne: 本体が答えないので、決まりを足し直せない"),
    }
}

/// Codex の SessionStart の hook:標準入力の JSON の session_id を、このセッションの Codex のスレッドとして届け出る
async fn codex_session_start(sock: &std::path::Path, data: &std::path::Path) -> Result<()> {
    // garenne のセッションでなければ何もしない(全体に入ってしまっても動かないように)
    if client::caller_session().is_none() {
        return Ok(());
    }
    let mut raw = String::new();
    std::io::stdin().take(1 << 20).read_to_string(&mut raw)?;
    let input: serde_json::Value = serde_json::from_str(&raw).context("hook の入力が読めない")?;
    let thread = input.get("session_id").and_then(|v| v.as_str()).context("hook の入力に session_id が無い")?;
    client::ensure_server(sock, data).await?;
    client::request(sock, Op::RegisterCodex { thread: thread.to_string() }).await?;
    remind(sock, &input).await;
    Ok(())
}
