//! エージェントの立てたアプリが、人の画面に窓を出す・手前を取るのを、仕組みで止める。
//!
//! 2つを重ねる。
//! 1. 入口:エージェントの `PATH` の先頭に、`open` と `osascript` の包みを置き([`write_gates`])、人の画面に出る使い方を断る
//!    ([`gate`])。
//! 2. 見張り([`Guard`]):本体が、知っているエージェントの子孫を短い間で見て、窓なしの指定の無いブラウザを、窓が出る前に止める。
//!    ほかのアプリは、止めずに記録だけする(取り違えが無いことを見てから、止めるものを広げる)。
//!
//! 止める相手を間違えると、人の作業が消える。だから、名前や実行ファイルでは決めず、親をたどってエージェントに行き着くことを、
//! PID と立った時刻の組で確かめる。1つでも確かめられなければ、止めない。人の Chrome は、エージェントの子孫でないので触らない
//! (エージェントが、動いている人の Chrome につなぐ使い方も、そのまま)。
//!
//! `open` で開いたアプリは launchd が立てるので、親をたどれない。それは入口で断り、すり抜けたものは「分からない」と記録する。

use crate::process::{self, Running};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// エージェントの子孫を見る間(`GARENNE_WINDOWS_POLL_MS`。0 なら見ない)。ブラウザが窓を出すまで(数百ミリ秒)より短くする
pub fn poll_interval() -> Option<std::time::Duration> {
    let default = if cfg!(target_os = "macos") { 100 } else { 0 };
    let ms = std::env::var("GARENNE_WINDOWS_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default);
    (ms > 0).then(|| std::time::Duration::from_millis(ms))
}

/// 窓なしで動かせるブラウザ(アプリの中の、頭のプログラムの名前)
const BROWSERS: &[&str] = &[
    "Google Chrome",
    "Google Chrome Beta",
    "Google Chrome Canary",
    "Google Chrome Dev",
    "Google Chrome for Testing",
    "Chromium",
    "Microsoft Edge",
    "Brave Browser",
    "firefox",
    "Nightly",
];

/// 子孫をたどるのをここで止めるプログラム。中で人のシェルが動くので、エージェントが立てたものでも、その先は人のものとみなす
const HOSTS: &[&str] = &["garenne-pty", "tmux", "screen", "zellij"];

/// 窓を持たない、アプリの形をしたプログラム
const QUIET: &[&str] = &["Python"];

/// `open` の子が見えてから、これより後に立ったアプリは、それが開いたとはみなさない(マイクロ秒)
const OPENED_WITHIN: u64 = 5_000_000;

/// 見つけたものを、どうしたか
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// 窓なしの指定の無いブラウザなので、止めた
    Stopped,
    /// 止めようとしたが、もういなかった
    Gone,
    /// エージェントの子孫のアプリ。止めていない
    Seen,
    /// `open` などのあとに立ったアプリ。エージェントが開いたのかは分からないので、止めていない
    Unsure,
}

/// 見つけたもの(引数は残さない。秘密や、見ていたページが入りうるので)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// 立てたセッション(本体が流した段のものは無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub app: String,
    pub pid: u32,
    pub what: What,
    /// 立ってから、見つけるまで
    pub after_ms: u64,
}

const LINE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
pub(crate) struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    found: Found,
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 見つけたものを `<データの置き場>/windows.jsonl` に残す
pub(crate) fn keep(data: &Path, found: &Found) -> Result<()> {
    let path = data.join("windows.jsonl");
    crate::store::read_repaired(&path)?;
    crate::store::append_json(&path, &Line { v: LINE_VERSION, at_ms: crate::store::now_ms(), found: found.clone() })
}

/// アプリの頭のプログラムなら、その名前(アプリの中の、手伝いのアプリは除く)
fn app(exe: &Path) -> Option<&str> {
    let name = exe.file_name()?.to_str()?;
    let macos = exe.parent()?;
    let bundle = macos.parent()?.parent()?;
    let is_app = |p: &Path| p.extension().is_some_and(|e| e == "app");
    let main = macos.ends_with("Contents/MacOS") && is_app(bundle) && !bundle.ancestors().skip(1).any(is_app);
    (main && !QUIET.contains(&name)).then_some(name)
}

/// 窓を出さない使い方か(窓なしの指定か、版を出して終わるだけ)
fn windowless(argv: &[String]) -> bool {
    argv.iter().skip(1).any(|a| {
        let a = a.strip_prefix('-').map_or(a.as_str(), |b| b.strip_prefix('-').unwrap_or(b));
        a == "headless" || a == "version" || a.strip_prefix("headless=").is_some_and(|v| v != "false")
    })
}

