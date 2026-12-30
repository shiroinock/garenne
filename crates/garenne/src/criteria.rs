//! 「CI の設定を、強めるだけの変更か」を、中身だけから計算する。
//!
//! 人に聞くのを減らせるかを確かめるための、下調べ。**答えは記録するだけで、マージにも、聞くかどうかにも使わない。**
//!
//! 危ない書き方を並べて除くのでは、漏れが終わらない(引用符付きのキー・`shell:`・`exit 0`・手順の移し替えなど)。だから、強めたと言い切れる
//! 形を2つだけ決め、ほかは全部「聞く」にする。
//!
//! - 検査を動かす環境(`matrix` の `system` と `runner` の組)を足した
//! - 前の中身を1行も変えず、終わりに、新しい仕事を足した。使うのは、前からある `uses` とコマンドだけ

/// `path` の、前の中身 `old` と後の中身 `new`(無ければ None)が、強めるだけの変更か。違えば、そのわけ
pub fn only_stronger(path: &str, old: Option<&str>, new: Option<&str>) -> Result<(), String> {
    let (Some(old), Some(new)) = (old, new) else { return Err("ファイルを足したか、消した".into()) };
    match path {
        p if p.starts_with(".github/workflows/") && (p.ends_with(".yml") || p.ends_with(".yaml")) => workflow(old, new),
        _ => Err("強さを計算できないファイル".into()),
    }
}

fn workflow(old: &str, new: &str) -> Result<(), String> {
    // `run: |` の中の `#` の行や空の行は、コマンドの一部でもあるが、変えても強さは変わらない
    let code = |s: &str| -> Vec<String> {
        let real = |l: &&str| !l.trim().is_empty() && !l.trim_start().starts_with('#');
        s.lines().filter(real).map(|l| l.trim_end().into()).collect()
    };
    // `\` で次の行に続くコマンドの途中に説明の行を挟むと、そこで切れて別のコマンドになる
    let notes = |s: &str| s.lines().filter(|l| l.trim_start().starts_with('#')).map(String::from).collect::<Vec<_>>();
    if notes(old) != notes(new) && new.lines().any(|l| l.trim_end().ends_with('\\')) {
        return Err("続きの行があるファイルの、説明の行を変えた".into());
    }
    let (old, new) = (code(old), code(new));
    // 1つの差だけを見る:頭と終わりの同じところを除いた、残り
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    if head + tail != old.len() {
        return Err("前からある行を、消したか変えた".into());
    }
    let added = &new[head..new.len() - tail];
    if added.is_empty() {
        return Ok(());
    }
    if tail == 0 { new_jobs(&old, added) } else { more_systems(&old[..head], added) }
}

