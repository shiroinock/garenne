//! `garenne queue`:重い処理の順番待ち。

use super::QueueCmd;
use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::queue::{Job, JobView, QueueView, length};
use garenne::store::now_ms;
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
        print(&q);
    }
    Ok(())
}

/// `garenne queue` の出力
fn print(q: &QueueView) {
    let who = |j: &JobView| match (&j.title, j.role, &j.job.by) {
        (Some(t), ..) => format!("タスク「{}」", garenne::visible_line(t)),
        (None, Some(garenne::session::Role::Desk), _) => "メインエージェント".into(),
        (None, _, Some(_)) => "タスクの外のセッション".into(),
        (None, _, None) => "人".into(),
    };
    let what = |j: &JobView| {
        let cmd = garenne::visible_line(&j.job.cmd);
        let cut: String = cmd.chars().take(100).collect();
        if cut.len() < cmd.len() { format!("{cut}…") } else { cut }
    };
    let now = now_ms();
    let since = |at: u64| length(now.saturating_sub(at));
    let ends = |j: &JobView| match j.ends_ms {
        Some(at) => format!("{}ごろ終わる", garenne::routine::clock_label(at)),
        None if j.usual_ms.is_some() && j.job.started_ms.is_some() => "いつもより長い".into(),
        None => "終わりは分からない".into(),
    };
    println!(
        "動いているもの({}。重いものは {} つ、軽いものは {} つ、重いものと並べる短いものは {} つまで)",
        q.running.len(),
        q.heavy,
        q.light,
        q.short
    );
    let weight = |j: &Job| match (j.aside, j.short) {
        (true, _) => "短い(並べて流す)",
        (false, true) => "短い",
        _ => j.weight.label(),
    };
    for j in &q.running {
        let usual = j.usual_ms.map(|ms| format!("(いつもは{})", length(ms))).unwrap_or_default();
        let ran = since(j.job.started_ms.unwrap_or(now));
        let at = j.job.sent.as_ref().map(|s| format!("@{}", garenne::visible_line(&s.at))).unwrap_or_default();
        println!("  {}{at}\t{ran}{usual}\t{}\t{}\t{}", weight(&j.job), ends(j), who(j), what(j));
    }
    println!("待っているもの({}。流す順)", q.waiting.len());
    for j in &q.waiting {
        let eta = j.eta_ms.map(|ms| format!("(あと{}くらい)", length(ms))).unwrap_or_default();
        let kind = format!("{}・{}", weight(&j.job), j.job.priority.label());
        println!("  {kind}\t{}待った{eta}\t{}\t{}\t{}", since(j.job.queued_ms), ends(j), who(j), what(j));
        if let Some(why) = &j.hold {
            println!("    流せる先が無い:{}", garenne::visible_line(why));
        }
    }
    if let Some(w) = &q.warning {
        eprintln!("garenne: 注意:{}", garenne::visible(w));
    }
}