/// 実行ファイルの名前(Nix の包みの中身の `.garenne-pty-wrapped` は、`garenne-pty` とみなす)
fn name_of(exe: &Path) -> Option<&str> {
    let n = exe.file_name()?.to_str()?;
    Some(n.strip_prefix('.').and_then(|n| n.strip_suffix("-wrapped")).unwrap_or(n))
}

/// プロセスの見方(試験で差し替える)
pub(crate) trait Look {
    fn exe(&self, pid: u32) -> Option<PathBuf>;
    fn argv(&self, pid: u32) -> Option<Vec<String>>;
}

pub(crate) struct Real;

impl Look for Real {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        crate::client::process_exe(pid)
    }
    fn argv(&self, pid: u32) -> Option<Vec<String>> {
        process::argv(pid)
    }
}

/// たどり始めるところ:エージェントの PID と立った時刻と、そのセッション(本体が流した段なら無し)
pub(crate) type Root = (u32, u64, Option<String>);

/// 見つけたものと、止めるべき相手(PID と立った時刻)
pub(crate) struct Hit {
    pub found: Found,
    start: u64,
    exe: PathBuf,
}

pub(crate) struct Guard {
    /// 見張りを始めた時刻。これより前に立ったものは、見るだけで何もしない
    since: u64,
    me: u32,
    /// エージェントの子孫(親がいなくなっても覚えておく)。PID から、立った時刻と、どのセッションのものか
    family: HashMap<u32, (u64, Option<String>)>,
    /// もう決めたもの(同じ PID のまま別のプログラムに替わったら、決め直す)
    judged: HashSet<(u32, u64, PathBuf)>,
    /// 子孫の `open`・`osascript` を最後に見た時刻と、そのセッション
    opened: Option<(u64, Option<String>)>,
}

impl Guard {
    /// `since` は、立った時刻と同じ数え方([`process::process_start`])で渡す
    pub fn new(since: u64, me: u32) -> Guard {
        Guard { since, me, family: HashMap::new(), judged: HashSet::new(), opened: None }
    }

    /// 1度見る。止めはせず、止めるべきものを `What::Stopped` で返す
    pub fn step(&mut self, roots: &[Root], all: &[Running], look: &impl Look) -> Vec<Hit> {
        let now: HashMap<u32, u64> = all.iter().map(|p| (p.pid, p.start)).collect();
        // 終わったものは忘れる(番号を使い回した別のものの子を、数えないように)
        self.family.retain(|pid, (start, _)| now.get(pid) == Some(start));
        self.judged.retain(|(pid, start, _)| now.get(pid) == Some(start));
        let roots: HashMap<u32, &Root> =
            roots.iter().filter(|(pid, start, _)| now.get(pid) == Some(start)).map(|r| (r.0, r)).collect();
        for (pid, (_, start, who)) in &roots {
            self.family.insert(*pid, (*start, who.clone()));
        }
        // 途中でほかのプログラムに替わる(fork のあとの exec)ので、毎回見る
        let mut exes: HashMap<u32, Option<PathBuf>> = HashMap::new();
        let mut exe = |pid: u32| exes.entry(pid).or_insert_with(|| look.exe(pid)).clone();
        let named = |e: &Option<PathBuf>, names: &[&str]| {
            e.as_ref().and_then(|e| name_of(e)).is_some_and(|n| names.contains(&n))
        };
        // 持ち手は、garenne の中の `pty-serve` としても立つ
        let mut hosts: HashMap<u32, bool> = HashMap::new();
        let mut is_host = |pid: u32, e: &Option<PathBuf>| {
            *hosts.entry(pid).or_insert_with(|| {
                named(e, HOSTS)
                    || named(e, &["garenne"])
                        && look.argv(pid).is_none_or(|a| a.get(1).is_some_and(|a| a == "pty-serve"))
            })
        };
        loop {
            let mut new = Vec::new();
            for p in all.iter().filter(|p| !self.family.contains_key(&p.pid)) {
                let Some((start, who)) = self.family.get(&p.parent) else { continue };
                // 本体は、エージェントの頼みで立つことがある。その先には、ほかのエージェントや人のシェルがいる
                let host = !roots.contains_key(&p.parent) && (p.parent == self.me || is_host(p.parent, &exe(p.parent)));
                if *start <= p.start && !host {
                    new.push((p.pid, (p.start, who.clone())));
                }
            }
            if new.is_empty() {
                break;
            }
            self.family.extend(new);
        }
        let mut hits = Vec::new();
        let latest = all.iter().map(|p| p.start).max().unwrap_or(0);
        for p in all.iter().filter(|p| p.start >= self.since && p.pid != self.me) {
            let kin = self.family.get(&p.pid).filter(|_| !roots.contains_key(&p.pid)).map(|(_, who)| who.clone());
            if kin.is_none() && p.parent != 1 {
                continue;
            }
            let Some(path) = exe(p.pid) else { continue };
            if let Some(who) = &kin
                && named(&Some(path.clone()), &["open", "osascript"])
            {
                self.opened = Some((p.start.max(latest), who.clone()));
            }
            let Some(name) = app(&path).map(String::from) else { continue };
            if self.judged.contains(&(p.pid, p.start, path.clone())) {
                continue;
            }
            let (session, what) = match kin {
                Some(who) => {
                    let argv = BROWSERS.contains(&name.as_str()).then(|| look.argv(p.pid)).flatten();
                    // 引数を読めなければ、窓なしかが分からないので、止めない
                    let shows = argv.is_some_and(|a| !a.is_empty() && !windowless(&a));
                    // 本体が流す段は、端末につながない。つながっていれば、持ち手の先の人のシェルかもしれないので、止めない
                    let stop = shows && (who.is_some() || !p.tty);
                    (who, if stop { What::Stopped } else { What::Seen })
                }
                None => match &self.opened {
                    Some((at, who)) if p.start + OPENED_WITHIN >= *at && p.start <= at + OPENED_WITHIN => {
                        (who.clone(), What::Unsure)
                    }
                    _ => continue,
                },
            };
            self.judged.insert((p.pid, p.start, path.clone()));
            let found = Found { session, app: name, pid: p.pid, what, after_ms: process::age_ms(p.start) };
            hits.push(Hit { found, start: p.start, exe: path });
        }
        hits
    }
}

