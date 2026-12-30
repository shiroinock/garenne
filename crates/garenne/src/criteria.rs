//! 「守りのファイルを、強めるだけの変更か」を、中身だけから計算する。
//!
//! 人に聞くのを減らせるかを確かめるための、下調べ。**答えは記録するだけで、マージにも、聞くかどうかにも使わない。** 言い切れない
//! ものは、全部「聞く」。強さを文から読むこと(`docs/SECURITY.md`)と、設定が呼ぶ台本の中身は、見ない。

/// `path` の、前の中身 `old` と後の中身 `new`(無ければ None)が、強めるだけの変更か。違えば、そのわけ
pub fn only_stronger(path: &str, old: Option<&str>, new: Option<&str>) -> Result<(), String> {
    let (Some(old), Some(new)) = (old, new) else { return Err("ファイルを足したか、消した".into()) };
    match path {
        ".garenne/policy.toml" => policy(old, new),
        p if p.starts_with(".github/workflows/") && (p.ends_with(".yml") || p.ends_with(".yaml")) => workflow(old, new),
        _ => Err("強さを計算できないファイル".into()),
    }
}

/// 方針:いまの決まりは1つも変えず、足したのが、レビューの観点と、確かめの手順だけ
fn policy(old: &str, new: &str) -> Result<(), String> {
    let read = |s: &str| s.parse::<toml::Table>().map_err(|_| "方針が読めない".to_string());
    let (mut old, mut new) = (read(old)?, read(new)?);
    let rules = |t: &mut toml::Table| match t.remove("rule") {
        Some(toml::Value::Array(a)) => a.into_iter().map(|r| r.as_table().cloned()).collect::<Option<Vec<_>>>(),
        None => Some(Vec::new()),
        _ => None,
    };
    let (a, b) = (rules(&mut old), rules(&mut new));
    let (Some(a), Some(b)) = (a, b) else { return Err("決まりの並びが読めない".into()) };
    if old != new {
        return Err("決まりのほかを変えた".into());
    }
    if b.len() < a.len() {
        return Err("決まりを消した".into());
    }
    let none = toml::Table::new();
    for (i, after) in b.iter().enumerate() {
        let before = a.get(i).unwrap_or(&none);
        if before.iter().any(|(k, v)| after.get(k) != Some(v)) {
            return Err(format!("{} つめの決まりを変えた", i + 1));
        }
        for (k, v) in after.iter().filter(|(k, _)| !before.contains_key(*k)) {
            let ok = match k.as_str() {
                "review" => true,
                "paths" => a.len() <= i,
                "verify" => v.as_str().is_some_and(|s| s != "none"),
                _ => false,
            };
            if !ok {
                return Err(format!("{} つめの決まりに、強めるとは言えない「{k}」を足した", i + 1));
            }
        }
    }
    Ok(())
}

