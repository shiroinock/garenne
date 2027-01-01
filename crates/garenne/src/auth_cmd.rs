//! `garenne auth`:エージェントの認証が、使ってよいものかを確かめる。

use super::AuthCmd;
use anyhow::Result;

pub(crate) fn run(cmd: &AuthCmd) -> Result<()> {
    match cmd {
        AuthCmd::Check { agent, cwd } => {
            let (agent, cwd) = (*agent, cwd.clone());
            let cwd = std::path::absolute(cwd.unwrap_or_else(|| ".".into()))?;
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let mut env = garenne::session::clean_env(&env);
            env.insert("PWD".into(), cwd.to_string_lossy().into_owned());
            if let Some(why) = garenne::auth::check(agent, &env, &cwd).refusal(agent) {
                anyhow::bail!("{why}");
            }
            println!("{}: サブスクリプション", agent.name());
            Ok(())
        }
    }
}
