//! テストの片付け。サーバーと PTY ホストを止めたあと、garenne が自分で止めるはずのものが残っていれば、そのテストを失敗にして、何が
//! 残ったかを出す。テストが起動したダミー(`sleep` など)は止めて、数だけを出す。
//!
//! 残したままフォルダを消すと、残ったものが呼んだ `garenne` が、だれも止めないサーバーを始め、CI の最後の確かめ
//! (scripts/left-procs.sh)が、どのテストのせいかを言えずに失敗する

use garenne::test_support::{Proc, processes, signal};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

/// 片付けるときに残っていたもの
#[derive(Default, Debug)]
pub struct Left {
    /// garenne が自分で止めるはずのもの
    product: Vec<String>,
    /// テストの側が起動したもの(コマンドの名前と数)
    dummies: BTreeMap<String, usize>,
}

impl Left {
    /// 止めたダミーの数を出し、garenne のものが残っていたら、テストを失敗にする
    pub fn tell(self) {
        let test = std::thread::current().name().unwrap_or("?").to_string();
        if !self.dummies.is_empty() {
            let all: Vec<String> = self.dummies.iter().map(|(name, n)| format!("{name} {n}")).collect();
            // 成功したテストの分も CI のログに残るように、テストの出力としてためられない書き方をする
            let _ = writeln!(std::io::stderr(), "片付けで止めたダミー({test}):{}", all.join("、"));
        }
        if self.product.is_empty() {
            return;
        }
        let why = format!("garenne が止めるはずのものが残った({test}):\n{}", self.product.join("\n"));
        // もう失敗しているテストの片付けで panic すると、テスト全体が止まる
        if std::thread::panicking() { eprintln!("{why}") } else { panic!("{why}") }
    }
}

/// 見つけたもの
struct Kin {
    what: String,
    name: String,
    /// ワークフローの段のコマンドか、その子孫か
    step: bool,
    /// garenne が自分で止めるはずのものか
    product: bool,
}

/// このテストが起動したものと、その子孫
struct Started<'a> {
    dir: &'a Path,
    real: std::path::PathBuf,
    seen: HashMap<(u32, u64), Kin>,
}

impl Started<'_> {
    /// 環境変数 GARENNE_DATA_DIR がこのテストのフォルダの中を指すものと、テストのプロセスの子でフォルダを使うもの(macOS の
    /// `/bin/sh` は環境が読めない)。ほかは、引数や作業フォルダでは選ばない:中を開いている人のエディタなどを止めないように
    fn root(&self, p: &Proc) -> bool {
        let here = |at: &Path| at.starts_with(self.dir) || at.starts_with(&self.real);
        p.env("GARENNE_DATA_DIR").is_some_and(|d| here(&d))
            || (p.parent == std::process::id()
                && (p.cwd.as_deref().is_some_and(here) || p.argv.iter().any(|a| here(Path::new(a)))))
    }

    /// 終わったものを忘れ、増えたものを足す。増えたものを返す
    fn look(&mut self) -> Vec<(u32, u64)> {
        let all = processes();
        let now: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
        self.seen.retain(|(pid, start), _| now.get(pid).is_some_and(|p| p.start == *start));
        let mut new = Vec::new();
        loop {
            let before = new.len();
            for p in &all {
                if self.seen.contains_key(&(p.pid, p.start)) {
                    continue;
                }
                let parent = now.get(&p.parent).filter(|up| up.start <= p.start);
                let above = parent.and_then(|up| self.seen.get(&(up.pid, up.start)));
                if above.is_none() && !self.root(p) {
                    continue;
                }
                // ワークフローの段のコマンドは、見張り役(step-run)が子孫ごと止める
                let step = parent.is_some_and(|up| sub(up) == Some("step-run")) || above.is_some_and(|k| k.step);
                let up = parent.map_or("もういない".to_string(), |up| up.argv.join(" "));
                let what = format!("- PID {} {}\n  親:{} {up}", p.pid, p.argv.join(" "), p.parent);
                self.seen.insert((p.pid, p.start), Kin { what, name: base(p), step, product: step || own(p) });
                new.push((p.pid, p.start));
            }
            if new.len() == before {
                return new;
            }
        }
    }

    fn product_left(&self) -> Vec<String> {
        self.seen.values().filter(|k| k.product).map(|k| k.what.clone()).collect()
    }
}

fn base(p: &Proc) -> String {
    let name = |a: &String| Path::new(a).file_name().map(|n| n.to_string_lossy().into_owned());
    p.argv.first().and_then(name).unwrap_or_default()
}

/// garenne のサブコマンド
fn sub(p: &Proc) -> Option<&str> {
    (base(p) == "garenne").then(|| p.argv.get(1).map(String::as_str)).flatten()
}

/// サーバー・PTY ホスト・端末の解析器・見張り役
fn own(p: &Proc) -> bool {
    matches!(sub(p), Some("serve" | "pty-serve" | "step-run"))
        || matches!(base(p).as_str(), "garenne-pty" | "garenne-vt")
}

