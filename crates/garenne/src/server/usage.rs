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
    let done = tokio::task::spawn_blocking(move || -> Result<bool> {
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
            return Ok(false);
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
        res.and(read).map(|()| true)
    });
    // 捨てたときは、前の数字で知らせない(そのあいだに使ったかもしれない)。書けなかっただけなら、数字は新しい
    let fresh = done.await.map_err(Into::into).flatten().unwrap_or_else(|e| {
        eprintln!("garenne: {} の使用量を残せない: {e:#}", agent.name());
        true
    });
    if fresh {
        tell_expiring(core, agent).await;
    }
}

/// 期限が近いのに使っていないリセットを、1回分につき1度だけ、メインエージェントに知らせる(使うのは人なので、メインエージェントが
/// 人に伝える)
async fn tell_expiring(core: &Arc<Core>, agent: Agent) {
    let all = core.usage.lock().unwrap_or_else(|e| e.into_inner()).all();
    let Some(banked) = all.into_iter().find(|u| u.agent == agent && u.why.is_none()).and_then(|u| u.banked) else {
        return;
    };
    let soon: Vec<u64> = banked.expiring(now()).collect();
    if soon.is_empty() {
        return;
    }
    // 伝える相手がいなければ、いるようになってから
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return };
    let (name, place) = (agent.name(), crate::usage::use_at(agent).unwrap_or("公式のアプリ"));
    for (i, &at) in soon.iter().enumerate() {
        // あとで読んでも分かるように、残りの長さでなく、時刻で書く
        let body = format!(
            "{name} の利用枠を 0% に戻せるリセットが {} 回分あり、そのうち 1 回分は、使わないままだと {} に期限が切れる。\
             使うかは人が決める。使う操作は、{place}で人がする。garenne からは使わない。",
            banked.count,
            crate::routine::clock(at)
        );
        // 同じ期限のものが増えたのも分かるように、同じ期限の中で何番目かも入れる
        let nth = soon[..i].iter().filter(|x| **x == at).count();
        let once = Some(format!("reset-expiring:{name}:{at}:{nth}"));
        let kind = crate::proto::Kind::Report;
        let op = Op::Notify { to: desk.clone(), kind, body, answer: None, ticket: None, about: None, once };
        let from = Some(crate::TASK_SENDER.into());
        let req = Request { v: proto::VERSION, from, data: None, from_dir: None, via: Default::default(), op };
        let c = core.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || answer(&c, req)).await.map_err(Into::into).flatten() {
            eprintln!("garenne: リセットの期限を、メインエージェントに知らせられない: {e:#}");
        }
    }
}
