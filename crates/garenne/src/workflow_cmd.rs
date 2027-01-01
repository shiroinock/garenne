use super::WorkflowCmd;
use anyhow::{Result, bail};
use garenne::{visible, visible_line};

pub(crate) fn workflow(cmd: &WorkflowCmd) -> Result<()> {
    use garenne::workflow::{list, load, read_file, user_dir};
    let dir = user_dir();
    let dir = dir.as_deref();
    match cmd {
        WorkflowCmd::List => {
            for (name, src) in list(dir)? {
                let what = load(dir, &name)
                    .map_or_else(|_| "壊れている(garenne workflow check で見る)".into(), |w| w.1.description);
                println!("{}\t{}\t{}", visible_line(&name), visible_line(&src.to_string()), visible_line(&what));
            }
        }
        WorkflowCmd::Show { name } => {
            let (src, wf) = load(dir, name)?;
            println!("{}({}): {}", visible_line(name), visible_line(&src.to_string()), visible_line(&wf.description));
            for (i, s) in wf.steps.iter().enumerate() {
                println!("{}. {}: {}", i + 1, visible_line(&s.id), visible_line(&s.kind.to_string()));
            }
        }
        WorkflowCmd::Check { files } => {
            let results: Vec<(String, Result<()>)> = if files.is_empty() {
                list(dir)?.into_iter().map(|(n, src)| (format!("{n}({src})"), load(dir, &n).map(drop))).collect()
            } else {
                files.iter().map(|f| (f.display().to_string(), read_file(f).map(drop))).collect()
            };
            let bad = results.iter().filter(|(_, r)| r.is_err()).count();
            if bad > 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            for (what, r) in results {
                let what = visible_line(&what);
                match r {
                    Ok(()) => println!("ok\t{what}"),
                    Err(e) => {
                        println!("だめ\t{what}");
                        for l in e.root_cause().to_string().lines() {
                            println!("  {}", visible(l));
                        }
                    }
                }
            }
            if bad > 0 {
                bail!("使えない定義が {bad} 個ある");
            }
        }
    }
    Ok(())
}