impl Hit {
    /// 止めるべきものなら止める。見てから番号が使い回されたり、別のプログラムに替わったりしていないかを、直前にも確かめる
    pub fn act(mut self, look: &impl Look) -> Found {
        if self.found.what == What::Stopped {
            let pid = self.found.pid;
            let same =
                pid > 1 && process::process_start(pid) == Some(self.start) && look.exe(pid).as_ref() == Some(&self.exe);
            // 窓を出す前に終わらせるので、後始末を待たない
            if !same || unsafe { libc::kill(pid as i32, libc::SIGKILL) } != 0 {
                self.found.what = What::Gone;
            }
        }
        self.found
    }
}

/// 止めたことを、立てたエージェントに返す文
pub(crate) fn told(f: &Found) -> String {
    format!(
        "あなたの立てた {} を、窓が出る前に止めた(PID {})。人が作業している画面に窓を出さないため。\n\
         窓なしで立てる:Chrome は `--headless=new`、Playwright は headless(既定)のまま、Puppeteer は `headless: true`、\
         chrome-devtools-mcp は `--headless`。\n\
         人の Chrome を見る・触る頼みなら、新しく立てずに、動いているものにつなぐ。\
         窓を出さないと確かめられないときは、流さずに、先に人に聞く。",
        f.app, f.pid
    )
}

/// 包みを置く道具
const GATES: &[&str] = &["open", "osascript"];

/// エージェントの `PATH` の先頭のフォルダに、包みを置く(macOS だけ)
pub(crate) fn write_gates(dir: &Path) -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    for name in GATES {
        let body = format!(
            "#!/bin/sh\n# garenne が書く。エージェントが、人の画面に窓を出さないようにする包み\n\
             exec \"$(dirname \"$0\")/garenne\" window-gate {name} \"$@\"\n"
        );
        crate::wrap::write_if_changed(&dir.join(name), &body, 0o755)?;
    }
    Ok(())
}

/// 入口での決め方
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    Pass,
    /// 開こうとしたリンク(人への知らせに載せる)
    Link(Vec<String>),
    Refuse,
}

pub(crate) fn judge_open(args: &[String]) -> Gate {
    if args.is_empty() || args == ["-h"] || args == ["--help"] {
        return Gate::Pass;
    }
    let link = |a: &&String| {
        let l = a.to_ascii_lowercase();
        ["http://", "https://", "mailto:"].iter().any(|s| l.starts_with(s))
    };
    let links: Vec<String> = args.iter().filter(link).cloned().collect();
    if links.is_empty() { Gate::Refuse } else { Gate::Link(links) }
}

