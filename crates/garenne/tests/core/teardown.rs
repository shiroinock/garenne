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

    /// 終わったものを忘れ、増えたものを足す。起動してから別のコマンドに替わる(exec)ことがあるので、分類は毎回やり直す
    fn look(&mut self) {
        let all = processes();
        let now: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
        self.seen.retain(|(pid, start), _| now.get(pid).is_some_and(|p| p.start == *start));
        // 親の分類が決まると子の分類も変わるので、変わらなくなるまで見る
        loop {
            let mut changed = false;
            for p in &all {
                let id = (p.pid, p.start);
                let parent = now.get(&p.parent).filter(|up| up.start <= p.start);
                let above = parent.and_then(|up| self.seen.get(&(up.pid, up.start)));
                let before = self.seen.get(&id);
                if before.is_none() && above.is_none() && !self.root(p) {
                    continue;
                }
                // ワークフローの段のコマンドは、見張り役(step-run)が子孫ごと止める。親が先に終わっても、前に見た分類か、環境の印で分かる
                let step = before.is_some_and(|k| k.step)
                    || above.is_some_and(|k| k.step)
                    || parent.is_some_and(|up| sub(up) == Some("step-run"))
                    || p.env("GARENNE_STEP_MARK").is_some();
                let product = step || own(p);
                let up = parent.map_or("もういない".to_string(), |up| up.argv.join(" "));
                let what = format!("- PID {} {}\n  親:{} {up}", p.pid, p.argv.join(" "), p.parent);
                changed |= before.is_none_or(|k| (k.step, k.product) != (step, product));
                self.seen.insert(id, Kin { what, name: base(p), step, product });
            }
            if !changed {
                return;
            }
        }
    }

    fn product(&self) -> impl Iterator<Item = ((u32, u64), String)> {
        self.seen.iter().filter(|(_, k)| k.product).map(|(id, k)| (*id, k.what.clone()))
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
    let mut left = Left::default();
    if !no_new_server(dir) {
        left.product.push("- 新しいサーバーを始めさせないようにできなかった".into());
    }
    let _ = core.kill();
    let _ = core.wait();
    // PTY ホストは、サーバーが終わっても残る作りなので、ここで止める
    let holder = std::fs::read_to_string(dir.join("pty.pid")).ok().and_then(|p| p.trim().parse::<u32>().ok());
    for (pid, start) in all.seen.keys().filter(|(pid, _)| Some(*pid) == holder) {
        signal(*pid, *start, libc::SIGTERM);
    }
    let until = Instant::now() + grace;
    all.look();
    while all.product().next().is_some() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        all.look();
    }
    for k in all.seen.values().filter(|k| !k.product) {
        *left.dummies.entry(k.name.clone()).or_default() += 1;
    }
    // 先に全部を一時停止し、新しい子が見つからなくなってから止める。親を先に止めると、一覧のあとに生まれた子をたどれない
    let (mut paused, mut none, mut product) = (HashSet::new(), 0, HashMap::new());
    let until = Instant::now() + Duration::from_secs(10);
    while none < 2 {
        all.look();
        // ここで初めて現れたものも、残ったものとして出す
        product.extend(all.product());
        none = if all.seen.is_empty() { none + 1 } else { 0 };
        let late = Instant::now() > until;
        let new: Vec<(u32, u64)> = all.seen.keys().copied().filter(|p| paused.insert(*p)).collect();
        if new.is_empty() || late {
            all.seen.keys().for_each(|(pid, start)| signal(*pid, *start, libc::SIGKILL));
            std::thread::sleep(Duration::from_millis(5));
        } else {
            new.iter().for_each(|(pid, start)| signal(*pid, *start, libc::SIGSTOP));
        }
        if late {
            left.product.extend(all.seen.values().map(|k| format!("{}\n  (10 秒かけても止め切れない)", k.what)));
            break;
        }
    }
    left.product.extend(product.into_values());
    left
}

/// 止めているあいだに、新しいサーバーを始めさせない(記録のファイルを開けなければ、始めずにエラーになる)。ちょうど始めようとしている
/// ものが、ファイルを作り直すことがあるので、フォルダにできるまで、何度か試す
fn no_new_server(dir: &Path) -> bool {
    let log = dir.join("core.sock.log");
    for _ in 0..100 {
        if std::fs::create_dir(&log).is_ok() || log.is_dir() {
            return true;
        }
        let _ = std::fs::remove_file(&log);
    }
    false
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
        // 止めたものが回収されるまで待つ(`queue run` は渡したコマンドに替わるので、その回収は、ここでする)
        let until = Instant::now() + Duration::from_secs(10);
        let all_dead = loop {
            let _ = queue.try_wait();
            let dead = started.split_whitespace().all(|p| !alive(p.parse().unwrap()));
            if dead || Instant::now() > until {
                break dead;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let _ = queue.kill();
        let _ = queue.wait();
        assert!(all_dead && left.product.is_empty(), "{left:?}");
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
        let _ = second.kill();
        let _ = second.wait();
        let [what] = &left.product[..] else { panic!("{left:?}") };
        assert!(what.contains(&format!("PID {} ", second.id())) && what.contains("garenne serve"), "{what}");
        assert!(what.contains(&format!("親:{}", std::process::id())), "{what}");
    }

    #[test]
    fn what_a_step_left_is_told_even_after_its_parent_is_gone() {
        let mut c = start();
        // 親が先に終わり、段の印だけが残ったもの
        let mut sh = clean("sh");
        sh.args(["-c", "sleep 60 & :"]).env("GARENNE_DATA_DIR", c.data()).env("GARENNE_STEP_MARK", "x-0");
        assert!(sh.status().unwrap().success());
        let left = stop(&mut c.child, &c.dir, Duration::from_millis(300));
        let [what] = &left.product[..] else { panic!("{left:?}") };
        assert!(what.contains("sleep 60") && left.dummies.is_empty(), "{left:?}");
    }
}
