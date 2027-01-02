//! `garenne since`:人がまだ読んでいない出来事。

use super::Cmd;
use anyhow::{Context, Result};
use garenne::client;
use garenne::proto::Op;
use std::path::Path;

pub(crate) async fn run(sock: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Since { task, open, read, read_to, unread_from, count, json } => {
            use garenne::since::{self, MarkAct, Since};
            let ask = async |act| -> Result<Since> {
                let (res, _) = client::request(sock, Op::Since { act, task: task.clone() }).await?;
                res.since.context("本体が、読んでいない出来事を返さなかった")
            };
            let act = match (read_to, unread_from, read) {
                (_, Some(key), _) => Some(MarkAct::UnreadFrom { key }),
                (Some(to), ..) => Some(MarkAct::Rows { names: vec![to], upto: true }),
                // いま出ているものの全部(頼むあいだに起きたものは、残る)
                (.., Some(names)) if names.is_empty() => {
                    Some(MarkAct::Read { keys: ask(None).await?.unread.into_iter().map(|e| e.key).collect() })
                }
                (.., Some(names)) => Some(MarkAct::Rows { names, upto: false }),
                _ => None,
            };
            let s = ask(act).await?;
            if let Some(k) = &s.undo {
                eprintln!(
                    "garenne: 読んだとした。戻すなら `garenne since --unread-from {k}`(その出来事から後の全部が、読んでいないことに戻る)"
                );
            }
            if count {
                s.unknown
                    .iter()
                    .for_each(|u| eprintln!("garenne: 読めない記録(数に入っていない): {}", garenne::visible_line(u)));
                println!("{}", s.unread.len());
            } else if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                since::print(&s, task.as_deref(), open);
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}
