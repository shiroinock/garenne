use super::DecisionCmd;
use super::task_request::task_id;
use super::text_arg::text_of;
use anyhow::{Context, Result};
use garenne::proto::{MAX_BODY, Op};
use garenne::{client, visible};

pub(crate) async fn decision_cmd(sock: &std::path::Path, cmd: DecisionCmd) -> Result<()> {
    match cmd {
        DecisionCmd::Add { title, body, task, scope } => {
            let body = text_of(body, "理由", MAX_BODY)?;
            let op = Op::Decide { task: task_id(sock, task).await?, title, body, scope };
            let (res, _) = client::request(sock, op).await?;
            let d = res.decisions.and_then(|v| v.into_iter().next()).context("本体が決定を返さなかった")?;
            if scope.is_some() && d.decision.scope.is_none() {
                eprintln!("garenne: 本体が前の版なので、任せる範囲の表のどれに当たるかは記録していない");
            }
            println!("{}", d.decision.id);
            Ok(())
        }
        DecisionCmd::List { project, task, grep, json } => {
            let (res, _) = client::request(sock, Op::Decisions { project, task, grep }).await?;
            let list = res.decisions.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for d in &list {
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        d.decision.id,
                        visible(&d.project),
                        d.task,
                        d.decision.by,
                        visible(&d.decision.title)
                    );
                }
            }
            Ok(())
        }
        DecisionCmd::Show { id, json } => {
            let (res, _) = client::request(sock, Op::Decisions { project: None, task: None, grep: None }).await?;
            let d = res
                .decisions
                .unwrap_or_default()
                .into_iter()
                .find(|d| d.decision.id == id)
                .with_context(|| format!("決定 {id} が無い"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&d)?);
                return Ok(());
            }
            println!("決定 {}", d.decision.id);
            println!("要約: {}", visible(&d.decision.title));
            if let Some(b) = &d.decision.body {
                println!("本文:");
                for l in b.lines() {
                    println!("  {}", visible(l));
                }
            }
            let role = d.decision.role.as_deref().map(|r| format!("({r})")).unwrap_or_default();
            println!("決めた: {}{role}", d.decision.by);
            if let Some(k) = &d.decision.scope {
                let rule = garenne::scope::RULES.iter().find(|r| r.kind.name() == *k);
                println!("任せる範囲: {}({})", rule.map_or("", |r| r.what), visible(k));
            }
            println!("タスク: {}(プロジェクト {})", d.task, visible(&d.project));
            Ok(())
        }
    }
}
