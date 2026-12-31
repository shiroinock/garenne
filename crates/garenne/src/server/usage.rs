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
            next = now() + every.as_millis() as u64;
            let c = core.clone();
            let label =
                tokio::task::spawn_blocking(move || crate::judge::summary(&c.data_dir, now()).map(|s| s.label()))
                    .await
                    .unwrap_or_default();
            *core.judge.lock().unwrap_or_else(|e| e.into_inner()) = label;
            core.touch();
            tokio::join!(ask_usage(&core, Agent::Claude), ask_usage(&core, Agent::Codex));
        }
        tokio::time::sleep(step).await;
    }
}

/// エージェントごとの、週の枠の様子(仕事の振り分けに使う)。読めなければ、どれも当てにならないとする(先頭のままになる)
pub(super) async fn looks(
    core: &Arc<Core>,
) -> impl Fn(Agent) -> Result<crate::pace::Look, String> + Send + Sync + use<> {
    let c = core.clone();
    let got = tokio::task::spawn_blocking(move || {
        // 聞いていなければ、前の本体が残した数字で決めない
        if usage_poll_interval().is_none() {
            return (Vec::new(), Vec::new());
        }
        // 記録が読めなければ、枠が途中で戻されたかが分からないので、どれも当てにしない
        let lines = match crate::usage::lines(&c.data_dir) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("garenne: 振り分けのための、使用量の記録を読めない: {e:#}");
                return (Vec::new(), Vec::new());
            }
        };
        (c.usage.lock().unwrap_or_else(|e| e.into_inner()).all(), lines)
    });
    let (usage, lines) = got.await.unwrap_or_default();
    move |a| crate::pace::look(a, usage.iter().find(|u| u.agent == a), &lines, now())
}

pub(super) async fn ask_usage(core: &Arc<Core>, agent: Agent) {
    let c = core.clone();
    let done = tokio::task::spawn_blocking(move || -> Result<()> {
        let env = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        let mut env = crate::session::clean_env(&env.collect());
        env.insert("PWD".into(), c.data_dir.to_string_lossy().into_owned());
        env.remove("OLDPWD");
        let at = now();
        let line = crate::usage::read(agent, &env, &c.data_dir, at);
        // 書き終えるまで持つ(2つが同時に書いて、片方の失敗がもう片方の行を消さないように)
        let mut usage = c.usage.lock().unwrap_or_else(|e| e.into_inner());
        // 聞いているあいだに時計が大きく進んだら(Mac が寝て起きた、など)、いつの数字か分からないので捨てる。聞き始めた時刻のものとして
        // 入れると、進んだあとに聞いた新しい数字を古いものに戻し、記録にも、前の時刻に先の数字を残してしまう
        if now().saturating_sub(at) > crate::spare::FRESH {
            return Ok(());
        }
        let res = match line {
            Some(line) if usage.take(line.clone()) => {
                crate::store::append_json(&crate::usage::file(&c.data_dir), &line)
            }
            Some(_) => Ok(()),
            None => {
                usage.forget(agent);
                Ok(())
            }
        };
        let all = usage.all();
        // 記録が読めなければ、見込みを消す(古い見込みを残さない)
        let paces = crate::usage::lines(&c.data_dir)
            .map(|lines| all.iter().flat_map(|u| crate::pace::paces(u, &lines, now())).collect());
        let (paces, read) = paces.map_or_else(|e| (Vec::new(), Err(e)), |p| (p, Ok(())));
        *c.paces.lock().unwrap_or_else(|e| e.into_inner()) = paces;
        drop(usage);
        c.touch();
        res.and(read)
    });
    if let Err(e) = done.await.map_err(Into::into).flatten() {
        eprintln!("garenne: {} の使用量を残せない: {e:#}", agent.name());
    }
}
