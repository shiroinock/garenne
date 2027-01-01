use super::{Cmd, SetupCmd, SkillCmd, TrialsCmd};
use anyhow::{Result, bail};
use garenne::{client, visible};
use std::path::Path;

pub(crate) async fn run(data: &Path, cmd: &Cmd) -> Result<()> {
    match cmd {
        Cmd::Stats { days, json } => {
            let r = garenne::stats::report(data, *days, garenne::routine::now())?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                garenne::stats::print(&r);
            }
            Ok(())
        }
        Cmd::Trials { json, cmd } => trials_cmd(*json, cmd.as_ref()),
        Cmd::Disk { now, json } => {
            use garenne::disk;
            let limits = disk::Limits::load()?;
            let look = match disk::last(data).filter(|_| !*now) {
                Some(l) => l,
                None => disk::measure(data),
            };
            let free = disk::least_free(data);
            if *json {
                let all = serde_json::json!({"look": look, "used": look.used(), "limits": limits, "free": free});
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else {
                let now = garenne::routine::now();
                print!("{}", disk::text(&look, &limits, free, now));
                let (n, ms) = disk::waits_since(data, now.saturating_sub(14 * 86_400_000));
                println!("空きが足りずに、重い処理を待たせた(この14日): {n} 回・合わせて {} 分", ms / 60_000);
            }
            Ok(())
        }
        Cmd::Load { minutes, json } => {
            let now = garenne::routine::now();
            let span = u64::from(*minutes) * 60_000;
            let mut all = garenne::load::read(data, now.saturating_sub(span), now);
            // 本体が長く止まっていても、止まる前の様子が分かるように
            if all.is_empty() && !*json {
                all = garenne::load::last(data, span);
            }
            if *json {
                for s in &all {
                    println!("{}", serde_json::to_string(s)?);
                }
            } else {
                print!("{}", visible(&garenne::load::report(&all, now)));
            }
            Ok(())
        }
        // 本体が立たないときに使うものなので、本体を立てない
        Cmd::Records { compare: None, .. } => {
            println!("{}", serde_json::to_string(&garenne::records::shapes())?);
            Ok(())
        }
        Cmd::Records { compare: Some(old), ahead, json } => {
            let a = garenne::records::ask(old, *ahead);
            // 読み手が途中で閉じても(`| head -1` など)、「戻せる」の 0 で終わらない
            if a.verdict.code() != 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            if *json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                garenne::records::print(&a, *ahead);
            }
            std::process::exit(a.verdict.code());
        }
        Cmd::Doctor { json } => {
            let r = garenne::doctor::run(data).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                garenne::doctor::print(&r);
            }
            Ok(())
        }
        Cmd::Skill { act } => skill(data, act.as_ref()),
        // 機能をやめたあとに使うものなので、本体を立てない
        Cmd::Setup { act } => {
            let said = match act {
                None => garenne::setup::list(data),
                Some(SetupCmd::Remove { id, yes }) => garenne::setup::remove(data, id, *yes),
                Some(SetupCmd::Done { id, what }) => garenne::setup::done(data, id, what),
                Some(SetupCmd::Keep { id, why }) => garenne::setup::keep(data, id, Some(why)),
                Some(SetupCmd::Drop { id }) => garenne::setup::keep(data, id, None),
            };
            print!("{}", visible(&said?));
            Ok(())
        }
        _ => unreachable!(),
    }
}

fn skill(data: &std::path::Path, act: Option<&SkillCmd>) -> Result<()> {
    use garenne::skills;
    let exe = std::env::current_exe()?;
    // 何を入れるかは人が決める
    let human = || match client::caller_session() {
        Some(_) => bail!("skill を入れる・外すのは、人だけ。セッションからはできない"),
        None => Ok(()),
    };
    match act {
        Some(SkillCmd::Build { from, to }) => {
            println!("{}", skills::build(from, to)?.version);
            return Ok(());
        }
        Some(SkillCmd::Install) => {
            human()?;
            let p = skills::install(data, &exe)?;
            println!(
                "skill を入れた(バージョン {})。次に始める Claude Code のセッションから渡る(アプリを更新したばかりなら、開き直してから)",
                p.version
            );
        }
        Some(SkillCmd::Remove) => {
            human()?;
            let had = skills::remove(data)?;
            println!(
                "{}",
                if had {
                    "これから始めるセッションには渡さない。動いているセッションは、そのまま"
                } else {
                    "入っていない"
                }
            );
            return Ok(());
        }
        None => {}
    }
    let s = skills::status(data, &exe)?;
    match (&s.trouble, &s.installed) {
        (Some(t), _) => println!("渡せない:{t}。`garenne skill install` で入れ直せる"),
        (None, None) => println!("まだ入っていない。`garenne skill install` で、下のものが入る"),
        (None, Some(i)) if s.outdated() => {
            println!("更新がある({} → {})。`garenne skill install` で更新する", i.version, s.bundled.version)
        }
        (None, Some(i)) => println!("最新(バージョン {})", i.version),
    }
    if let Some(p) = &s.path {
        println!("場所: {}", visible(&p.to_string_lossy()));
    }
    for k in &s.installed.as_ref().unwrap_or(&s.bundled).skills {
        let roles = if k.for_all() {
            "全部のロール".to_string()
        } else {
            k.roles.iter().map(|r| r.name()).collect::<Vec<_>>().join("・")
        };
        println!("- {}({roles}):{}", visible(&k.name), visible(&k.description));
    }
    Ok(())
}

fn trials_cmd(json: bool, cmd: Option<&TrialsCmd>) -> Result<()> {
    use garenne::trial;
    let mb = |b: u64| format!("{} MB", b.div_ceil(1 << 20));
    match cmd {
        Some(TrialsCmd::Trim { place }) => {
            println!("組み立てたものを消した: {}", mb(trial::trim(place)?));
        }
        Some(TrialsCmd::Sweep { days }) => {
            let before = garenne::routine::now().saturating_sub(u64::from(*days) * 86_400_000);
            let (gone, kept) = trial::sweep(before)?;
            println!("消した: {} 個、{}", gone.len(), mb(gone.iter().map(|t| t.bytes).sum()));
            for (t, why) in kept {
                println!("残した: {}({})", visible(&t.path.to_string_lossy()), visible(&why));
            }
        }
        None => {
            let all = trial::list(true)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            for t in &all {
                let state = if t.alive { "動いている" } else { "止まっている" };
                let (p, r) = (t.path.to_string_lossy(), t.root.to_string_lossy());
                println!("{}\t{state}\t{}\t{}", visible(&p), mb(t.bytes), visible(&r));
            }
            eprintln!("garenne: {} 個、合わせて {}", all.len(), mb(all.iter().map(|t| t.bytes).sum()));
        }
    }
    Ok(())
}