fn depth(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

fn word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// すぐ前の組と同じ形の、`- system: …` と `runner: …` の組だけ
fn more_systems(before: &[String], added: &[String]) -> Result<(), String> {
    let pair = |a: &str, b: &str| -> Option<usize> {
        let (s, r) = (a.trim_start().strip_prefix("- system: ")?, b.trim_start().strip_prefix("runner: ")?);
        let ok = word(s) && word(r) && r != "self-hosted" && depth(b) == depth(a) + 2;
        ok.then(|| depth(a))
    };
    let no = || Err("前からある検査の、途中に足した".to_string());
    let [.., a, b] = before else { return no() };
    let Some(at) = pair(a, b) else { return no() };
    let same = added.len() % 2 == 0 && added.chunks(2).all(|c| pair(&c[0], &c[1]) == Some(at));
    if same { Ok(()) } else { no() }
}

/// 終わりに足した、新しい仕事だけ。前からある仕事には触れないので、見るのは、足した仕事が持つ力
fn new_jobs(old: &[String], added: &[String]) -> Result<(), String> {
    // 全体の権限は、読むだけ(仕事が自分で書かなければ、これを受け継ぐ)
    let at = |k: &str| old.iter().position(|l| l == k);
    let (Some(p), Some(jobs)) = (at("permissions:"), at("jobs:")) else {
        return Err("全体の権限が、読むだけと決まっていない".into());
    };
    let own: Vec<&str> = old[p + 1..].iter().take_while(|l| depth(l) > 0).map(|l| l.trim()).collect();
    if own != ["contents: read"] || p > jobs {
        return Err("全体の権限が、読むだけと決まっていない".into());
    }
    // 仕事の並びが、ファイルの終わりにあること(あとに別の設定があると、そちらの続きになる)
    if old[jobs + 1..].iter().any(|l| depth(l) < 2) || depth(&added[0]) != 2 {
        return Err("新しい仕事を足しただけではない".into());
    }
    // 仕事と手順のキーは、並べたものだけ。値は、どれも1行か、`run: |` の中身
    const JOB: [&str; 4] = ["runs-on", "timeout-minutes", "env", "steps"];
    const STEP: [&str; 6] = ["name", "uses", "with", "if", "env", "run"];
    let used: Vec<&str> = old.iter().filter_map(|l| uses(l)).collect();
    let mut inner: Option<usize> = None;
    for l in added {
        let (d, t) = (depth(l), l.trim_start());
        // `run: |`・`with:`・`env:` の中身
        if inner.is_some_and(|i| d > i) {
            if ["secrets", "github.token", "GITHUB_TOKEN"].iter().any(|w| t.contains(w)) {
                return Err("足した仕事が、鍵を使う".into());
            }
            continue;
        }
        inner = None;
        let bad = || Err(format!("足した仕事に、強めたと言い切れない行がある: {}", crate::visible_line(t)));
        if d == 2 {
            let name = t.strip_suffix(':').filter(|n| word(n));
            if name.is_none_or(|n| old.iter().any(|o| o.trim_start().trim_end_matches(':') == n)) {
                return bad();
            }
            continue;
        }
        let (key, value) = match t.trim_start_matches("- ").split_once(':') {
            Some((k, v)) if word(k) => (k, v.trim()),
            _ => return bad(),
        };
        let known = if d == 4 { JOB.contains(&key) } else { d >= 6 && STEP.contains(&key) };
        if !known || t.contains("secrets") || t.contains("github.token") {
            return bad();
        }
        // キャッシュやリリースに書くものを、新しく持ち込まない
        if key == "uses" && !uses(l).is_some_and(|u| used.contains(&u)) {
            return bad();
        }
        if key == "runs-on" && (!word(value) || value == "self-hosted") {
            return bad();
        }
        if matches!(key, "env" | "with" | "run") {
            inner = Some(d + if t.starts_with("- ") { 2 } else { 0 });
        }
    }
    Ok(())
}

/// `uses:` の行の、使うもの
fn uses(l: &str) -> Option<&str> {
    let u = l.trim_start().trim_start_matches("- ").strip_prefix("uses:")?;
    u.split_whitespace().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "3d3c42e5aac5ba805825da76410c181273ba90b1";

    fn base() -> String {
        format!(
            "name: CI\non:\n  pull_request:\npermissions:\n  contents: read\ncache-mode: read\njobs:\n  # 説明\n  nix:\n    \
             strategy:\n      matrix:\n        include:\n          - system: a\n            runner: r1\n    steps:\n      \
             - uses: actions/checkout@{SHA} # v7\n      - name: build\n        run: |\n          args=()\n          nix build\n"
        )
    }

    const JOB: &str = "  apps:\n    runs-on: xcode-27\n    timeout-minutes: 40\n    env:\n      A: b\n    steps:\n";

    #[test]
    fn only_two_shapes_count_as_stronger() {
        let ci = |new: &str| only_stronger(".github/workflows/ci.yml", Some(&base()), Some(new));
        let at = |from: &str, to: &str| {
            assert!(base().contains(from), "{from}");
            ci(&base().replacen(from, to, 1))
        };
        let end = |s: &str| ci(&(base() + s));
        let job = |s: &str| end(&format!("{JOB}{s}"));
        assert_eq!(at("  # 説明\n", ""), Ok(()));
        let pair = "            runner: r1\n";
        assert_eq!(at(pair, &format!("{pair}          - system: b\n            runner: macos-26\n")), Ok(()));
        let checkout =
            format!("      - uses: actions/checkout@{SHA} # v7\n        with:\n          persist-credentials: false\n");
        let step = "      - name: x\n        if: ${{ !cancelled() }}\n        run: |\n          for c in a b; do\n            y\n          done\n";
        assert_eq!(job(&format!("{checkout}{step}")), Ok(()));

        let nix = "        run: |\n";
        for (what, bad) in [
            ("消す", at("          nix build\n", "")),
            ("変える", at("nix build\n", "nix build || true\n")),
            ("先に終わる", at(nix, &format!("{nix}          exit 0\n"))),
            ("シェルを替える", end("        shell: bash -c true {0}\n")),
            ("全体の既定を足す", end("defaults:\n  run:\n    shell: bash -c true {0}\n")),
            ("別の手順に移す", at(nix, &format!("        run: 'true'\n      - name: old\n        if: false\n{nix}"))),
            ("条件", at("  nix:\n", "  nix:\n    if: false\n")),
            ("引用符付きの条件", at("  nix:\n", "  nix:\n    'if': false\n")),
            ("前からある仕事に手順を足す", end("      - run: x\n")),
            ("起動のきっかけ", at("  pull_request:\n", "  pull_request:\n  push:\n")),
            ("権限", at("  contents: read\n", "  contents: write\n")),
            (
                "自分の機械で動かす",
                at(pair, &format!("{pair}          - system: b\n            runner: self-hosted\n")),
            ),
            ("組でない", at(pair, &format!("{pair}            x: y\n"))),
            ("止まっていない uses", job("      - uses: a/b@v1\n")),
            ("中かっこの uses", job("      - { uses: a/b@main }\n")),
            ("キャッシュに書く", job(&format!("      - uses: actions/cache/save@{SHA}\n"))),
            ("仕事の権限", end("  b:\n    permissions:\n      contents: write\n    steps:\n")),
            ("仕事の権限(1行)", end("  b:\n    permissions: write-all\n")),
            ("鍵", job("      - run: echo ${{ secrets.X }}\n")),
            ("env の鍵", job("      - env:\n          T: ${{ secrets.X }}\n        run: x\n")),
            ("トークン", job("      - env:\n          T: ${{ github.token }}\n        run: x\n")),
            ("environment", end("  b:\n    environment: release\n    steps:\n")),
            ("前からある名前", end("  b:\n    name: nix(a)\n    steps:\n")),
            ("同じ仕事", end("  nix:\n    steps:\n")),
            ("待ち合わせ", end("  b:\n    needs: nix\n    steps:\n")),
            ("足したファイル", only_stronger(".github/workflows/new.yml", None, Some(&base()))),
            ("消したファイル", only_stronger(".github/workflows/ci.yml", Some(&base()), None)),
            (
                "続きの行を切る",
                only_stronger(
                    ".github/workflows/ci.yml",
                    Some(&base().replace("nix build\n", "nix build \\\n            --check\n")),
                    Some(&base().replace("nix build\n", "nix build \\\n            # x\n            --check\n")),
                ),
            ),
            ("文書", only_stronger("docs/SECURITY.md", Some("a"), Some("a\nb"))),
            ("方針", only_stronger(".garenne/policy.toml", Some("a = 1"), Some("a = 1\nb = 1"))),
            ("スクリプト", only_stronger("scripts/ci-cache.sh", Some("a"), Some("a\nb"))),
        ] {
            assert!(bad.is_err(), "「進めてよい」と言った: {what}");
        }
        // 全体の権限が書けるものなら、仕事を足すだけでも聞く
        let wide = base().replace("contents: read", "contents: write");
        let more = format!("{wide}{JOB}{checkout}");
        assert!(only_stronger(".github/workflows/ci.yml", Some(&wide), Some(&more)).is_err());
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
