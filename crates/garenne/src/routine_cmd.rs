//! `garenne routine` の CLI

use anyhow::Result;
use clap::Subcommand;
use garenne::proto::Op;
use garenne::routine::{RoutineAct, RoutineView, time_label};
use garenne::{client, visible, visible_line};
use std::path::Path;

#[derive(Subcommand)]
pub enum RoutineCmd {
    /// オンにする(人だけ)。今の設定の中身を記録し、中身が変わったら本体がオフに戻す
    On { name: String },
    /// オフにする
    Off { name: String },
    /// 今すぐ1回流す:チケットを1枚書いて、その ID を出す(人だけ。オフのままでも流せる)
    Run { name: String },
}

pub async fn run(sock: &Path, json: bool, cmd: Option<RoutineCmd>) -> Result<()> {
    let act = match &cmd {
        None => RoutineAct::List,
        Some(RoutineCmd::On { name }) => RoutineAct::On { name: name.clone(), seen: None },
        Some(RoutineCmd::Off { name }) => RoutineAct::Off { name: name.clone() },
        Some(RoutineCmd::Run { name }) => RoutineAct::Run { name: name.clone() },
    };
    let res = client::request(sock, Op::Routine { act }).await?.0;
    let list = res.routines.unwrap_or_default();
    match cmd {
        None if json => println!("{}", serde_json::to_string_pretty(&list)?),
        None => {
            if list.is_empty() {
                eprintln!("garenne: routine が無い(設定の置き場の routines/<名前>.toml に書く)");
            }
            list.iter().for_each(print);
        }
        // 何をオンにしたかを、人が見て確かめられるように、頼む中身も出す
        Some(RoutineCmd::On { .. }) => {
            for r in &list {
                print(r);
                if let Some(c) = &r.config {
                    println!("  頼む中身:");
                    c.goal.lines().for_each(|l| println!("    {}", visible(l)));
                }
            }
        }
        Some(RoutineCmd::Off { .. }) => {}
        Some(RoutineCmd::Run { .. }) => {
            res.tickets.unwrap_or_default().iter().for_each(|t| println!("{}", t.id));
        }
    }
    Ok(())
}

fn print(r: &RoutineView) {
    let title = r.config.as_ref().map(|c| format!("「{}」", visible_line(&c.title))).unwrap_or_default();
    println!("{}{title}\t{}", visible_line(&r.name), if r.on { "オン" } else { "オフ" });
    if let Some(e) = &r.error {
        println!("  読めない: {}", visible_line(e));
    }
    if let Some(c) = &r.config {
        println!("  いつ: {}(リポジトリ {})", c.when.label(), visible_line(&c.repo));
    }
    if let Some(s) = r.config.as_ref().and_then(|c| c.spare.as_ref()) {
        println!("  条件: {}", s.label());
    }
    if let Some(ms) = r.next_ms {
        println!("  次: {}", time_label(ms));
    }
    if let Some(w) = r.off_why.as_ref().filter(|_| r.error.is_none()) {
        println!("  本体がオフに戻した: {}", visible_line(w));
    }
    if let Some(t) = &r.last {
        println!("  前の回: {}\t{}\t{}", time_label(t.created_ms), t.state.label(), t.id);
    }
    if let Some(s) = &r.skipped {
        println!("  飛ばした: {}\t{}", time_label(s.at_ms), visible_line(&s.why));
    }
}
