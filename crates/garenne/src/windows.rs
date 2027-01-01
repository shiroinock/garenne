//! エージェントの立てたアプリが、人の画面に窓を出す・手前を取るのを、仕組みで止める。
//!
//! 3つを重ねる。
//! 1. いつも窓なしにする:エージェントの Node が立てるブラウザに、窓なしの指定を必ず足す(`windows/garenne-headless.cjs`。環境変数
//!    `NODE_OPTIONS` で読ませる)。Playwright・Puppeteer・chrome-devtools-mcp は、どう頼んでもここを通るので、断られも止められもせず、
//!    窓なしで普通に動く。
//! 2. 入口で断る:エージェントの `PATH` の先頭に、`open` と `osascript` の包みを置き、人の画面に出る使い方を断る([`gate`])。
//! 3. 最後の網([`Guard`]):Node を通さず、場所を直に指して立てたもののために、本体が、知っているエージェントの子孫を短い間で見て、窓なしの指定の無いブラウザを、窓が出る前に止める。
//!    ほかのアプリは、止めずに記録だけする(取り違えが無いことを見てから、止めるものを広げる)。
//!
//! 止める相手を間違えると、人の作業が消える。だから、名前や実行ファイルでは決めず、親をたどってエージェントに行き着くことを、
//! PID と立った時刻の組で確かめる。1つでも確かめられなければ、止めない。人の Chrome は、エージェントの子孫でないので触らない
//! (エージェントが、動いている人の Chrome につなぐ使い方も、そのまま)。
//!
//! `open` で開いたアプリは launchd が立てるので、親をたどれない。それは入口で断り、すり抜けたものは「分からない」と記録する。
//!
//! # ブラウザを画面に出さずに起動する
//! - `garenne-headless.cjs` — Node から起動するブラウザにヘッドレス指定を加える。読み込み設定は `node_options` を見る

use crate::process::{self, Running};
use anyhow::{Context, Result};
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
    // Playwright の WebKit
    "Playwright",
];

/// 環境変数 [`MOZ`] で窓なしになるもの(Chrome などには効かない)
const FIREFOX: &[&str] = &["firefox", "Nightly"];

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

