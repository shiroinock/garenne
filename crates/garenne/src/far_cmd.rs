//! `garenne far`:ほかの Mac で実行する・実行を受ける。

use super::FarCmd;
use anyhow::Result;
use garenne::visible;

pub(crate) fn run(cmd: &FarCmd) -> Result<()> {
    use garenne::{far, far_serve};
    match cmd {
        FarCmd::Serve { root } => {
            far_serve::serve(&root.clone().map_or_else(far_serve::default_root, Ok)?)?;
        }
        FarCmd::Work { root, job } => far_serve::work(root, job)?,
        FarCmd::Check { at } => {
            let facts = far::hello(&garenne::places::ssh(at, false)?)?;
            println!("使える: {}", visible(at));
            facts.iter().for_each(|(k, v)| println!("  {} = {}", visible(k), visible(v)));
        }
        FarCmd::Run { at, argv } => far::finish(match garenne::places::ssh(at, true) {
            Ok(h) => far::run(&h, &std::env::current_dir()?, argv, |_| {}),
            Err(e) => far::Outcome::NotStarted(format!("{e:#}")),
        }),
    }
    Ok(())
}
