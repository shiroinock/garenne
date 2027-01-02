//! `garenne start`・`sessions`・`role`・`stop`・`resume`・`relaunch`・`attach`:セッションを始める・見る・変える・止める。

use super::profile_cmd::no_profiles;
use super::{Cmd, RoleArg};
use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, visible};
use std::path::Path;

/// 立てるもの
pub(crate) struct Starting {
    agent: Option<garenne::session::Agent>,
    model: Option<String>,
    effort: Option<String>,
    /// 重さで選んだなら、その重さと、選んだわけ
    tier: Option<garenne::workflow::Tier>,
    why: Option<garenne::pick::Why>,
    /// プロファイルの候補の並び(本体が、枠を見て選び直す)
    choices: Vec<garenne::profile::Assignment>,
    prompt: Option<String>,
}

fn joined(words: &[String]) -> Option<String> {
    (!words.is_empty()).then(|| words.join(" "))
}

/// エージェントの名前で立てる(`words` の最初が名前)
fn start_by_name(words: &[String], model: Option<String>, effort: Option<String>) -> Result<Starting> {
    use clap::ValueEnum;
    let (name, prompt) = words.split_first().context("エージェント(claude・codex)か、--tier を書く")?;
    let agent = garenne::session::Agent::from_str(name, false)
        .map_err(|_| anyhow::anyhow!("知らないエージェント {name:?}(claude・codex。段階で選ぶなら --tier)"))?;
    Ok(Starting {
        agent: Some(agent),
        model,
        effort,
        tier: None,
        why: Some(garenne::pick::Why::Named),
        choices: Vec::new(),
        prompt: joined(prompt),
    })
}

/// 作業環境を指して立てる。エージェントは、書いてあれば読む(書かなくてよいかは、環境を読む本体が決める)
fn start_in(words: &[String], model: Option<String>, effort: Option<String>) -> Result<Starting> {
    use clap::ValueEnum;
    // `--` のあとの語は、エージェントの名前と同じでもプロンプト
    let after = std::env::args_os().skip_while(|a| a != "--").skip(1).count();
    let first = words.first().filter(|_| words.len() > after);
    // 名前の書き間違いを、頼みの一部にして始めない
    let agent = first.map(|w| garenne::session::Agent::from_str(w, false)).transpose().map_err(|_| {
        let name = first.map_or("", |w| w);
        anyhow::anyhow!("知らないエージェント {name:?}(claude・codex。書かずに頼むなら、頼みは `--` のあとに書く)")
    })?;
    let prompt = joined(&words[usize::from(agent.is_some())..]);
    Ok(Starting { agent, model, effort, tier: None, why: None, choices: Vec::new(), prompt })
}

/// 重さの段階と役から、プロファイルで引いて立てる。引くのは、頼んだ人の設定から
fn start_by_tier(
    tier: garenne::workflow::Tier,
    profile: Option<&str>,
    role: Option<garenne::session::Role>,
    words: &[String],
) -> Result<Starting> {
    use clap::ValueEnum;
    // `--` のあとの語は、エージェントの名前と同じでもプロンプト
    let after = std::env::args_os().skip_while(|a| a != "--").skip(1).count();
    let bare = words.len() > after;
    if let Some(w) = words.first().filter(|w| bare && garenne::session::Agent::from_str(w, false).is_ok()) {
        bail!("--tier を付けたら、エージェント({w})は書かない(プロファイルが決める)");
    }
    let all = garenne::profile::load()?.with_context(no_profiles)?;
    let (name, p) = all.pick(profile)?;
    let a = p.to_start(role, tier).clone();
    eprintln!("garenne: プロファイル {name} の {} は {a}", tier.name());
    let why = Some(p.why(role, tier, &a));
    Ok(Starting {
        agent: Some(a.agent),
        model: Some(a.model),
        effort: a.effort,
        tier: Some(tier),
        why,
        choices: p.candidates(role, tier).to_vec(),
        prompt: joined(words),
    })
}

fn role_of(r: RoleArg) -> Option<garenne::session::Role> {
    use garenne::session::Role;
    match r {
        RoleArg::Desk => Some(Role::Desk),
        RoleArg::Lead => Some(Role::Lead),
        RoleArg::Implement => Some(Role::Implement),
        RoleArg::Review => Some(Role::Review),
        RoleArg::None => None,
    }
}

/// この CLI の環境(UTF-8 で読めるもの)
pub(crate) fn own_env() -> std::collections::BTreeMap<String, String> {
    std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect()
}

