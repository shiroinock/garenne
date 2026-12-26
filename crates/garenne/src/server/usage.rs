//! Claude と Codex の使用量を、決まった間で聞いて、画面に流し、記録に残す(聞き方は `crate::usage`)。

use super::*;
use crate::routine::now;
use crate::session::Agent;

/// 使用量を聞く間(`GARENNE_USAGE_POLL_MS`。0 なら聞かない)
pub(super) fn usage_poll_interval() -> Option<Duration> {
    poll_interval("GARENNE_USAGE_POLL_MS")
}

pub(super) async fn watch_usage(core: Arc<Core>, every: Duration) {
    // 長く眠らず、時計で見直す(Mac が寝ていたら、起きてすぐ聞くように)
    let step = every.min(Duration::from_secs(20));
    let mut next = 0;
    loop {
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if now() >= next {
            // 片方が答えなくても、もう片方を待たせない
            tokio::join!(ask_usage(&core, Agent::Claude), ask_usage(&core, Agent::Codex));
            next = now() + every.as_millis() as u64;
        }
        tokio::time::sleep(step).await;
    }
}

async fn ask_usage(core: &Arc<Core>, agent: Agent) {
    let c = core.clone();
    let done = tokio::task::spawn_blocking(move || -> Result<()> {
        let env = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        let mut env = crate::session::clean_env(&env.collect());
        env.insert("PWD".into(), c.data_dir.to_string_lossy().into_owned());
        env.remove("OLDPWD");
        let Some(line) = crate::usage::read(agent, &env, &c.data_dir, now()) else { return Ok(()) };
        let keep = c.usage.lock().unwrap_or_else(|e| e.into_inner()).take(line.clone());
        c.touch();
        if keep {
            crate::store::append_json(&crate::usage::file(&c.data_dir), &line)?;
        }
        Ok(())
    });
    if let Err(e) = done.await.map_err(Into::into).flatten() {
        eprintln!("garenne: {} の使用量を残せない: {e:#}", agent.name());
    }
}
