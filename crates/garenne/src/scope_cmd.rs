//! `garenne scope`:任せる範囲の表を見る・人が決める。

use anyhow::{Context, Result};
use clap::Subcommand;
use garenne::client;
use garenne::proto::Op;
use garenne::scope::{Level, NEVER, RULES, ScopeAct, ScopeView};
use std::path::Path;

#[derive(Subcommand)]
pub enum ScopeCmd {
    /// 設定(`$XDG_CONFIG_HOME/garenne/scope.toml`)に書いてある表にする(人だけ)。先に `garenne scope` で違いを見る
    Accept {
        /// `garenne scope` が違いと一緒に出した印
        mark: String,
    },
}

pub async fn run(sock: &Path, json: bool, cmd: Option<ScopeCmd>) -> Result<()> {
    let accepted = cmd.is_some();
    let act = match cmd {
        None => ScopeAct::Show,
        Some(ScopeCmd::Accept { mark }) => ScopeAct::Accept { mark },
    };
    let v = client::request(sock, Op::Scope { act }).await?.0.scope.context("本体が表を返さなかった")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    print(&v);
    if accepted {
        eprintln!("garenne: この表にした。変わったところは、メインエージェントと、動いているタスクリードに知らせる");
    }
    Ok(())
}

fn print(v: &ScopeView) {
    for l in Level::ALL {
        println!("{}", l.label());
        for r in RULES.iter().filter(|r| v.table.level(r.kind, None) == l) {
            let kept = if r.kept { "本体が守る" } else { "役が守る" };
            let fixed = if r.fixed { "・変えられない" } else { "" };
            println!("  {:<12}\t{}:{}({kept}{fixed})", r.kind.name(), r.name, r.what);
        }
        println!();
    }
    for (name, levels) in &v.table.repo {
        println!("{name} だけの決まり");
        for (k, l) in levels {
            println!("  {:<12}\t{} → {}", k.name(), k.rule().what, l.label());
        }
        println!();
    }
    println!("どの場合も、しない:{NEVER}");
    if v.reset {
        println!(
            "\n記録(scope.jsonl)に読めない行があり、人が最後に決めた表が分からないので、慎重にしている(上の表)。人がもう一度決めると戻る(決めるための印は、設定が読めれば下に出る)"
        );
    }
    if let Some(e) = &v.error {
        println!("\n設定を読めないので、いまの表のまま:{}", garenne_pty::visible_line(e));
    }
    if let Some(p) = &v.pending {
        println!("\n設定に、まだ決めていない表が書いてある。違うところ:");
        for c in &p.changes {
            println!("  {}", c.line());
        }
        println!("この表にするなら、人がセッションの外のターミナルで `garenne scope accept {}` を流す", p.mark);
    }
}