/// `start` の引数から、始めるものを決める。サーバーを始める前に呼び、書き間違いを断る
pub(crate) fn starting(cmd: &Cmd) -> Result<Option<Starting>> {
    Ok(match cmd {
        Cmd::Start { words, model, effort, environment: Some(_), .. } => {
            Some(start_in(words, model.clone(), effort.clone())?)
        }
        Cmd::Start { words, model, effort, tier: None, .. } => {
            Some(start_by_name(words, model.clone(), effort.clone())?)
        }
        Cmd::Start { words, tier: Some(t), profile, role, .. } => {
            Some(start_by_tier(*t, profile.as_deref(), role.and_then(role_of), words)?)
        }
        _ => None,
    })
}

/// `starting` は、[`starting`] が決めたもの
pub(crate) async fn run(sock: &Path, cmd: Cmd, starting: Option<Starting>) -> Result<()> {
    match cmd {
        Cmd::Start { cwd, attach, role, environment, .. } => {
            let Starting { agent, model, effort, tier, why, choices, prompt } =
                starting.context("立てるものを読んでいない")?;
            let cwd = match cwd {
                Some(c) => std::path::absolute(c)?,
                None => std::env::current_dir()?,
            };
            let cwd = cwd.into_os_string().into_string().map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            // 呼んだ人の環境を渡す(UTF-8 でないものは落とす)。本体が認証の変数を外し、セッションの印を入れる
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let (cols, rows) = garenne_pty::client::terminal_size();
            let no_role = matches!(role, Some(RoleArg::None));
            let role = role.and_then(role_of);
            let op = match environment {
                Some(environment) => {
                    let env_partial = false;
                    Op::StartIn {
                        environment,
                        env_partial,
                        agent,
                        model,
                        effort,
                        prompt,
                        cwd,
                        env,
                        cols,
                        rows,
                        role,
                        no_role,
                    }
                }
                None => Op::Start {
                    agent: agent.context("エージェント(claude・codex)か、--tier を書く")?,
                    model,
                    effort,
                    tier,
                    why,
                    choices,
                    prompt,
                    cwd,
                    env,
                    cols,
                    rows,
                    role,
                    no_role,
                    for_task: None,
                    environment: None,
                },
            };
            let (res, _) = client::request(sock, op).await?;
            let id = res.session.context("本体が ID を返さなかった")?;
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", visible(h));
            }
            // 指した役が付かなかったら知らせる(前の版の本体は、役を読み飛ばして立てる)
            if let Some(want) = role
                && res.role != Some(want)
            {
                eprintln!(
                    "garenne: {id} を立てたが、役 {} は付かなかった(本体が前の版なら立て直す)。garenne role で付ける",
                    want.name()
                );
            }
            if let Some(r) = res.role {
                eprintln!("garenne: {id} の役は {}", r.name());
            }
            if let Some(prev) = res.unassigned {
                eprintln!("garenne: {prev} はメインエージェントでなくなった");
            }
            if !attach {
                println!("{id}");
                return Ok(());
            }
            eprintln!("garenne: {id} を立てた");
            attach_to(sock, &id).await
        }
        Cmd::Sessions { json } => {
            let (res, _) = client::request(sock, Op::Sessions).await?;
            let list = res.sessions.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for s in &list {
                    let state = match (s.rec.stopped, s.state.as_str(), s.exit) {
                        (_, "exited", Some(c)) => format!("exited({c})"),
                        (true, "running", _) => "stopping".into(),
                        (_, "running", _) if s.rec.stage.is_some() => "not-begun".into(),
                        (_, st, _) => st.into(),
                    };
                    let role = s.rec.role.map_or("-", |r| r.name());
                    let at = s.rec.environment.as_ref().map_or(garenne::environment::HERE, |e| &e.name);
                    let cwd = visible(&s.rec.cwd);
                    println!("{}\t{}\t{role}\t{state}\t{cwd}\t{at}", s.rec.id, s.rec.agent.name());
                }
            }
            Ok(())
        }
        Cmd::Role { id, role, relaunch } => {
            let (res, _) = client::request(sock, Op::SetRole { id: id.clone(), role: role_of(role), relaunch }).await?;
            if let Some(prev) = res.unassigned {
                eprintln!("garenne: {prev} はメインエージェントでなくなった");
            }
            if res.relaunching {
                eprintln!("garenne: {id} の立て直しを頼んだ(役は、同じ会話で立て直したときに付く)");
            }
            Ok(())
        }
        Cmd::Stop { id } => {
            client::request(sock, Op::Stop { id }).await?;
            Ok(())
        }
        Cmd::Resume { id: None, .. } => {
            use garenne::proto::Back;
            let (res, _) = client::request(sock, Op::EndedLeads).await?;
            let leads = res.ended.context("本体の答えが足りない")?;
            if leads.is_empty() {
                eprintln!("garenne: 終わっているタスクリードは無い");
            }
            let (mut failed, mut waiting) = (0, 0);
            // 1つずつ頼む(途中でやめれば、残りは始まらない)
            for l in &leads {
                let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
                let id = l.session.clone();
                let got = client::request(sock, Op::ResumeLead { id: id.clone(), env, cols, rows }).await;
                let (back, paused, why) = match got {
                    Ok((res, _)) => (res.back, res.paused, garenne::visible(&res.hint.unwrap_or_default())),
                    Err(e) => (None, None, garenne::visible(&format!("{e:#}"))),
                };
                let how = paused.map_or(format!("garenne resume {id}"), |t| format!("garenne task resume {t}"));
                let what = match back {
                    Some(Back::Started) => format!("会話の続きから始めた。開くなら `garenne attach {id}`"),
                    Some(Back::Running) => "もう動いている".to_string(),
                    Some(Back::Left) => format!("始めていない({why})。始めるなら `{how}`"),
                    Some(Back::Waiting) => format!("空きが足りないので、始めていない({why})"),
                    None => format!("始められなかった:{why}"),
                };
                eprintln!("garenne: 「{}」のタスクリード {id}:{what}", garenne::visible(&l.title));
                match back {
                    Some(Back::Started) if !why.is_empty() => eprintln!("garenne: {why}"),
                    Some(Back::Waiting) => waiting += 1,
                    None => failed += 1,
                    _ => {}
                }
            }
            if waiting > 0 {
                eprintln!("garenne: 空いてから、もう一度 `garenne resume --all` で頼む");
            }
            if failed + waiting > 0 {
                bail!("始めていないタスクリードがある(始められなかった {failed}、空きを待つ {waiting})");
            }
            Ok(())
        }
        Cmd::Resume { id: Some(id), .. } => {
            let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
            let (res, _) = client::request(sock, Op::ResumeSession { id: id.clone(), env, cols, rows }).await?;
            let role = res.role.map_or("無し", |r| r.name());
            eprintln!("garenne: {id} を、会話の続きから始めた(ロール:{role})。開くなら `garenne attach {id}`");
            if let Some(h) = res.hint {
                eprintln!("garenne: {h}");
            }
            Ok(())
        }
        Cmd::Relaunch { id } => {
            let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
            let (res, _) = client::request(sock, Op::RelaunchSession { id: id.clone(), env, cols, rows }).await?;
            match res.relaunching {
                true => eprintln!("garenne: {id} の起動し直しを、ペインのラッパーに頼んだ"),
                false => eprintln!("garenne: {id} を起動し直した"),
            }
            if let Some(h) = res.hint {
                eprintln!("garenne: {h}");
            }
            Ok(())
        }
        Cmd::Attach { id } => attach_to(sock, &id).await,
        _ => unreachable!(),
    }
}

