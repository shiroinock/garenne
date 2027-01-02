//! `garenne far`:ほかの Mac で実行する・実行を受ける。

use super::FarCmd;
use anyhow::Result;
use garenne::visible;

pub(crate) fn run(cmd: &FarCmd) -> Result<()> {
    use garenne::{far, far_serve};
    match cmd {
        FarCmd::Serve { root, tidy } => {
            far_serve::serve(&root.clone().map_or_else(far_serve::default_root, Ok)?, tidy)?;
        }
        FarCmd::Work { root, tidy, job } => far_serve::work(root, job, tidy)?,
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
