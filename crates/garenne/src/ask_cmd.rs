//! `garenne ask`・`asks`・`answer`・`request-review`:人に聞くことと、その答え。

use super::task_request::task_act;
use super::text_arg::text_of;
use super::ticket_cmd::print_link;
use super::{AskCmd, Cmd};
use anyhow::{Context, Result, bail};
use garenne::ask::Of;
use garenne::proto::{MAX_BODY, Op};
use garenne::{client, visible};
use std::path::Path;

pub(crate) async fn run(sock: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Asks { task, json } => {
            if let Some(id) = &task {
                client::lookup(sock, Op::Task { id: id.clone() }).await?;
            }
            let (res, _) = client::request(sock, Op::Asks).await?;
            let mut asks = res.asks.unwrap_or_default();
            asks.retain(|a| task.is_none() || a.task == task);
            let quiet = res.quiet.unwrap_or_default();
            let quiet: Vec<_> = quiet.into_iter().filter(|q| task.is_none() || q.ask.task == task).collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&asks)?);
            } else {
                print_asks(&asks);
                if !quiet.is_empty() {
                    println!("まだ人に出していないこと:");
                }
                for q in &quiet {
                    println!("「{}」を待っている", visible(&q.why));
                    print_asks(std::slice::from_ref(&q.ask));
                }
            }
            Ok(())
        }
        Cmd::Ask { cmd: Some(AskCmd::Permit { draft, ticket, show }), .. } => {
            let op = match show {
                Some(ask) => Op::ShowPermits { ask },
                None => Op::AskPermit { draft: draft.into(), ticket: ticket.clone() },
            };
            let (res, _) = client::request(sock, op).await?;
            print_link(&res, ticket.as_deref());
            println!("{}", visible(&res.text.context("本体が、質問の文を返さなかった")?));
            for a in res.asks.unwrap_or_default() {
                // 前の版の本体は、新しい欄を読まずに捨てる
                if a.brief.is_none() {
                    eprintln!(
                        "garenne: 本体が前の版なので、課題は、人に見えない。返事に書き足すか、本体が新しくなってから聞き直す"
                    );
                }
                eprintln!(
                    "garenne: 許しの質問 {id}。上の文を、そのまま返事に貼る。画面で答えれば通知で届く。口で答えをもらったら `garenne answer {id} <yes か no。文なら other \"…\"> --human \"<言われたこと>\"`、出し直すなら `garenne ask permit --show {id}`、要らなくなったら `garenne ask --withdraw {id}`",
                    id = a.id
                );
            }
            Ok(())
        }
        Cmd::Ask { withdraw: Some(ask), .. } => {
            client::request(sock, Op::Withdraw { ask }).await?;
            Ok(())
        }
        Cmd::Ask { question, options, choices, background, detail, blocks, ticket, .. } => {
            if !choices.is_empty() {
                bail!(
                    "`--choice` は、`--option <案> <効果(選ぶと起きること。困ることも)>` に変わった。案ごとに書き直す"
                );
            }
            // clap が2つずつに決めている
            let (choices, effects): (Vec<String>, Vec<String>) =
                options.chunks(2).map(|p| (p[0].clone(), p[1].clone())).unzip();
            let background = text_of(background, "背景", MAX_BODY)?;
            let wanted = ticket.clone();
            let stops = blocks.clone();
            let told = (Vec::clone(&effects), detail.clone());
            let op = Op::Ask {
                question: question.unwrap_or_default(),
                background,
                detail,
                blocks,
                choices,
                effects,
                ticket,
            };
            let (res, _) = client::request(sock, op).await?;
            print_link(&res, wanted.as_deref());
            let a = res.asks.and_then(|mut v| v.pop()).context("本体が聞いたことを返さなかった")?;
            println!("{}", a.id);
            let how = if res.role == Some(garenne::session::Role::Desk) {
                "人が画面で答えれば、Claude Code のメインエージェントには答えが届く(ターンを終えて待ってよい)。Codex のメインエージェントは、人が次に話しかけたときに `garenne inbox` で読む"
            } else {
                "答えは通知で届く(待つあいだにできることが無ければ、ターンを終えてよい)"
            };
            eprintln!(
                "garenne: 人に聞いた。{how}。口で答えをもらったら `garenne answer {} <選ぶもの> --human \"<言われたこと>\"`、要らなくなったら `garenne ask --withdraw {}`",
                a.id, a.id
            );
            if !client::effects_shown(&a, &told.0, told.1.as_deref()) {
                eprintln!(
                    "garenne: 本体が前の版なので、案ごとの効果とくわしいことは、人に見えない(背景に書いて聞き直すか、本体が新しくなってから聞く)"
                );
            }
            if let Some(blocks) = stops {
                // 前の版の本体は、止まるものを読まずに捨てる
                match client::blocks_shown(&a, &blocks) {
                    true => eprintln!("garenne: 止まるもののほかは、答えを待たずに進める"),
                    false => eprintln!(
                        "garenne: 本体が前の版なので、止まるものは人に見えない(背景に書いて聞き直すか、本体が新しくなってから聞く)。ほかは、答えを待たずに進める"
                    ),
                }
            }
            Ok(())
        }
        Cmd::RequestReview { question, intent, why, instead, look, print, ticket } => {
            // clap が2つずつに決めている
            let pairs = |v: Vec<String>| v.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect();
            let draft = garenne::request::Draft { question, intent, why, instead: pairs(instead), look: pairs(look) };
            // 形を見るだけのときは、記録しない
            let wanted = ticket.clone().filter(|_| !print);
            let (res, _) = client::request(sock, Op::RequestReview { draft, print, ticket }).await?;
            print_link(&res, wanted.as_deref());
            if let Some(t) = res.text {
                print!("{}", visible(&t));
                return Ok(());
            }
            let a = res.asks.and_then(|mut v| v.pop()).context("本体が頼んだものを返さなかった")?;
            println!("{}", a.id);
            eprintln!(
                "garenne: 人にレビューを頼んだ。答えは通知で届く(待つあいだにできることが無ければ、ターンを終えてよい)。見せたのは今の commit まで。進めたら、もう一度頼む(前のものは本体が取り下げる)。口で答えをもらったら `garenne answer {} <ok か fix> --human \"<言われたこと>\"`",
                a.id
            );
            Ok(())
        }
        Cmd::Answer { ask, choice, text, human } if garenne::ask::of(&ask) == Some(Of::Question) => {
            client::request(sock, Op::Reply { ask, choice, text, said: human }).await?;
            eprintln!("garenne: 答えた");
            Ok(())
        }
        Cmd::Answer { ask, choice, text, human } => {
            let Some(Of::Task(id)) = garenne::ask::of(&ask) else {
                bail!("聞かれたことの ID でない: {ask:?}(garenne asks で見る)")
            };
            let id = id.to_string();
            // 本体も断るが、まだ立て直していない前の版の本体は、人の言葉無しでも捨ててしまうので、ここでも断る
            if choice == garenne::ask::DISCARD && human.as_ref().is_none_or(|h| h.trim().is_empty()) {
                bail!("{}", garenne::ask::human_decides(&ask, &choice));
            }
            let act = garenne::proto::TaskAct::Reply { ask: ask.clone(), choice, text, said: human };
            let t = task_act(sock, id, act).await?;
            if let Some(a) = t.answers.iter().rev().find(|a| a.ask == ask) {
                eprintln!("garenne: 答えた: {} → {}", visible(&a.question), visible(&a.label));
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}

pub(crate) fn print_asks(asks: &[garenne::ask::Ask]) {
    for a in asks {
        let title = a.title.as_ref().map(|t| format!("「{}」", visible(t))).unwrap_or_default();
        let from = a.from.as_ref().map(|f| format!("({f} から)")).unwrap_or_default();
        println!("{}\t{}{title}{from}", a.id, visible(&a.question));
        for l in a.brief.as_ref().or(a.background.as_ref()).iter().flat_map(|b| b.lines()) {
            println!("  {}", visible(l));
        }
        if let Some(d) = &a.detail {
            println!("  くわしく:");
            d.lines().for_each(|l| println!("    {}", visible(l)));
        }
        if a.human {
            println!("  人が決める(画面で答えるか、人に言われたことを --human に添えて答える)");
        }
        if a.stuck {
            println!("  タスクリードだけでは片付かないので、人にも出している(直せたら、タスクリードも答えられる)");
        }
        for c in &a.choices {
            let text = c.text.as_ref().map(|t| format!(" <{}>", visible(t))).unwrap_or_default();
            let human = if a.needs_human(&c.key) && !a.human { "(人が決める。--human が要る)" } else { "" };
            let effect = c.effect.as_ref().map(|e| format!(":{}", visible(e))).unwrap_or_default();
            println!("  - {}{text}\t{}{effect}{human}", c.key, visible(&c.label));
        }
    }
}