/// 本体が立てたセッションの持ち手につなぎ、離れるか終わるまで待つ。終わったら、その終了コードで終わる
pub(crate) async fn attach_to(sock: &std::path::Path, id: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let look = async || {
        let (res, _) = client::request(sock, Op::Sessions).await?;
        anyhow::Ok(res.sessions.unwrap_or_default().into_iter().find(|s| s.rec.id == id))
    };
    let s = look().await?.with_context(|| format!("本体が立てたセッションに無い: {id}"))?;
    if s.rec.pane {
        bail!("{id} はシェルのペインで立てたエージェント。そのペインで使う(シェルの持ち手に二重につながないように)");
    }
    if let Some(code) = garenne_pty::client::attach(std::path::Path::new(&s.rec.pty_sock), &s.rec.pty).await? {
        // 起動し直したのなら、新しいほうにつなぎ直す
        loop {
            match look().await.ok().flatten() {
                Some(n) if n.rec.pty != s.rec.pty => break,
                Some(n) if n.relaunching => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                _ => std::process::exit(code as i32),
            }
        }
        // 自分を起動し直す(前のつなぎの、入力を読むスレッドが残っていて、次に打ったものを取ってしまうので)
        print!("\x1bc");
        std::io::Write::flush(&mut std::io::stdout())?;
        let e = std::process::Command::new(std::env::current_exe()?).args(["attach", id]).exec();
        return Err(e).context("つなぎ直せない");
    }
    Ok(())
}
