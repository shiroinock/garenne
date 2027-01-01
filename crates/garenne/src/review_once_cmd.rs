//! `garenne review`:いまの作業場所の変更を、1回だけレビューさせて、結果を出す(レビューそのものは [`garenne::review_cmd`])。

use super::Cmd;
use super::cmd_common::text_of;
use anyhow::Result;
use garenne::proto::MAX_BODY;
use std::path::Path;

pub(crate) async fn run(data: &Path, cmd: &Cmd) -> Result<()> {
    match cmd {
        Cmd::Review { agent, tier, base, purpose, timeout, json } => {
            let purpose = text_of(purpose.clone(), "目的", MAX_BODY)?;
            let ask = garenne::review_cmd::Ask {
                agent: *agent,
                tier: *tier,
                base: base.clone(),
                purpose: purpose.into_iter().filter(|p| !p.trim().is_empty()).collect(),
                timeout: std::time::Duration::from_secs(timeout.saturating_mul(60)),
            };
            let (cwd, data) = (std::env::current_dir()?, data.to_path_buf());
            let r = tokio::task::spawn_blocking(move || garenne::review_cmd::run(&cwd, &data, ask)).await??;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{}", r.text());
            }
            Ok(())
        }
        _ => unreachable!(),
    }
}
