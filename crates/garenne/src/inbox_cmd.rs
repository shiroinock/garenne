use super::text_arg::text_of;
use super::ticket_cmd::print_link;
use super::{Cmd, TurnEvent};
use anyhow::{Context, Result, bail};
use garenne::proto::{Kind, MAX_BODY, Op, Status};
use garenne::{client, visible};
use std::io::Read;
use std::path::Path;
use tokio::io::AsyncBufReadExt;

pub(crate) async fn run(sock: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Notify { to, to_role, up, kind, ticket, body } => {
            let body = if body.is_empty() { "-".to_string() } else { body.join(" ") };
            let body = text_of(Some(body), "本文", MAX_BODY)?.unwrap_or_default();
            client::check_notice(&body)?;
            let wanted = ticket.clone();
            let op = match (to, to_role) {
                (Some(to), _) => Op::Notify { to, kind, body, answer: None, ticket, about: None, once: None },
                (None, Some(role)) => Op::NotifyRole { role, kind, body, ticket },
                (None, None) if up => Op::NotifyUp { kind, body, ticket },
                (None, None) => unreachable!(),
            };
            let (res, _) = client::request(sock, op).await?;
            print_link(&res, wanted.as_deref());
            if let Some(s) = res.stage {
                eprintln!("garenne: 通知は置いたが、相手は{}。読まれるのは、始まってから", s.text());
            }
            // 役で宛てたとき・上に送ったときは、どのセッションに置いたかを出す
            if let Some(id) = res.session {
                println!("{id}");
            }
            Ok(())
        }
        Cmd::Inbox { follow: true, session, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, mut rd) = client::request(sock, Op::Follow { session }).await?;
            print_status(&res.status.context("本体が状態を返さなかった")?)?;
            let mut line = String::new();
            loop {
                line.clear();
                if rd.read_line(&mut line).await? == 0 {
                    bail!("本体が切った");
                }
                let st: Status = serde_json::from_str(&line).context("本体の状態が読めない")?;
                print_status(&st)?;
            }
        }
        Cmd::Inbox { peek: true, session, json, max_bytes, from, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, _) = client::request(sock, Op::Peek { session }).await?;
            let mut notices = res.notices.unwrap_or_default();
            if let Some(from) = from {
                notices.retain(|n| n.seq >= from);
            }
            if let Some(max) = max_bytes {
                let mut total = 0;
                let keep = notices
                    .iter()
                    .take_while(|n| {
                        total += n.body.len();
                        total <= max
                    })
                    .count()
                    .max(1);
                notices.truncate(keep);
                // 1件目がそれだけで上限を超えるときは、本文を切り、切ったことを本文に書く(出力が大きすぎて、受け手が
                // 読めなくならないように)
                if let Some(n) = notices.first_mut()
                    && n.body.len() > max
                {
                    let whole = n.body.len();
                    let mut cut = max;
                    while !n.body.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    n.body.truncate(cut);
                    n.cut = true;
                    n.body.push_str(&format!("\n…(長いので {cut} バイトで切った。元は {whole} バイト)"));
                }
            }
            print_notices(&notices, json, false)
        }
        Cmd::Inbox { summary: true, session, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, _) = client::request(sock, Op::Peek { session }).await?;
            let notices = res.notices.unwrap_or_default();
            let out = serde_json::json!({
                "role": res.role,
                "arrived": res.status.as_ref().map(|s| s.arrived),
                "unread": notices.len(),
                "text": garenne::proto::summarize(&notices),
            });
            println!("{out}");
            Ok(())
        }
        Cmd::Inbox { ack: Some(upto), .. } => {
            client::request(sock, Op::Ack { upto }).await?;
            Ok(())
        }
        Cmd::Inbox { shown, .. } if !shown.is_empty() => {
            client::request(sock, Op::Shown { seqs: shown }).await?;
            Ok(())
        }
        Cmd::Inbox { given, .. } if !given.is_empty() => {
            client::request(sock, Op::Given { seqs: given }).await?;
            Ok(())
        }
        Cmd::Inbox { session: Some(_), .. } => bail!("--session は --follow・--peek・--summary と使う"),
        Cmd::Inbox { json, .. } => {
            let (res, _) = client::request(sock, Op::Inbox).await?;
            // もう済みにしたので、見せられなかったのに通ったとはしない
            garenne_pty::fail_if_stdout_closes();
            print_notices(&res.notices.unwrap_or_default(), json, true)
        }
        Cmd::Conversation { id } => {
            client::request(sock, Op::Conversation { conversation: id }).await?;
            Ok(())
        }
        Cmd::Subagents => {
            let report = serde_json::from_reader(std::io::stdin().take(MAX_BODY as u64))
                .context("副エージェントの一覧が読めない")?;
            client::request(sock, Op::Subagents { report }).await?;
            Ok(())
        }
        Cmd::Turn { event } => {
            let op = match event {
                TurnEvent::Interrupted => Op::Interrupted,
                TurnEvent::HumanLine => Op::HumanLine,
                TurnEvent::Begun => Op::Begun,
            };
            client::request(sock, op).await?;
            Ok(())
        }
        _ => unreachable!(),
    }
}

/// 通知を出す。`marked` は、読んだところまでを済んだとしたか
fn print_notices(notices: &[garenne::proto::Notice], json: bool, marked: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(notices)?);
    } else if notices.is_empty() {
        println!("済んでいない通知は無い。");
    } else {
        let note = if marked { "ここまでを済んだとした" } else { "済んだことにはしていない" };
        println!("通知 {} 件({note})", notices.len());
        for n in notices {
            println!("\n--- #{} {} から({}) ---", n.seq, n.from, kind_name(n.kind));
            // 本文の行には印を付ける(本文の中に見出しに似た行を書いて、別の知らせに見せかけられないように)
            for l in visible(n.body.trim_end()).lines() {
                println!("│ {l}");
            }
        }
    }
    Ok(())
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Info => "通知",
        Kind::Report => "報告",
        Kind::Question => "質問",
    }
}

fn print_status(st: &Status) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(st)?)?;
    out.flush()?;
    Ok(())
}
