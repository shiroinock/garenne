//! `garenne queue`:重い処理の順番待ち。

use super::QueueCmd;
use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, visible};
use std::path::Path;

pub(crate) async fn run(sock: &Path, data: &Path, cmd: &QueueCmd) -> Result<()> {
    match cmd {
        QueueCmd::Run { weight, priority, alone, at, argv } => {
            if *alone && *weight == garenne::queue::Weight::Light {
                bail!("--alone は、重いもの(--weight heavy)にだけ付けられる");
            }
            // 読めない設定のわけは、列に並んでから `garenne queue` に出す
            if let (Some(at), Ok(all)) = (at, garenne::places::load()) {
                match all.iter().find(|p| p.name == *at).map(|p| &p.connect) {
                    None => bail!("{} という実行先は、places.toml に無い", visible(at)),
                    Some(garenne::places::Connect::Handoff) => {
                        bail!("{} では、コマンドを流せない(仕事だけを任せる先)", visible(at))
                    }
                    _ => {}
                }
            }
            let ask = garenne::queue::Ask {
                argv: argv.clone(),
                weight: *weight,
                priority: *priority,
                alone: *alone,
                at: at.clone(),
            };
            return garenne::queue::run(sock, data, ask).await;
        }
    }
}

pub(crate) async fn show(sock: &Path, json: bool) -> Result<()> {
    let (res, _) = client::request(sock, Op::Queue).await?;
    let q = res.queue.context("本体が列の様子を返さなかった")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&q)?);
    } else {
        garenne::queue::print(&q);
    }
    Ok(())
}
