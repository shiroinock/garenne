use super::ProfileCmd;
use anyhow::{Context, Result, bail};
use garenne::visible_line;

pub(crate) fn no_profiles() -> String {
    match garenne::profile::user_file() {
        Some(p) => format!("プロファイルが無い({} に書く)", p.display()),
        None => "プロファイルの置き場が決まらない(HOME か XDG_CONFIG_HOME が要る)".into(),
    }
}

pub(crate) fn profile(cmd: &ProfileCmd) -> Result<()> {
    use clap::ValueEnum;
    use garenne::profile::{load, read_file, user_file};
    use garenne::session::Role;
    use garenne::workflow::Tier;
    match cmd {
        ProfileCmd::Show { profile, role } => {
            let all = load()?.with_context(no_profiles)?;
            let (name, p) = all.pick(profile.as_deref())?;
            println!("プロファイル {name}{}", if name == all.default { "(既定)" } else { "" });
            // 系列の名前を garenne が解決するもの(Codex)には、いま始めるとどれになるかを添える
            let now = |a: &garenne::profile::Assignment| match garenne::models::resolve(
                a.agent,
                &a.model,
                &garenne::models::own_env,
            ) {
                Ok(Some(id)) => format!("{a}[いまは {}]", visible_line(&id)),
                Ok(None) => a.to_string(),
                Err(e) => format!("{a}[いまは始められない: {}]", visible_line(&format!("{e:#}"))),
            };
            let line = |t: Tier, r: Option<Role>| {
                // 先頭でなく、`start --role` で立つものを頭に出す(レビューの役は、候補の中の Claude Code)
                let first = p.to_start(r, t);
                let others: Vec<_> = p.candidates(r, t).iter().filter(|a| *a != first).map(now).collect();
                let others = if others.is_empty() {
                    String::new()
                } else {
                    format!("、ほかの候補 {}", others.join("・"))
                };
                println!("{}\t{}{others}", t.name(), now(first));
            };
            for &t in Tier::value_variants() {
                line(t, *role);
            }
            // 役を指さなければ、上書きも出す
            for &r in Role::value_variants().iter().filter(|_| role.is_none()) {
                for &t in Tier::value_variants().iter().filter(|&&t| p.overridden(r, t)) {
                    print!("役 {} の ", r.name());
                    line(t, Some(r));
                }
            }
            for r in garenne::profile::STARTS.into_iter().filter(|r| role.is_none_or(|x| x == *r)) {
                let set: Vec<_> = p.starts(r).iter().map(now).collect();
                if !set.is_empty() {
                    println!("役 {} を、モデルを指さずに始めるとき\t{}", r.name(), set.join("・"));
                }
            }
            let others: Vec<_> = all.names().filter(|n| *n != name).collect();
            if !others.is_empty() {
                println!("ほかのプロファイル: {}", others.join("・"));
            }
            warn_reviews(name, p);
        }
        ProfileCmd::Check { file } => {
            let p = file.clone().or_else(user_file).with_context(no_profiles)?;
            match read_file(&p)? {
                Some(all) => {
                    let names: Vec<_> = all.names().collect();
                    println!(
                        "ok\t{}({}、既定は {})",
                        visible_line(&p.display().to_string()),
                        visible_line(&names.join("・")),
                        visible_line(&all.default)
                    );
                    for n in names {
                        warn_reviews(n, all.pick(Some(n))?.1);
                    }
                }
                // 指さなかったものは、無くてもよい
                None if file.is_none() => println!("無い\t{}", visible_line(&p.display().to_string())),
                None => bail!("ファイルが無い: {}", p.display()),
            }
        }
    }
    Ok(())
}

/// レビューの役で立てられない段階を知らせる(間違いではない)
fn warn_reviews(name: &str, p: &garenne::profile::Profile) {
    let tiers: Vec<_> = p.unstartable_reviews().iter().map(|t| t.name()).collect();
    if !tiers.is_empty() {
        eprintln!(
            "garenne: 注意:プロファイル {name} の {} は、--role review では立てられない(レビューの役は Claude Code だけ)",
            tiers.join("・")
        );
    }
}
