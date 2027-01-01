use super::PolicyCmd;
use anyhow::{Context, Result, bail};
use garenne::{visible, visible_line};

pub(crate) fn policy(cmd: &PolicyCmd) -> Result<()> {
    use garenne::policy::{Layer, REPO_FILE, load, read_file, user_file};
    use garenne::worktree::{Repo, TipFrom, git};
    let cwd = std::env::current_dir()?;
    match cmd {
        PolicyCmd::Show { json, offline, files } => {
            let (tip, policy) = load(&Repo::find(&cwd)?, user_file().as_deref(), *offline)?;
            let effects = files.iter().map(|f| policy.effect(f)).collect::<Result<Vec<_>>>()?;
            if *json {
                println!("{}", serde_json::json!({ "base": tip, "files": effects }));
                return Ok(());
            }
            let from = match tip.from {
                TipFrom::Origin => "origin に聞いた先端",
                TipFrom::Offline => "origin に聞いていない。古いかもしれない",
                TipFrom::Local => "origin が無いので、今のブランチ",
            };
            println!("リポジトリの方針の版: {} の {}({from})", visible_line(&tip.branch), tip.commit);
            effects.iter().for_each(print_effect);
        }
        PolicyCmd::Check { files } => {
            let targets = if files.is_empty() {
                // 作業フォルダが分からないまま、リポジトリの方針を見ずに通さない
                let top = git(&cwd, &["rev-parse", "--show-toplevel"]).with_context(|| {
                    format!("作業フォルダが分からず、{REPO_FILE} を確かめられない(リポジトリの外では、ファイルを指す)")
                })?;
                user_file().into_iter().chain([std::path::Path::new(&top).join(REPO_FILE)]).collect()
            } else {
                files.clone()
            };
            let read = |f| read_file(f, if cwd.join(f).ends_with(REPO_FILE) { Layer::Repo } else { Layer::Default });
            let results: Vec<_> = targets.iter().map(|f| (f, read(f))).collect();
            // 指さなかったものは、無くてもよい
            let fine = |r: &Result<Option<_>>| matches!(r, Ok(Some(_))) || matches!(r, Ok(None) if files.is_empty());
            let bad = results.iter().filter(|(_, r)| !fine(r)).count();
            if bad > 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            for (f, r) in results {
                match r {
                    Ok(Some(rules)) => {
                        println!("ok\t{}(規則 {} 個)", visible_line(&f.display().to_string()), rules.len())
                    }
                    Ok(None) if files.is_empty() => println!("無い\t{}", visible_line(&f.display().to_string())),
                    r => {
                        println!("だめ\t{}", visible_line(&f.display().to_string()));
                        let why = r.err().map_or("ファイルが無い".into(), |e| e.root_cause().to_string());
                        why.lines().for_each(|l| println!("  {}", visible(l)));
                    }
                }
            }
            if bad > 0 {
                bail!("使えない方針ファイルが {bad} 個ある");
            }
        }
    }
    Ok(())
}

fn print_effect(e: &garenne::policy::Effect) {
    use garenne::policy::{Approval, Decided, RuleRef, TestMode, VerifyEffect};
    let by = |rules: &[RuleRef]| rules.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("、");
    let line =
        |name: &str, value: &str, rules: &[RuleRef]| println!("  {name}: {} ← {}", visible(value), visible(&by(rules)));
    let lines = |name: &str, all: &[Decided<String>]| all.iter().for_each(|d| line(name, &d.value, &d.by));
    // 名前の中の改行で、ほかのファイルや項目の行に見せかけられないように
    println!("\n{}", visible_line(&e.path));
    if e.rules.is_empty() {
        println!("  当たる規則が無い");
        return;
    }
    if let Some(d) = &e.test {
        let v = match d.value {
            TestMode::Tdd => "tdd",
            TestMode::Later => "later",
            TestMode::None => "none",
        };
        line("test", v, &d.by);
    }
    lines("review", &e.review);
    lines("checks", &e.checks);
    lines("ci", &e.ci);
    match &e.verify {
        VerifyEffect::Steps { steps } => lines("verify", steps),
        VerifyEffect::None { by } => line("verify", "none", by),
        VerifyEffect::Unset => {}
    }
    lines("context", &e.context);
    if let Some(d) = &e.approval {
        line("approval", if d.value == Approval::User { "user" } else { "none" }, &d.by);
    }
    if let Some(d) = &e.models_review {
        let allow: Vec<_> = d.value.allow.iter().map(|t| t.name()).collect();
        line("models.review", &format!("{}(許す範囲: {})", d.value.default.name(), allow.join("・")), &d.by);
    }
}