/// `osascript` に渡す文が、アプリを動かすか、窓を出すか。`None` は、中身を読めなかったもの
pub(crate) fn judge_script(text: Option<&str>) -> Gate {
    let Some(text) = text else { return Gate::Refuse };
    let t = text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let bad = [
        "tell app",
        "activate",
        "launch",
        "display dialog",
        "display alert",
        "display notification",
        "choose ",
        "open location",
        "system events",
        "application(",
        "application \"",
        "do shell script \"open",
        "/usr/bin/open",
    ];
    if bad.iter().any(|b| t.contains(b)) { Gate::Refuse } else { Gate::Pass }
}

/// `osascript` の引数から、流す文を集める。標準入力から読むなら `stdin` で読む
fn script_of(args: &[String], stdin: impl FnOnce() -> Option<String>) -> Option<String> {
    let (mut said, mut it) = (Vec::new(), args.iter());
    while let Some(a) = it.next() {
        match a.as_str() {
            "-e" => said.push(it.next()?.clone()),
            "-l" | "-s" => drop(it.next()),
            "-i" => return None,
            "-" => return stdin(),
            f if f.starts_with('-') => {}
            _ if !said.is_empty() => break,
            file => return std::fs::read_to_string(file).ok(),
        }
    }
    if said.is_empty() { stdin() } else { Some(said.join("\n")) }
}

const REFUSED: &str = "garenne: 人が作業している画面に出るので、流さない";