/// 前の行が1つも消えず(説明の行と空の行は除く)、`jobs:` より前には何も足さず、足した行に、権限・鍵・検査を弱めうるものが無い
fn workflow(old: &str, new: &str) -> Result<(), String> {
    let code = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
            .map(|l| l.trim_end().into())
            .collect()
    };
    let (old, new) = (code(old), code(new));
    // 前の行を、順に当てる。当たらなかったものが、足した行
    let mut left = old.iter().peekable();
    let mut added: Vec<Vec<&str>> = Vec::new();
    let (mut jobs, mut open) = (false, false);
    for l in &new {
        if left.peek() == Some(&l) {
            left.next();
            jobs |= l == "jobs:";
            open = false;
            continue;
        }
        if !jobs {
            return Err("起動のきっかけ・権限・全体の設定を変えた".into());
        }
        if !open {
            added.push(Vec::new());
        }
        open = true;
        added.last_mut().expect("上で足した").push(l);
    }
    if let Some(l) = left.next() {
        return Err(format!("前からある行を、消したか変えた: {}", crate::visible_line(l.trim())));
    }
    let depth = |l: &str| l.len() - l.trim_start().len();
    for block in &added {
        for (i, l) in block.iter().enumerate() {
            let t = l.trim_start().trim_start_matches("- ");
            let word = |w: &[&str]| w.iter().any(|w| t.contains(w));
            if word(&[
                "permissions",
                "write",
                "secrets",
                "environment",
                "id-token",
                "cache-mode",
                "GITHUB_ENV",
                "GITHUB_PATH",
            ]) {
                return Err(format!("権限か鍵に関わる行を足した: {}", crate::visible_line(t)));
            }
            if let Some(u) = t.strip_prefix("uses:") {
                let at = u.split_whitespace().next().and_then(|u| u.split_once('@')).map_or("", |(_, v)| v);
                if at.len() != 40 || !at.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(format!("SHA で止まっていないものを使う: {}", crate::visible_line(t)));
                }
            }
            // 条件は、同じところで一緒に足した手順か仕事に付くものだけ
            let limits = ["if:", "continue-on-error:", "exclude:", "needs:", "strategy:", "concurrency:"];
            let own = block[..i].iter().any(|p| {
                let head = p.trim_start();
                depth(p) < depth(l) && (head.starts_with("- ") || (head.ends_with(':') && depth(p) == 2))
            });
            if limits.iter().any(|w| t.starts_with(w)) && !own {
                return Err(format!("前からある検査に、条件を付けた: {}", crate::visible_line(t)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CI: &str = "name: CI\non:\n  pull_request:\npermissions:\n  contents: read\njobs:\n  # 説明\n  nix:\n    \
        strategy:\n      matrix:\n        include:\n          - system: a\n    steps:\n      \
        - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7\n      - run: nix flake check\n";

    fn ci(from: &str, to: &str) -> Result<(), String> {
        assert!(CI.contains(from), "{from}");
        only_stronger(".github/workflows/ci.yml", Some(CI), Some(&CI.replacen(from, to, 1)))
    }

    #[test]
    fn a_workflow_is_stronger_only_when_checks_are_added() {
        let end = "      - run: nix flake check\n";
        let add = |s: &str| ci(end, &format!("{end}{s}"));
        assert_eq!(ci("  # 説明\n", ""), Ok(()));
        assert_eq!(ci("          - system: a\n", "          - system: a\n          - system: b\n"), Ok(()));
        assert_eq!(
            add("  apple:\n    runs-on: x\n    steps:\n      - name: a\n        if: always()\n        run: b\n"),
            Ok(())
        );
        let sha = "3dc140bfc76c49fbd4dd958429132e3746bcb086";
        assert_eq!(add(&format!("      - uses: a/b@{sha} # v1\n")), Ok(()));
        for bad in [
            add("      - uses: a/b@v1\n"),
            add("      - run: echo ${{ secrets.X }}\n"),
            add("  b:\n    permissions:\n      contents: write\n"),
            add("        if: false\n"),
            add("        continue-on-error: true\n"),
            add("      - run: echo A=1 >> \"$GITHUB_ENV\"\n"),
            ci(end, ""),
            ci(end, "      - run: nix flake check || true\n"),
            ci("  nix:\n", "  nix2:\n"),
            ci("  nix:\n", "  nix:\n    if: false\n"),
            ci("  pull_request:\n", "  pull_request:\n  push:\n"),
            ci("  contents: read\n", "  contents: write\n"),
            only_stronger(".github/workflows/new.yml", None, Some(CI)),
            only_stronger(".github/workflows/ci.yml", Some(CI), None),
            only_stronger("docs/SECURITY.md", Some("a"), Some("a\nb")),
            only_stronger(".github/CODEOWNERS", Some("a"), Some("a\nb")),
        ] {
            assert!(bad.is_err());
        }
    }

    #[test]
    fn a_policy_is_stronger_only_when_rules_ask_for_more() {
        let old = "[[rule]]\npaths = [\"**\"]\nchecks = [\"a\"]\n[[rule]]\npaths = [\"b\"]\n";
        let to = |new: &str| only_stronger(".garenne/policy.toml", Some(old), Some(new));
        assert_eq!(to(&format!("{old}verify = \"docs/verify/app.md\"\n")), Ok(()));
        assert_eq!(to(&format!("{old}[[rule]]\npaths = [\"ios\"]\nreview = [\"x\"]\n")), Ok(()));
        for new in [
            old.replace("[\"a\"]", "[]"),
            format!("{old}verify = \"none\"\n"),
            format!("{old}[[rule]]\npaths = [\"**\"]\ntest = \"none\"\n"),
            format!("{old}[[rule]]\npaths = [\"**\"]\nchecks = []\n"),
            "[[rule]]\npaths = [\"**\"]\nchecks = [\"a\"]\n".into(),
            format!("x = 1\n{old}"),
            "[[".into(),
        ] {
            assert!(to(&new).is_err(), "{new}");
        }
    }

    /// 過去の PR に当てる(手元だけ):`CRITERIA="<番号>:<マージの commit> …" cargo test … -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn past_changes() {
        let top = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let git = |args: &[&str]| crate::worktree::git(std::path::Path::new(top), args);
        for one in std::env::var("CRITERIA").unwrap().split_whitespace() {
            let (n, c) = one.split_once(':').unwrap();
            let files = git(&["diff", "--name-only", "--no-renames", &format!("{c}^1"), c]).unwrap();
            for f in files.lines().filter(|f| crate::permit::guards(f)) {
                let at = |r: &str| git(&["show", &format!("{r}:{f}")]).ok();
                println!("#{n}\t{f}\t{:?}", only_stronger(f, at(&format!("{c}^1")).as_deref(), at(c).as_deref()));
            }
        }
    }
}