/// サーバー `core` と、`dir` の PTY ホストを止め、残ったものを調べてから、全部止める。`grace` は、garenne が自分で後始末をするのを
/// 待つ長さ。時間で決めるわけ:残ったものが、いつか終わるのか、終わらないのかを、知る方法が無い
pub fn stop(core: &mut Child, dir: &Path, grace: Duration) -> Left {
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
    let mut all = Started { dir, real, seen: HashMap::new() };
    all.look();
    no_new_server(dir);
    let _ = core.kill();
    let _ = core.wait();
    // PTY ホストは、サーバーが終わっても残る作りなので、ここで止める
    let holder = std::fs::read_to_string(dir.join("pty.pid")).ok().and_then(|p| p.trim().parse::<u32>().ok());
    for (pid, start) in all.seen.keys().filter(|(pid, _)| Some(*pid) == holder) {
        signal(*pid, *start, libc::SIGTERM);
    }
    let until = Instant::now() + grace;
    all.look();
    while !all.product_left().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        all.look();
    }
    let mut left = Left { product: all.product_left(), ..Default::default() };
    for k in all.seen.values().filter(|k| !k.product) {
        *left.dummies.entry(k.name.clone()).or_default() += 1;
    }
    // 先に全部を一時停止し、新しい子が見つからなくなってから止める。親を先に止めると、一覧のあとに生まれた子をたどれない
    let (mut paused, mut none) = (HashSet::new(), 0);
    let until = Instant::now() + Duration::from_secs(10);
    while none < 2 {
        if Instant::now() > until {
            left.product.extend(all.seen.values().map(|k| format!("{}\n  (止められない)", k.what)));
            break;
        }
        all.look();
        none = if all.seen.is_empty() { none + 1 } else { 0 };
        let new: Vec<(u32, u64)> = all.seen.keys().copied().filter(|p| paused.insert(*p)).collect();
        new.iter().for_each(|(pid, start)| signal(*pid, *start, libc::SIGSTOP));
        if new.is_empty() {
            all.seen.keys().for_each(|(pid, start)| signal(*pid, *start, libc::SIGKILL));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    left
}

/// 止めているあいだに、新しいサーバーを始めさせない(記録のファイルを開けなければ、始めずにエラーになる)。ちょうど始めようとしている
/// ものが、ファイルを作り直すことがあるので、フォルダにできるまで、何度か試す
fn no_new_server(dir: &Path) {
    let log = dir.join("core.sock.log");
    for _ in 0..100 {
        if std::fs::create_dir(&log).is_ok() || log.is_dir() {
            return;
        }
        let _ = std::fs::remove_file(&log);
    }
}

mod tests {
    use super::*;
    use crate::harness::*;

    #[test]
    fn what_keeps_calling_garenne_is_stopped_and_counted() {
        let mut l = Launcher::new();
        let dir = l.core.dir.clone();
        // ペインが閉じても終わらず、garenne を呼び続けるもの。環境は、macOS の /bin/sh では読めない。もう1つは、環境を空にしたもの。
        // 止められなかったときも、いつかは自分で終わる
        let (script, pids) = (dir.join("caller"), dir.join("pids"));
        let body = format!(
            "trap '' HUP TERM\nenv -i \"$(command -v sleep)\" 60 &\necho $$ $! > '{p}.new'; mv '{p}.new' '{p}'\n\
             n=0; while [ $n -lt 300 ]; do '{}' asks; sleep 0.1; n=$((n+1)); done\n",
            env!("CARGO_BIN_EXE_garenne"),
            p = pids.display()
        );
        std::fs::write(&script, body).unwrap();
        let mut queue = crate::queue::queue_run(&l, None, &["--", "/bin/sh", script.to_str().unwrap()]);
        let until = Instant::now() + Duration::from_secs(60);
        while !pids.exists() {
            assert!(Instant::now() < until && queue.try_wait().unwrap().is_none(), "呼び続けるものが始まらない");
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = std::fs::read_to_string(&pids).unwrap();
        let left = stop(&mut l.core.child, &dir, Duration::from_secs(10));
        // `queue run` は、渡したコマンドに替わる。終わっていれば回収して、動いていないとみなされるようにする
        let _ = queue.try_wait();
        let alive = started.split_whitespace().filter(|p| alive(p.parse().unwrap())).count();
        let _ = queue.kill();
        let _ = queue.wait();
        assert_eq!((alive, &left.product), (0, &Vec::new()));
        assert!(left.dummies.get("sh").is_some_and(|n| *n >= 1), "{left:?}");
    }

    #[test]
    fn a_server_left_behind_is_told_with_its_command_and_parent() {
        let mut c = start();
        let other = c.dir.join("other");
        std::fs::create_dir(&other).unwrap();
        let mut second = spawn_core(&other);
        wait_sock(&other.join("core.sock"));
        let left = stop(&mut c.child, &c.dir, Duration::from_millis(300));
        let _ = second.wait();
        let [what] = &left.product[..] else { panic!("{left:?}") };
        assert!(what.contains(&format!("PID {} ", second.id())) && what.contains("garenne serve"), "{what}");
        assert!(what.contains(&format!("親:{}", std::process::id())), "{what}");
    }
}