/// `garenne window-gate <道具> <引数…>`。戻らない
pub fn gate(tool: &str, args: &[std::ffi::OsString]) -> ! {
    use std::io::{IsTerminal, Read, Write};
    use std::os::unix::process::CommandExt;
    let Some(tool) = GATES.iter().find(|g| **g == tool) else {
        eprintln!("garenne: 知らない道具: {tool}");
        std::process::exit(2);
    };
    let real = format!("/usr/bin/{tool}");
    let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut read = None;
    let way = if *tool == "open" {
        judge_open(&words)
    } else {
        let text = script_of(&words, || {
            if std::io::stdin().is_terminal() {
                return None;
            }
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).ok()?;
            read = Some(s.clone());
            Some(s)
        });
        judge_script(text.as_deref())
    };
    match way {
        Gate::Pass => {
            let mut cmd = std::process::Command::new(&real);
            cmd.args(args);
            let Some(text) = read else {
                let e = cmd.exec();
                eprintln!("garenne: {real} を流せない: {e}");
                std::process::exit(127);
            };
            // 読んでしまった標準入力を、渡し直す
            let run = cmd.stdin(std::process::Stdio::piped()).spawn().and_then(|mut c| {
                let _ = c.stdin.take().map(|mut i| i.write_all(text.as_bytes()));
                c.wait()
            });
            std::process::exit(run.ok().and_then(|s| s.code()).unwrap_or(1));
        }
        Gate::Link(links) => {
            eprintln!(
                "{REFUSED}(open)。人に開いてほしいリンクなら、`garenne notify --up` か `garenne ask` の文に載せて渡す: {}",
                links.iter().map(|l| crate::visible_line(l)).collect::<Vec<_>>().join(" ")
            );
        }
        Gate::Refuse => eprintln!(
            "{REFUSED}({tool})。中身を見るだけなら、ファイルを読むか、窓なしの道具(ブラウザなら `--headless=new`)を使う。"
        ),
    }
    eprintln!("人が自分で開くなら、Claude Code の `!` でなく、シェルのペインで打つ。");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(HashMap<u32, (&'static str, Option<Vec<&'static str>>)>);

    impl Look for Fake {
        fn exe(&self, pid: u32) -> Option<PathBuf> {
            self.0.get(&pid).map(|p| p.0.into())
        }
        fn argv(&self, pid: u32) -> Option<Vec<String>> {
            let v = self.0.get(&pid)?.1.as_ref()?;
            Some(std::iter::once("x").chain(v.iter().copied()).map(String::from).collect())
        }
    }

    const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    const ME: u32 = 9;

    /// (PID, 親, 立った時刻, 実行ファイル, 引数)を見せて、見つけたものを (PID, どうするか, セッション) で返す
    type Proc = (u32, u32, u64, &'static str, Option<Vec<&'static str>>);
    fn run(pid: u32, parent: u32, start: u64) -> Running {
        Running { pid, parent, start, tty: false }
    }
    fn see(g: &mut Guard, roots: &[(u32, u64, &str)], procs: &[Proc]) -> Vec<(u32, What, Option<String>)> {
        let all: Vec<Running> = procs.iter().map(|p| run(p.0, p.1, p.2)).collect();
        let look = Fake(procs.iter().map(|p| (p.0, (p.3, p.4.clone()))).collect());
        let roots: Vec<Root> = roots.iter().map(|r| (r.0, r.1, Some(r.2.to_string()))).collect();
        g.step(&roots, &all, &look).into_iter().map(|h| (h.found.pid, h.found.what, h.found.session)).collect()
    }

    fn chrome(pid: u32, parent: u32, start: u64, args: &[&'static str]) -> Proc {
        (pid, parent, start, CHROME, Some(args.to_vec()))
    }

    #[test]
    fn only_the_agents_browser_is_stopped() {
        let mut g = Guard::new(100, ME);
        let got = see(
            &mut g,
            &[(10, 50, "a")],
            &[
                (10, 2, 50, "/bin/claude", None),
                (11, 10, 110, "/bin/node", None),
                chrome(12, 11, 120, &["--user-data-dir=/tmp/x"]),
                // 人の Chrome(Finder や Dock から):同じ実行ファイルで、同じころに立っても触らない
                chrome(20, 1, 121, &[]),
                // 人がシェルのペインから
                (30, 2, 60, "/bin/zsh", None),
                chrome(31, 30, 122, &[]),
            ],
        );
        assert_eq!(got, [(12, What::Stopped, Some("a".into()))]);
    }

    #[test]
    fn headless_and_older_ones_are_left() {
        let mut g = Guard::new(100, ME);
        let agent: Proc = (10, 2, 50, "/bin/claude", None);
        let procs = [
            agent,
            chrome(11, 10, 90, &[]),
            chrome(12, 10, 110, &["--headless=new"]),
            chrome(13, 10, 110, &["--headless"]),
            chrome(14, 10, 110, &["--version"]),
            chrome(15, 10, 110, &["--headless=false"]),
            // 引数を読めなければ、止めない
            (16, 10, 110, CHROME, None),
            // 手伝いのアプリは、頭のものと一緒に終わる
            (17, 12, 111, "/A/Google Chrome.app/Contents/Frameworks/H.app/Contents/MacOS/Google Chrome", Some(vec![])),
        ];
        let mut got = see(&mut g, &[(10, 50, "a")], &procs);
        got.sort_by_key(|h| h.0);
        let a = || Some("a".to_string());
        assert_eq!(
            got,
            [
                (12, What::Seen, a()),
                (13, What::Seen, a()),
                (14, What::Seen, a()),
                (15, What::Stopped, a()),
                (16, What::Seen, a())
            ]
        );
        assert!(see(&mut g, &[(10, 50, "a")], &procs).is_empty(), "同じものを2度数えない");
    }

    /// 親が先に終わって launchd の子になっても、見ていたものは覚えている。番号を使い回した別のものは、数えない
    #[test]
    fn orphans_are_remembered_and_reused_pids_are_not() {
        let mut g = Guard::new(100, ME);
        let agent: Proc = (10, 2, 50, "/bin/claude", None);
        assert!(see(&mut g, &[(10, 50, "a")], &[agent.clone(), (11, 10, 110, "/bin/sh", None)]).is_empty());
        let got = see(&mut g, &[(10, 50, "a")], &[agent.clone(), (11, 1, 110, CHROME, Some(vec![]))]);
        assert_eq!(got, [(11, What::Stopped, Some("a".into()))], "exec で替わったものも、決め直す");

        let mut g = Guard::new(100, ME);
        assert!(see(&mut g, &[(10, 50, "a")], &[agent.clone(), (11, 10, 110, "/bin/sh", None)]).is_empty());
        assert!(see(&mut g, &[(10, 50, "a")], &[agent, chrome(11, 1, 200, &[])]).is_empty());
        // エージェントの番号を使い回した、人のシェル
        assert!(see(&mut g, &[(10, 50, "a")], &[(10, 2, 300, "/bin/zsh", None), chrome(12, 10, 310, &[])]).is_empty());
    }

    /// エージェントの頼みで本体や持ち手が立っても、その先の人のシェルは、エージェントのものとみなさない
    #[test]
    fn hosts_of_other_peoples_shells_are_not_followed() {
        let mut g = Guard::new(100, ME);
        let got = see(
            &mut g,
            &[(10, 50, "a")],
            &[
                (10, 2, 50, "/bin/claude", None),
                (ME, 10, 105, "/bin/garenne", None),
                (12, ME, 106, "/bin/garenne-pty", None),
                (13, 12, 107, "/bin/zsh", None),
                chrome(14, 13, 120, &[]),
                (15, 10, 105, "/bin/tmux", None),
                (16, 15, 106, "/bin/zsh", None),
                chrome(17, 16, 120, &[]),
                // 包みの中身の名前と、garenne の中の持ち手
                (22, 10, 105, "/nix/bin/.garenne-pty-wrapped", None),
                chrome(23, 22, 120, &[]),
                (24, 10, 105, "/nix/bin/.garenne-wrapped", Some(vec!["pty-serve"])),
                chrome(25, 24, 120, &[]),
                // 引数を読めない garenne も、持ち手かもしれない
                (26, 10, 105, "/bin/garenne", None),
                chrome(27, 26, 120, &[]),
                // 列を通して流したものは、エージェントのもの
                (18, 10, 105, "/nix/bin/.garenne-wrapped", Some(vec!["queue", "run"])),
                chrome(19, 18, 120, &[]),
            ],
        );
        assert_eq!(got, [(19, What::Stopped, Some("a".into()))]);
    }

    /// 本体が流した段の子は止めるが、本体が立てた持ち手の中は、そのセッションのものとして見る
    #[test]
    fn steps_of_the_core_are_followed() {
        let mut g = Guard::new(100, ME);
        let all = [
            run(ME, 1, 50),
            run(12, ME, 110),
            run(13, ME, 111),
            run(14, 13, 112),
            run(15, 12, 113),
            // 端末につながったもの(名前を知らない持ち手の、中の人のシェルかもしれない)
            Running { tty: true, ..run(16, 12, 114) },
        ];
        let look = Fake(HashMap::from([
            (ME, ("/bin/garenne", None)),
            (12, ("/bin/claude", None)),
            (13, ("/bin/garenne-pty", None)),
            (14, (CHROME, Some(vec![]))),
            (15, (CHROME, Some(vec![]))),
            (16, (CHROME, Some(vec![]))),
        ]));
        let got = g.step(&[(ME, 50, None)], &all, &look);
        let got: Vec<_> = got.iter().map(|h| (h.found.pid, h.found.what)).collect();
        assert_eq!(got, [(15, What::Stopped), (16, What::Seen)]);
    }

    #[test]
    fn apps_opened_through_launchd_are_only_noted() {
        let mut g = Guard::new(100, ME);
        let agent: Proc = (10, 2, 50, "/bin/claude", None);
        let sec = 1_000_000;
        assert!(see(&mut g, &[(10, 50, "a")], &[agent.clone(), chrome(20, 1, sec, &[])]).is_empty());
        let open: Proc = (11, 10, 60 * sec, "/usr/bin/open", None);
        let procs = [agent.clone(), chrome(20, 1, sec, &[]), open, chrome(21, 1, 61 * sec, &[])];
        assert_eq!(see(&mut g, &[(10, 50, "a")], &procs), [(21, What::Unsure, Some("a".into()))]);
        assert!(see(&mut g, &[(10, 50, "a")], &[agent, chrome(22, 1, 90 * sec, &[])]).is_empty());
    }

    #[test]
    fn gates_refuse_what_shows_up() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(judge_open(&v(&["-a", "Safari"])), Gate::Refuse);
        assert_eq!(judge_open(&v(&["-g", "."])), Gate::Refuse);
        assert_eq!(judge_open(&v(&["-a", "Safari", "https://a.b"])), Gate::Link(v(&["https://a.b"])));
        assert_eq!(judge_open(&v(&["-h"])), Gate::Pass);
        for bad in [
            "tell application \"Safari\" to activate",
            "Tell  App \"Finder\"\nget name\nend tell",
            "display dialog \"x\"",
            "Application('Safari').activate()",
            "do shell script \"open -a Safari\"",
        ] {
            assert_eq!(judge_script(Some(bad)), Gate::Refuse, "{bad}");
        }
        assert_eq!(judge_script(None), Gate::Refuse);
        assert_eq!(judge_script(Some("return 1 + 1")), Gate::Pass);
        assert_eq!(script_of(&v(&["-l", "JavaScript", "-e", "a", "-e", "b", "x"]), || None), Some("a\nb".into()));
        assert_eq!(script_of(&v(&["-"]), || Some("s".into())), Some("s".into()));
        assert_eq!(script_of(&v(&["/no/such"]), || Some("s".into())), None);
    }
}
