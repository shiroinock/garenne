//! エージェントの立てたブラウザだけを止め、人のものには触らない

use crate::harness::*;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// ブラウザの振り。場所と名前だけが Chrome で、中身は知らせを待ち続ける garenne(窓は出さない)
fn browser(l: &Launcher) -> std::path::PathBuf {
    let dir = l.core.dir.join("Google Chrome.app/Contents/MacOS");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("Google Chrome");
    std::fs::copy(env!("CARGO_BIN_EXE_garenne"), &exe).unwrap();
    exe
}

fn found(l: &Launcher) -> Vec<Value> {
    let text = std::fs::read_to_string(l.core.data().join("windows.jsonl")).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn only_the_browser_of_an_agent_is_stopped() {
    let l = Launcher::with_env(&[("GARENNE_WINDOWS_POLL_MS", "50")]);
    let exe = browser(&l);
    // エージェントの振り:`browse` と頼まれたら、間にシェルを挟んで立てる
    let claude = l.core.dir.join("bin/claude");
    let body = std::fs::read_to_string(&claude).unwrap();
    let run = format!(
        "case \"$*\" in *browse*) sh -c '\"{}\" inbox --follow --session \"$GARENNE_SESSION_ID\" >/dev/null; echo $? > \"{}\"; sleep 600' & ;; esac\nexec sleep 600\n",
        exe.display(),
        l.core.dir.join("ended").display()
    );
    assert!(body.contains("exec sleep 600\n"));
    std::fs::write(&claude, body.replace("exec sleep 600\n", &run)).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    // 人のブラウザ:同じ実行ファイルを、エージェントの外で立てる
    let person = ok(&l.cli(&["start", "claude", "x"])).trim().to_string();
    let mut mine = Command::new(&exe)
        .args(["inbox", "--follow", "--session", &person])
        .env("GARENNE_CORE_SOCK", l.core.sock())
        .env("GARENNE_DATA_DIR", l.core.data())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let agent = ok(&l.cli(&["start", "claude", "browse"])).trim().to_string();

    let until = Instant::now() + Duration::from_secs(60);
    // 止めてから記録するので、両方を待つ
    let ended = || std::fs::read_to_string(l.core.dir.join("ended")).is_ok_and(|s| s.ends_with('\n'));
    while !ended() || found(&l).is_empty() {
        assert!(Instant::now() < until, "止まらない: {:?}\n{}", found(&l), l.log());
        std::thread::sleep(Duration::from_millis(30));
    }
    // SIGKILL で終わった
    assert_eq!(std::fs::read_to_string(l.core.dir.join("ended")).unwrap().trim(), "137");
    let got = found(&l);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!((got[0]["session"].as_str(), got[0]["what"].as_str()), (Some(agent.as_str()), Some("stopped")));
    assert_eq!(got[0]["app"], "Google Chrome");
    // 立てたエージェントに、わけが届く
    let told = loop {
        let n = inbox_json(&l.core, &agent);
        if !n.is_empty() {
            break n;
        }
        assert!(Instant::now() < until, "わけが届かない");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert!(told[0]["body"].as_str().unwrap().contains("--headless"), "{told:?}");
    // 人のシェルのペイン(持ち手の先)から立てたもの:エージェントが動いたあとに立てても、触らない
    let shown = l.core.dir.join("pane-ended");
    let line =
        format!("'{}' inbox --follow --session {person} > /dev/null; echo x > '{}'", exe.display(), shown.display());
    let req = garenne_pty::proto::Request {
        v: garenne_pty::proto::VERSION,
        op: garenne_pty::proto::Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), line],
            cwd: None,
            env: Some(
                [("PATH", "/usr/bin:/bin".to_string()), ("GARENNE_CORE_SOCK", l.core.sock().display().to_string())]
                    .into_iter()
                    .chain([("GARENNE_DATA_DIR", l.core.data().display().to_string())])
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    };
    assert_eq!(raw(&l.core.dir.join("pty.sock"), &req)["ok"], true);
    std::thread::sleep(Duration::from_secs(2));
    assert!(!shown.exists(), "人のペインのブラウザを止めた");
    assert!(found(&l).iter().all(|f| f["what"] != "stopped" || f["session"] == agent.as_str()), "{:?}", found(&l));
    // 人のものと、エージェントは動いている
    assert!(mine.try_wait().unwrap().is_none(), "人のブラウザまで止めた");
    let _ = mine.kill();
    let _ = mine.wait();
    assert!(l.sessions().iter().all(|s| s["state"] == "running"), "{:?}", l.sessions());
}

/// 入口の包みは、エージェントの PATH だけに置き、人の画面に出る使い方を断る
#[test]
fn gates_refuse_to_open_things() {
    let l = Launcher::new();
    let gate = |args: &[&str]| l.cli(&[&["window-gate"], args].concat());
    for args in [&["open", "-a", "Safari"][..], &["open", "https://example.com/x"], &["osascript", "-e", "activate"]] {
        let o = gate(args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("人が作業している画面"), "{o:?}");
    }
    // 断った回数だけ残り、引数は残らない
    let kept = std::fs::read_to_string(l.core.data().join("window-gates.jsonl")).unwrap();
    assert_eq!(kept.lines().count(), 3, "{kept}");
    assert!(kept.contains("\"refused\"") && !kept.contains("Safari") && !kept.contains("example.com"), "{kept}");
    assert_eq!(gate(&["rm", "x"]).status.code(), Some(2), "知らない道具は流さない");
}

/// エージェントの呼ぶ codex は、1回で終わる実行なら履歴に残さない形になる。人のペインのラッパーと重なっていても、互いに呼び続けない
#[test]
fn codex_run_by_agents_leaves_no_history() {
    let l = Launcher::new();
    let dir = &l.core.dir;
    ok(&l.cli(&["start", "claude", "x"]));
    let garenne = l.out("claude").iter().find_map(|l| l.strip_prefix("ENV GARENNE=").map(String::from)).unwrap();
    let gate = std::path::Path::new(&garenne).parent().unwrap().to_path_buf();
    // 人のペインのラッパーと、引数を書くだけの本物の振り
    ok(&l.cli(&["shell-setup"]));
    let wrap = l.core.data().join("wrap/bin");
    assert!(wrap.join("codex").exists());
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("codex"), "#!/bin/sh\necho \"$*\"\n").unwrap();
    std::fs::set_permissions(real.join("codex"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |dirs: &[&std::path::Path], args: &[&str]| {
        let path: Vec<_> = dirs.iter().map(|d| d.display().to_string()).collect();
        let o = Command::new("codex")
            .args(args)
            .env("PATH", format!("{}:{}", path.join(":"), std::env::var("PATH").unwrap()))
            .env("GARENNE_WRAP_DIR", &wrap)
            .env("GARENNE_AGENT", "1")
            .env("GARENNE_SESSION_ID", "claude-x")
            .env("GARENNE_DATA_DIR", l.core.data())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        ok(&o).trim().to_string()
    };
    for dirs in [[gate.as_path(), &wrap, &real], [&wrap, gate.as_path(), &real]] {
        assert_eq!(run(&dirs, &["exec", "hi"]), "exec --ephemeral hi", "{dirs:?}");
        assert_eq!(run(&dirs, &["review", "--base", "main"]), "exec --ephemeral review --base main");
        assert_eq!(run(&dirs, &["login", "status"]), "login status", "ほかはそのまま");
    }
    // データの置き場が違っても(試験など)、ほかの包みやラッパーを本物とみなして、呼び続けない
    let twice = dir.join("twice");
    std::fs::create_dir(&twice).unwrap();
    std::fs::copy(gate.join("codex"), twice.join("codex")).unwrap();
    std::os::unix::fs::symlink(&garenne, twice.join("garenne")).unwrap();
    let path = [&gate, &twice, &wrap, &real].map(|d| d.display().to_string()).join(":");
    let mut other = Command::new(gate.join("codex"))
        .arg("app-server")
        // 包みは `dirname` などを使う(Nix の検査の中では、元の PATH にしか無い)
        .env("PATH", format!("{path}:{}", std::env::var("PATH").unwrap()))
        .env("GARENNE_DATA_DIR", dir.join("elsewhere"))
        .env("GARENNE_AGENT", "1")
        .env_remove("GARENNE_WRAP_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while other.try_wait().unwrap().is_none() {
        if Instant::now() > until {
            let _ = other.kill();
            panic!("包みどうしが呼び続けている");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(String::from_utf8_lossy(&other.wait_with_output().unwrap().stdout), "app-server\n");
    // 包みを知らない古い版に戻しても、本物が流れる
    let old = dir.join("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::copy(gate.join("codex"), old.join("codex")).unwrap();
    std::fs::write(old.join("garenne"), "#!/bin/sh\nexit 2\n").unwrap();
    std::fs::set_permissions(old.join("garenne"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(run(&[&old, &real], &["exec", "hi"]), "exec hi");
    // エージェントの外(人のペイン)では、何も足さない
    assert_eq!(run(&[&wrap, &real], &["exec", "hi"]), "exec hi");
    let kept = std::fs::read_to_string(l.core.data().join("codex-gates.jsonl")).unwrap();
    assert_eq!(kept.lines().count(), 4, "{kept}");
    assert!(!kept.contains("hi"), "引数は残さない: {kept}");
}

/// xcrun の包みは、シミュレーターを立てる頼みだけを断り、ほかは PATH の後ろの本物に、そのまま渡す
#[cfg(target_os = "macos")]
#[test]
fn xcrun_run_by_agents_does_not_start_simulators() {
    let l = Launcher::new();
    ok(&l.cli(&["start", "claude", "x"]));
    let garenne = l.out("claude").iter().find_map(|l| l.strip_prefix("ENV GARENNE=").map(String::from)).unwrap();
    let gate = std::path::Path::new(&garenne).parent().unwrap().to_path_buf();
    // 包みが重なっていても(セッションと段)、互いに呼び続けない
    let twice = l.core.dir.join("twice");
    let real = l.core.dir.join("real");
    for d in [&twice, &real] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::copy(gate.join("xcrun"), twice.join("xcrun")).unwrap();
    std::os::unix::fs::symlink(&garenne, twice.join("garenne")).unwrap();
    std::fs::write(real.join("xcrun"), "#!/bin/sh\nfor a; do echo \"[$a]\"; done\nexit 3\n").unwrap();
    std::fs::set_permissions(real.join("xcrun"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str]| {
        let (a, b) = (gate.display(), twice.display());
        let path = format!("{a}:{b}:{a}:{b}:{}:/usr/bin:/bin", real.display());
        let mut c = Command::new(gate.join("xcrun"));
        c.args(args).env("PATH", path).env("GARENNE_DATA_DIR", l.core.data()).env_remove("GARENNE_QUEUE_WEIGHT");
        c.stdin(Stdio::null()).output().unwrap()
    };
    let o = run(&["simctl", "boot", "X"]);
    assert_eq!((o.status.code(), o.stdout.len()), (Some(1), 0), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("sim with"), "{o:?}");
    for args in [&["simctl", "io", "X", "screenshot", "a b.png"][..], &["--find", "*"], &["swift", "test"]] {
        let o = run(args);
        let want: String = args.iter().map(|a| format!("[{a}]\n")).collect();
        assert_eq!((o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned()), (Some(3), want), "{o:?}");
    }
    // 前の版に戻しても、余計な文を出さずに流す
    let old = l.core.dir.join("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::copy(gate.join("xcrun"), old.join("xcrun")).unwrap();
    std::fs::write(old.join("garenne"), "#!/bin/sh\necho '知らない道具' >&2\nexit 2\n").unwrap();
    std::fs::set_permissions(old.join("garenne"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = Command::new(old.join("xcrun"));
    c.args(["simctl", "list"]).env("PATH", format!("{}:{}:/usr/bin:/bin", old.display(), real.display()));
    let o = c.stdin(Stdio::null()).output().unwrap();
    assert_eq!((String::from_utf8_lossy(&o.stdout).as_ref(), o.stderr.len()), ("[simctl]\n[list]\n", 0), "{o:?}");
}

/// エージェントの呼ぶ git は、枠を持つリポジトリの共用の設定を書き換えない。ふだんの仕事と、試しのリポジトリは止めない
#[test]
fn git_run_by_agents_keeps_the_shared_settings() {
    let l = Launcher::new();
    ok(&l.cli(&["start", "claude", "x"]));
    let garenne = l.out("claude").iter().find_map(|l| l.strip_prefix("ENV GARENNE=").map(String::from)).unwrap();
    let gate = std::path::Path::new(&garenne).parent().unwrap().to_path_buf();
    // 枠の置き場に worktree を持つリポジトリと、持たない試しのもの
    let repo = repo_with_origin(&l.core.dir);
    let slot = l.core.dir.join("wt/a/slot-1");
    git_in(&repo, &["worktree", "add", "-q", "-b", "work", slot.to_str().unwrap()]);
    let toy = l.core.dir.join("toy");
    std::fs::create_dir(&toy).unwrap();
    git_in(&toy, &["init", "-q"]);
    let odd = l.core.dir.join("odd");
    std::fs::create_dir_all(odd.join("git")).unwrap();
    let config = || std::fs::read_to_string(repo.join(".git/config")).unwrap();
    let before = config();
    let run = |dir: &std::path::Path, script: &str| {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]).current_dir(dir).stdin(Stdio::null());
        // `git` という名前のフォルダがあっても、本物と間違えない
        c.env("PATH", format!("{}:{}:{}", gate.display(), odd.display(), std::env::var("PATH").unwrap()));
        c.envs(LOCAL_GIT);
        // 試しのために置き場を変えても、守るリポジトリは変わらない
        c.env("GARENNE_WORKTREES", "/nowhere").env("GARENNE_DATA_DIR", l.core.data());
        c.env("REPO", &repo).env("TOY", &toy).output().unwrap()
    };
    for bad in [
        "slot=; git -C \"$slot\" remote set-url origin /tmp/x",
        "slot=; git -C \"$slot\" config url./tmp/x.insteadOf https://github.com/me/proj",
        "git config user.email other@example.com",
        "git config core.hooksPath hooks",
        "git remote add other /tmp/x",
        "git config user.name t --global",
        "cd / && git config -zf \"$REPO/.git/config\" user.name t",
        "git config --add remote.origin.url \"$(git config remote.origin.url)\"",
        "GIT_CONFIG=/dev/null git remote set-url origin /tmp/x",
        "cd / && git config -f\"$REPO/.git/config\" user.name t",
        "git config --file \"$REPO/.git/config\" user.name t",
        "cd / && git -C \"$REPO\" config --unset remote.origin.url",
    ] {
        let o = run(&slot, bad);
        assert_eq!(o.status.code(), Some(1), "{bad}: {o:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("共用のリポジトリの設定"), "{bad}: {o:?}");
        assert_eq!(config(), before, "{bad}");
    }
    for good in [
        "test \"$(git remote get-url origin)\" = \"$(git config remote.origin.url)\"",
        "echo x > x && git add x && git -c user.name=t -c user.email=t@example.com commit -qm 'config remote'",
        "git push -q -u origin work && git fetch -q origin && git config branch.work.description d",
        "git -C \"$TOY\" remote add origin /tmp/x && git -C \"$TOY\" config user.name t",
        "cd \"$TOY\" && git -C '' remote set-url origin /tmp/y",
        "git config -f\"$TOY/x.cfg\" user.name t && test \"$(git config -t bool core.bare)\" = false",
        "GIT_CONFIG=\"$TOY/y.cfg\" git config user.name t",
        "git config -zf \"$TOY/z.cfg\" user.name t",
        "git remote set-url origin \"$(git config remote.origin.url)\" && git config core.bare false && git config --bool core.bare false && git config --replace-all core.bare false",
        "cp -R \"$REPO\" \"$TOY/copy\" && git -C \"$TOY/copy\" remote set-url origin /tmp/z",
        // 呼んだ人の環境変数を変えない
        "export old=a me=b d=c real=e; test \"$(git -c alias.x='!echo $old$me$d$real' x)\" = abce",
        "printf 'a b\\n' | git hash-object --stdin | grep -q .",
    ] {
        ok(&run(&slot, good));
    }
    assert!(config().contains("[branch \"work\"]"), "{}", config());
    assert_eq!(git_in(&toy, &["remote", "get-url", "origin"]), "/tmp/y");
    let kept = std::fs::read_to_string(l.core.data().join("window-gates.jsonl")).unwrap();
    assert!(kept.lines().count() == 12 && !kept.contains("/tmp/x"), "{kept}");
    // 本物の終わり方を、そのまま返す
    assert_eq!(run(&slot, "git rev-parse --verify -q nothing").status.code(), Some(1));
    // 包みを知らない前の版に戻しても、止まらない
    let old = l.core.dir.join("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::copy(gate.join("git"), old.join("git")).unwrap();
    std::fs::write(old.join("garenne"), "#!/bin/sh\necho '知らない' >&2\nexit 2\n").unwrap();
    std::fs::set_permissions(old.join("garenne"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", old.display(), std::env::var("PATH").unwrap());
    let o =
        Command::new("git").args(["config", "user.name", "t"]).current_dir(&toy).env("PATH", path).output().unwrap();
    assert!(o.status.success() && o.stderr.is_empty(), "{o:?}");
}