/// 入口でしたこと。`<データの置き場>/window-gates.jsonl` に、包みと `garenne-headless.cjs` が直に書く
#[derive(Serialize, Deserialize)]
struct GateLine {
    v: u32,
    at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    what: GateDid,
    /// ブラウザか、断った道具の名前
    app: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum GateDid {
    /// 窓ありで頼まれたブラウザを、窓なしにした
    Headless,
    /// `open`・`osascript`・`git` などを断った
    Refused,
    /// `codex` を、履歴に残さない形にした([`crate::codex_gate`])
    Ephemeral,
}

/// 入口でしたことを残す(残せなくても、することは変えない)
fn note(file: &Path, what: GateDid, app: &str) {
    let session = std::env::var(crate::SESSION_ENV).ok();
    let line = GateLine { v: LINE_VERSION, at_ms: crate::store::now_ms(), session, what, app: app.into() };
    let _ = crate::store::append_json(file, &line);
}

/// 窓のほかの包み([`crate::git_gate`])が断ったことを残す
pub(crate) fn note_refused(data: &Path, tool: &str) {
    note(&data.join("window-gates.jsonl"), GateDid::Refused, tool);
}

pub(crate) fn note_ephemeral(data: &Path) {
    // 窓の記録とは分ける(この種類を知らない版の点検が、壊れた行とみなさないように)
    note(&data.join("codex-gates.jsonl"), GateDid::Ephemeral, "codex");
}

pub(crate) fn check_gate_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<GateLine>(raw, Some(LINE_VERSION))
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
    // `--` のあとは、指定でなく、開くページ
    argv.iter().skip(1).take_while(|a| *a != "--").any(|a| {
        let Some(a) = a.strip_prefix('-').map(|a| a.strip_prefix('-').unwrap_or(a)) else { return false };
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
    /// Firefox を窓なしにする環境変数が付いているか
    fn moz_headless(&self, pid: u32) -> bool;
    /// 列の中で、使い回す1台に頼んでいる `simctl` か
    fn sim_ok(&self, pid: u32) -> bool;
}

pub(crate) struct Real;

impl Look for Real {
    fn exe(&self, pid: u32) -> Option<PathBuf> {
        crate::client::process_exe(pid)
    }
    fn argv(&self, pid: u32) -> Option<Vec<String>> {
        process::argv(pid)
    }
    fn moz_headless(&self, pid: u32) -> bool {
        process::has_env_name(pid, MOZ)
    }
    fn sim_ok(&self, pid: u32) -> bool {
        process::has_env_name(pid, SIM_OK)
    }
}

/// たどり始めるところ:エージェントの PID と立った時刻と、そのセッション(本体が流した段なら無し)
pub(crate) type Root = (u32, u64, Option<String>);

/// 見つけた `simctl` を記録するときの名前
pub(crate) const SIMCTL: &str = "simctl";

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
                // 実行ファイルが分からない(動いているあいだに消された、など)ものは、人のシェルを抱えているかもしれない。
                // ブラウザのほかのアプリも、中で人がターミナルを使っているかもしれない
                e.is_none()
                    || e.as_ref().and_then(|e| app(e)).is_some_and(|a| !BROWSERS.contains(&a))
                    || named(e, HOSTS)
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
        // 段が、本体の子として先に見つかり、あとからリードのものと分かることがある。先に見つけた子孫にも伝える
        loop {
            let known = |pid: &u32| self.family.get(pid).and_then(|(_, who)| who.clone());
            let late: Vec<_> = all
                .iter()
                .filter(|p| !roots.contains_key(&p.pid) && self.family.get(&p.pid).is_some_and(|f| f.1.is_none()))
                .filter_map(|p| Some((p.pid, known(&p.parent)?)))
                .collect();
            if late.is_empty() {
                break;
            }
            for (pid, who) in late {
                self.family.entry(pid).and_modify(|f| f.1 = Some(who));
            }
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
            // 場所を直に指した `simctl`。頼んだものを止めるだけで、シミュレーターには触らない(人が立てたものかもしれない)
            if let Some(who) = &kin
                && named(&Some(path.clone()), &["simctl"])
            {
                let key = (p.pid, p.start, path.clone());
                let boot = || look.argv(p.pid).is_some_and(|a| a.len() > 1 && boots(&a[1..])) && !look.sim_ok(p.pid);
                if !self.judged.contains(&key) && (who.is_some() || !p.tty) && boot() {
                    self.judged.insert(key);
                    let after_ms = process::age_ms(p.start);
                    let (app, session) = (SIMCTL.to_string(), who.clone());
                    let found = Found { session, app, pid: p.pid, what: What::Stopped, after_ms };
                    hits.push(Hit { found, start: p.start, exe: path });
                }
                continue;
            }
            let Some(name) = app(&path).map(String::from) else { continue };
            if self.judged.contains(&(p.pid, p.start, path.clone())) {
                continue;
            }
            let (session, what) = match kin {
                Some(who) => {
                    let argv = BROWSERS.contains(&name.as_str()).then(|| look.argv(p.pid)).flatten();
                    // 引数を読めなければ、窓なしかが分からないので、止めない
                    let shows = argv.is_some_and(|a| !a.is_empty() && !windowless(&a))
                        && !(FIREFOX.contains(&name.as_str()) && look.moz_headless(p.pid));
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
    if f.app == SIMCTL {
        return format!(
            "あなたか、あなたのタスクの段が流した simctl を止めた(PID {})。{}\n\
             もう立ち上がり始めているかもしれない。自分が立てたものなら `xcrun simctl shutdown <ID>` で止める(人のものには触らない)。",
            f.pid,
            SIM_REFUSED.trim_start_matches("garenne: ")
        );
    }
    format!(
        "あなたか、あなたのタスクの段が立てた {} を、窓が出る前に止めた(PID {})。人が作業している画面に窓を出さないため。\n\
         ふつうは、Node から立てれば窓なしになる。これは場所を直に指して立てたので、窓が出るところだった。\n\
         窓なしで立てる:Chrome は `--headless=new`、Playwright は headless(既定)のまま、Puppeteer は `headless: true`、\
         chrome-devtools-mcp は `--headless`。\n\
         人の Chrome を見る・触る頼みなら、新しく立てずに、動いているものにつなぐ。\
         窓を出さないと確かめられないときは、流さずに、先に人に聞く。",
        f.app, f.pid
    )
}

/// Firefox を窓なしにする環境変数
const MOZ: &str = "MOZ_HEADLESS";

/// 包みを置く道具
const GATES: &[&str] = &["open", "osascript"];

/// シミュレーターを立てうる道具。立ち上げるときに 100 を超えるプロセスが一度に動き、人の Mac が重くなるので、列の外では断る
const SIM_GATES: &[&str] = &["xcrun", "xcodebuild"];

/// `scripts/ios.sh sim with`(列の中で、使い回す1台を使う)が、自分の呼ぶ `simctl` に付ける印
const SIM_OK: &str = "IOS_SIM_OK";

/// 包みのフォルダの印(と、その中身)
pub(crate) const GATES_MARK: &str = ".garenne-gates";
const MARKED: &str = "# garenne が書く。エージェントの PATH の先頭に置く、包みのフォルダの印\n";

/// Node に読ませるもの
const SHIM: &str = "garenne-headless.cjs";

/// エージェントの `PATH` の先頭のフォルダに、包みと、Node に読ませるものを置く(`codex` と `git` の包みのほかは、macOS だけ)
/// 包みは `garenne`(シェルの文。無ければ、同じフォルダのもの)を呼ぶ
pub(crate) fn write_gates(data: &Path, dir: &Path, garenne: Option<&Path>) -> Result<()> {
    let exe = match garenne {
        Some(g) => crate::wrap::sh_quote(g.to_str().context("garenne の場所が UTF-8 でない")?),
        None => "\"$(dirname \"$0\")/garenne\"".into(),
    };
    let codex = format!(
        "#!/bin/sh\n# garenne が書く。エージェントの流す codex exec を、人の Codex の履歴に残さないようにする包み\n\
         d=$(dirname \"$0\")\n\
         if {exe} codex-gate ok 2> /dev/null; then exec {exe} codex-gate \"$d\" \"$@\"; fi\n\
         # garenne がこの包みを知らない(古い版に戻した)か、無くなった。自分を外して、本物を流す\n\
         PATH=$(printf '%s' \"$PATH\" | tr ':' '\\n' | grep -vxF \"$d\" | paste -sd: -)\nexport PATH\nexec codex \"$@\"\n"
    );
    crate::wrap::write_if_changed(&dir.join("codex"), &codex, 0o755)?;
    crate::wrap::write_if_changed(&dir.join(GATES_MARK), MARKED, 0o644)?;
    if let Some(git) = crate::git_gate::root(data).and_then(|r| crate::git_gate::script(&exe, &r)) {
        crate::wrap::write_if_changed(&dir.join("git"), &git, 0o755)?;
    }
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    crate::wrap::write_if_changed(&dir.join(SHIM), include_str!("windows/garenne-headless.cjs"), 0o644)?;
    for name in GATES {
        let body = format!(
            "#!/bin/sh\n# garenne が書く。エージェントが、人の画面に窓を出さないようにする包み\n\
             exec {exe} window-gate {name} \"$@\"\n"
        );
        crate::wrap::write_if_changed(&dir.join(name), &body, 0o755)?;
    }
    for name in SIM_GATES {
        // 組み立ての中で何度も呼ばれるので、関わりのないものは、garenne を立てずにそのまま流す。本物は、PATH のこのフォルダより
        // いちばん後ろから探す(包みが重なっていても、互いに呼び続けないように)
        let body = format!(
            "#!/bin/sh\n# garenne が書く。エージェントが、シミュレーターを列の外で立てないようにする包み\n\
             # 前の版に戻した garenne は、この包みを知らない。そのときは、そのまま流す\n\
             case \" $* \" in\n\
             *simctl*|*\" test\"*) if {exe} window-gate sims 2> /dev/null; then {exe} window-gate {name} \"$@\" || exit 1; fi ;;\n\
             esac\n\
             me=$(dirname \"$0\"); past=; real=; IFS=:; set -f\n\
             for d in $PATH; do\n\
             if [ \"$d\" = \"$me\" ]; then past=1; real=; elif [ -n \"$past\" ] && [ -z \"$real\" ] && [ -x \"$d/{name}\" ]; then real=$d/{name}; fi\n\
             done\nunset IFS\nexec \"${{real:-/usr/bin/{name}}}\" \"$@\"\n"
        );
        crate::wrap::write_if_changed(&dir.join(name), &body, 0o755)?;
    }
    Ok(())
}

/// `simctl` の引数(`simctl` の後ろ)が、シミュレーターを立てるか作るか
fn boots(args: &[String]) -> bool {
    let mut at = 0;
    while args.get(at).is_some_and(|a| a.starts_with('-')) {
        at += if args[at] == "--set" { 2 } else { 1 };
    }
    match args.get(at).map(String::as_str) {
        Some("boot" | "create" | "clone") => true,
        Some("bootstatus") => args[at..].iter().any(|a| a == "-b"),
        _ => false,
    }
}

/// `xcrun`・`xcodebuild` の頼みが、列の外でシミュレーターを立てるか。`heavy` は、「重い」の列の中か
pub(crate) fn boots_outside(tool: &str, args: &[String], heavy: bool) -> bool {
    // xcrun の流す道具は、xcrun への指定を飛ばした、最初の語(道具への引数に同じ字があっても、取り違えない)
    let mut rest = args;
    let mut tool = tool;
    if tool == "xcrun" {
        let mut at = 0;
        while args.get(at).is_some_and(|a| a.starts_with('-')) {
            let value = matches!(args[at].trim_start_matches('-'), "sdk" | "toolchain");
            at += if value { 2 } else { 1 };
        }
        let Some(name) = args.get(at) else { return false };
        tool = name.rsplit('/').next().unwrap_or(name);
        rest = &args[at + 1..];
    }
    match tool {
        "simctl" => return boots(rest),
        "xcodebuild" => {}
        _ => return false,
    }
    // 組み立てるだけなら立たない。試験は、列の中なら1つずつになる。`-scheme test` のような値は、試験の頼みではない
    let tests = rest.iter().enumerate().any(|(i, a)| {
        let value = i > 0 && TAKES_VALUE.contains(&rest[i - 1].as_str());
        !value && matches!(a.as_str(), "test" | "test-without-building")
    });
    // 番号だけで指したものは、本物の端末かシミュレーターかが分からないので、列に並んでもらう
    let to = rest.windows(2).any(|w| {
        w[0] == "-destination" && (w[1].contains("Simulator") || (w[1].contains("id=") && !w[1].contains("platform=")))
    });
    tests && to && !heavy
}

/// 値を1つ取る `xcodebuild` の指定
const TAKES_VALUE: &[&str] = &[
    "-project",
    "-workspace",
    "-scheme",
    "-target",
    "-configuration",
    "-xcconfig",
    "-arch",
    "-sdk",
    "-toolchain",
    "-destination",
    "-derivedDataPath",
    "-resultBundlePath",
    "-testPlan",
    "-xctestrun",
];

fn sim_gate(tool: &str, args: &[std::ffi::OsString], data: &Path) -> ! {
    let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let heavy = std::env::var_os(crate::queue::WEIGHT_ENV).is_some_and(|w| w == "heavy");
    if !boots_outside(tool, &words, heavy) {
        std::process::exit(0);
    }
    eprintln!("{SIM_REFUSED}");
    note(&data.join("window-gates.jsonl"), GateDid::Refused, tool);
    std::process::exit(1);
}

const SIM_REFUSED: &str = "garenne: シミュレーターを、ここから立てない(立ち上げるときに 100 を超えるプロセスが一度に動いて人の Mac が重くなり、\
    中のものが落ちると、人の画面にダイアログが出る)。\n\
    まず、シミュレーターの要らない試験か、人の端末で確かめられないかを考える。どうしても要るなら、先に人に聞く。`xcodebuild test` は、\
    人がよいと言ったら `garenne queue run -- xcodebuild …` で流す。garenne のリポジトリでは `scripts/ios.sh sim with` を使う。";

/// `dir`([`write_gates`] で用意したフォルダ)のものを Node に読ませる `NODE_OPTIONS`。`now` は今の値(人が決めたものは残す)。
/// 用意が無ければ None
pub(crate) fn node_options(dir: &Path, now: Option<&str>) -> Option<String> {
    let shim = dir.join(SHIM);
    // 引用符の中では `\` と `"` を逃がす(Node の決まり)
    let path = shim.to_str().filter(|_| shim.is_file())?.replace('\\', "\\\\").replace('"', "\\\"");
    let mine = format!("--require \"{path}\"");
    Some(match now.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if n.contains(&mine) => n.into(),
        Some(n) => format!("{mine} {n}"),
        None => mine,
    })
}

/// エージェントと、本体が流す段の環境に入れるもの(`PATH` は、`dir` を先頭に置くこと)。`now` は今の `NODE_OPTIONS`
pub(crate) fn quiet_env(dir: &Path, now: Option<&str>) -> Vec<(&'static str, String)> {
    node_options(dir, now).map(|o| vec![("NODE_OPTIONS", o), (MOZ, "1".into())]).unwrap_or_default()
}

/// 本体が流す段の環境に入れるもの。段の中のコマンドが garenne を見つけるかは変えないので、包みだけの別のフォルダを使う
pub(crate) fn step_env(
    data: &Path,
    exe: &Path,
    path: Option<&str>,
    node: Option<&str>,
) -> Result<Vec<(&'static str, String)>> {
    let dir = data.join("bin/steps");
    garenne_pty::create_private_dir(&data.join("bin"))?;
    garenne_pty::create_private_dir(&dir)?;
    write_gates(data, &dir, Some(exe))?;
    let mut env = quiet_env(&dir, node);
    env.push(("PATH", format!("{}:{}", dir.display(), path.unwrap_or("/usr/bin:/bin"))));
    Ok(env)
}

/// 人のシェルのペインに渡す前に、エージェントのためのもの(包みのフォルダと、窓なしの指定)を外す。エージェントが立てた画面の
/// ペインを人が使っても、`open` を断らないように
pub(crate) fn for_people(path: &str, node: Option<&str>, moz: bool) -> (String, Vec<(&'static str, String)>) {
    // 名前だけでなく、中身も自分が書いたものか
    let mine = |f: &Path| std::fs::read_to_string(f).is_ok_and(|s| s.starts_with("// garenne が書く。"));
    let marked = |d: &Path| std::fs::read_to_string(d.join(GATES_MARK)).is_ok_and(|s| s == MARKED);
    let ours = |d: &str| marked(Path::new(d)) || mine(&Path::new(d).join(SHIM));
    let kept: Vec<&str> = path.split(':').filter(|d| d.is_empty() || !ours(d)).collect();
    let mut env = Vec::new();
    if let Some(n) = node.filter(|n| n.contains(SHIM)) {
        // 自分で足した `--require "…/garenne-headless.cjs"` だけを外す
        let mut rest = n.to_string();
        while let Some(end) = rest.find(&format!("/{SHIM}\"")) {
            let Some(start) = rest[..end].rfind("--require \"") else { break };
            let file = start + "--require \"".len()..end + 1 + SHIM.len();
            if !mine(Path::new(&rest[file.clone()].replace("\\\"", "\"").replace("\\\\", "\\"))) {
                break;
            }
            rest.replace_range(start..file.end + 1, "");
        }
        if rest != n {
            env.push(("NODE_OPTIONS", rest.trim().to_string()));
            if moz {
                env.push((MOZ, String::new()));
            }
        }
    }
    (kept.join(":"), env)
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
            // 文を渡したあとの `-` は、その文への引数
            "-" if said.is_empty() => return stdin(),
            // くっつけて書いた文(`-e'…'`)や、知らない形は、流すものと見たものが食い違いうるので、読めないとする
            f if f.starts_with('-') && f != "-" => return None,
            _ if !said.is_empty() => break,
            file => return std::fs::read_to_string(file).ok(),
        }
    }
    if said.is_empty() { stdin() } else { Some(said.join("\n")) }
}

const REFUSED: &str = "garenne: 人が作業している画面に出るので、流さない";

/// `garenne window-gate <道具> <引数…>`。戻らない
pub fn gate(tool: &str, args: &[std::ffi::OsString], data: &Path) -> ! {
    use std::io::{IsTerminal, Read, Write};
    use std::os::unix::process::CommandExt;
    // 包みが、この garenne が下の道具を知っているかを確かめる
    if tool == "sims" {
        std::process::exit(0);
    }
    if SIM_GATES.contains(&tool) {
        sim_gate(tool, args, data);
    }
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
    note(&data.join("window-gates.jsonl"), GateDid::Refused, tool);
    eprintln!("人が自分で開くなら、Claude Code の `!` でなく、シェルのペインで打つ。");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(HashMap<u32, (&'static str, Option<Vec<&'static str>>)>);

    /// 実行ファイルが分からないもの
    const LOST: &str = "";

    impl Look for Fake {
        fn exe(&self, pid: u32) -> Option<PathBuf> {
            self.0.get(&pid).filter(|p| p.0 != LOST).map(|p| p.0.into())
        }
        fn argv(&self, pid: u32) -> Option<Vec<String>> {
            let v = self.0.get(&pid)?.1.as_ref()?;
            Some(std::iter::once("x").chain(v.iter().copied()).map(String::from).collect())
        }
        fn moz_headless(&self, pid: u32) -> bool {
            // エージェントの環境には、いつも付いている
            self.0.contains_key(&pid)
        }
        fn sim_ok(&self, pid: u32) -> bool {
            pid == OK
        }
    }

    const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    const ME: u32 = 9;
    /// `scripts/ios.sh sim with` の呼ぶ simctl
    const OK: u32 = 77;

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
    fn simulators_are_started_only_in_the_queue() {
        let said = |tool: &str, line: &str, heavy| {
            boots_outside(tool, &line.split(' ').map(|w| w.replace('~', " ")).collect::<Vec<_>>(), heavy)
        };
        for (tool, line) in [
            ("xcrun", "simctl boot X"),
            ("xcrun", "--sdk iphonesimulator simctl --set /p create n t"),
            ("xcrun", "simctl bootstatus X -b"),
            ("xcodebuild", "test -scheme A -destination platform=iOS~Simulator,name=x"),
            ("xcrun", "xcodebuild test -destination platform=iOS-Simulator"),
            ("xcodebuild", "build test -destination id=ABCD"),
            ("xcrun", "xcodebuild -scheme simctl test -destination platform=iOS~Simulator"),
        ] {
            assert!(said(tool, line, false), "{line}");
        }
        for (tool, line) in [
            ("xcrun", "simctl list devices"),
            ("xcrun", "simctl bootstatus X"),
            ("xcrun", "simctl io X screenshot boot"),
            ("xcrun", "swift test"),
            ("xcodebuild", "build -destination generic/platform=iOS-Simulator"),
            ("xcodebuild", "test -destination platform=macOS"),
            ("xcodebuild", "-scheme test -destination generic/platform=iOS-Simulator build"),
        ] {
            assert!(!said(tool, line, false), "{line}");
        }
        // 試験は、列の中なら流せる。simctl で立てるのは、列の中でも、使い回す1台のほかは断る
        assert!(!said("xcodebuild", "test -destination platform=iOS-Simulator", true));
        assert!(said("xcrun", "simctl boot X", true));

        // 場所を直に指したものは、見つけて止める。人が流したものと、列の中のものには触らない
        const SIMCTL: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/simctl";
        let simctl = |pid, parent, args: &[&'static str]| -> Proc { (pid, parent, 120, SIMCTL, Some(args.to_vec())) };
        let got = see(
            &mut Guard::new(100, ME),
            &[(10, 50, "a")],
            &[
                (10, 2, 50, "/bin/claude", None),
                simctl(12, 10, &["boot", "X"]),
                simctl(13, 10, &["list"]),
                simctl(OK, 10, &["bootstatus", "X", "-b"]),
                (30, 2, 60, "/bin/zsh", None),
                simctl(31, 30, &["boot", "X"]),
            ],
        );
        assert_eq!(got, [(12, What::Stopped, Some("a".into()))]);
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
            (20, 10, 110, "/A/Firefox.app/Contents/MacOS/firefox", Some(vec!["about:blank"])),
            chrome(18, 10, 110, &["version"]),
            chrome(19, 10, 110, &["--", "--headless"]),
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
                (16, What::Seen, a()),
                (18, What::Stopped, a()),
                (19, What::Stopped, a()),
                (20, What::Seen, a())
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
                // 動いているあいだに実行ファイルを消された tmux など
                (28, 10, 105, LOST, None),
                chrome(29, 28, 120, &[]),
                // エージェントが開いたターミナルの中で、人がシェルを使っているかもしれない
                (30, 10, 90, "/Applications/Term.app/Contents/MacOS/term", None),
                (31, 30, 105, "/bin/zsh", None),
                chrome(32, 31, 120, &[]),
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

    /// 段が、本体の子として先に見つかっても、あとからそのタスクのリードのものと分かる
    #[test]
    fn steps_found_early_get_their_lead() {
        let mut g = Guard::new(100, ME);
        let (sup, sh) = (run(12, ME, 110), run(13, 12, 111));
        let look = Fake(HashMap::from([
            (ME, ("/bin/garenne", None)),
            (12, ("/bin/garenne", Some(vec!["step-run"]))),
            (13, ("/bin/sh", None)),
            (14, (CHROME, Some(vec![]))),
        ]));
        let me: Root = (ME, 50, None);
        assert!(g.step(std::slice::from_ref(&me), &[run(ME, 1, 50), sup, sh], &look).is_empty());
        let all = [run(ME, 1, 50), sup, sh, run(14, 13, 120)];
        let got = g.step(&[me, (12, 110, Some("lead".into()))], &all, &look);
        assert_eq!(got.iter().map(|h| h.found.session.as_deref()).collect::<Vec<_>>(), [Some("lead")]);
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
    fn node_reads_the_shim_and_keeps_what_was_there() {
        let d = std::env::temp_dir().join(format!("garenne shim {}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(node_options(&d, None), None, "用意が無ければ、Node が立たなくなるので足さない");
        std::fs::write(d.join(SHIM), include_str!("windows/garenne-headless.cjs")).unwrap();
        let mine = format!("--require \"{}\"", d.join(SHIM).display());
        assert_eq!(node_options(&d, Some(" ")), Some(mine.clone()));
        let both = node_options(&d, Some("--max-old-space-size=99")).unwrap();
        assert_eq!(both, format!("{mine} --max-old-space-size=99"));
        assert_eq!(node_options(&d, Some(&both)), Some(both.clone()), "重ねて足さない");
        // 人のペインでは外す
        let path = format!("{}:/usr/bin", d.display());
        let (path, env) = for_people(&path, Some(&both), true);
        assert_eq!(path, "/usr/bin");
        assert_eq!(env, [("NODE_OPTIONS", "--max-old-space-size=99".into()), (MOZ, String::new())]);
        assert_eq!(for_people("/bin", Some("--x"), true), ("/bin".into(), vec![]), "人が決めたものは変えない");
        std::fs::write(d.join(SHIM), "人のもの").unwrap();
        let path = format!("{}:/usr/bin", d.display());
        assert_eq!(for_people(&path, Some(&both), true), (path.clone(), vec![]), "同じ名前の、人のものは残す");
        let _ = std::fs::remove_dir_all(&d);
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
        assert_eq!(script_of(&v(&["-e", "activate", "-"]), || Some(String::new())), Some("activate".into()));
        assert_eq!(script_of(&v(&["/no/such"]), || Some("s".into())), None);
        assert_eq!(script_of(&v(&["-eactivate"]), || Some(String::new())), None, "くっつけて書いた文を見落とさない");
    }
}
