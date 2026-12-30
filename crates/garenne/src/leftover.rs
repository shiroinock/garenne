//! 終わったセッションが裏で立てて、残したプロセスを見つけて止める(回すのは `server/leftover.rs`)。
//!
//! エージェントが裏で立てたものは、別のプロセスグループに移り、親が終わると PID 1 の子になるので、セッションを止めても残る。
//! 立てたときの環境に残る印([`crate::SESSION_ENV`] と、持ち手のセッションの ID)で見分ける。止めるのは、終わったと確かめた
//! セッションの印を持つものだけ。確かめられないものは止めず、`garenne doctor` に出すままにする。

use crate::process::{Running, coalition, proc_gone, process_start};
use crate::store::{append_json, now_ms, read_repaired};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

/// 終わるよう頼んでから、落とすまで
const ASKED: Duration = Duration::from_secs(3);
/// 落としてから、いなくなるのを待つ長さ
const KILLED: Duration = Duration::from_secs(2);

/// 印から分かる、立てたセッション:garenne の ID と、持ち手のセッションの ID。持ち手の ID は使い回されないので、同じ garenne の
/// ID で立て直したものとは違う組になる
pub(crate) type Origin = (String, String);

/// プロセス1つの見え方
#[derive(Clone, Debug)]
pub(crate) struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub start: u64,
    /// 環境が読めなければ None(macOS の標準のもの)。読めたら、立てたセッション(印が無ければ None)
    pub origin: Option<Option<Origin>>,
    /// 本体・持ち手・画面のアプリと、ほかからもつないで使うもの([`ours`])
    pub ours: bool,
    /// 立てたアプリをまとめる番号([`coalition`])
    pub place: Option<u64>,
    pub program: String,
}

/// 終わったと確かめたセッションと、その持ち手の [`Proc::place`]
pub(crate) type Ended = BTreeMap<Origin, u64>;

/// いまの様子(本体も入る)
pub(crate) fn look() -> Vec<Proc> {
    let one = |r: Running| {
        let seen = crate::process::see(r);
        let argv = seen.as_ref().map(|s| s.argv.as_slice()).unwrap_or_default();
        let text = |n: &str| seen.as_ref()?.env(n)?.into_os_string().into_string().ok();
        let origin = || Some((text(crate::SESSION_ENV)?, text(crate::wrap::PTY_SESSION_ENV)?));
        Proc {
            pid: r.pid,
            parent: r.parent,
            start: r.start,
            origin: seen.as_ref().filter(|s| s.has_env()).map(|_| origin()),
            ours: ours(argv),
            place: coalition(r.pid),
            program: crate::doctor::program(argv),
        }
    };
    crate::process::running().into_iter().map(one).collect()
}

/// 立てたセッションのほかからも、つないで使うもの。端末の入れ物(人が別の端末からつなぐ)と、共用の常駐のもの
const SHARED: [&str; 17] = [
    "tmux",
    "screen",
    "SCREEN",
    "zellij",
    "dtach",
    "abduco",
    "watchman",
    "sccache",
    "adb",
    "ssh",
    "ssh-agent",
    "gpg-agent",
    "bazel",
    "buck2",
    "dockerd",
    "colima",
    "limactl",
];

/// 止めてはいけないものか:本体・持ち手・画面のアプリ(エージェントの中から開き直すと、印を受け継ぐ)と、[`SHARED`]。
/// Codex の共用の app-server や Gradle の daemon のように、名前だけでは分からないものは、引数の `daemon` などで見る
fn ours(argv: &[String]) -> bool {
    let sub = argv.get(1).map(String::as_str);
    // 裏のサーバーは、引数を「tmux: server」のように書き換えることがある
    let name = crate::doctor::name(argv).split(':').next().unwrap_or_default();
    let word = |a: &String| a == "app-server" || a.to_ascii_lowercase().contains("daemon");
    match name {
        "Garenne" | "garenne-pty" => true,
        "garenne" => matches!(sub, Some("serve" | "pty-serve")),
        n => SHARED.contains(&n) || argv.iter().any(word),
    }
}

/// 止めるもの。`ended` の印を持つもののうち、次のどれでもないもの:
///
/// - `me`・本体・持ち手・画面のアプリと、その下にいるもの(印を受け継いだだけの、人のシェルなど)
/// - 親をたどり切れないもの
/// - 持ち手と違うところから立ったもの(`open` で開いた、人のアプリとその子)
pub(crate) fn pick<'a>(all: &'a [Proc], ended: &Ended, me: u32) -> Vec<&'a Proc> {
    let by: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
    let marked = |p: &'a Proc| {
        let origin = p.origin.as_ref()?.as_ref()?;
        Some((p, origin, *ended.get(origin)?))
    };
    let left = |(p, o, place): &(&Proc, &Origin, u64)| {
        p.pid > 1 && p.pid != me && !p.ours && p.place == Some(*place) && free(p, o, &by, me)
    };
    all.iter().filter_map(marked).filter(left).map(|(p, ..)| p).collect()
}

/// 親を、このセッションの外に出るまでたどって、本体・持ち手・アプリの下にいないと確かめられたか
fn free(p: &Proc, origin: &Origin, by: &HashMap<u32, &Proc>, me: u32) -> bool {
    let (mut at, mut met) = (p, HashSet::from([p.pid]));
    loop {
        // 親がもういない
        if at.parent <= 1 {
            return true;
        }
        // 親がほかのユーザーのもの(ターミナルのアプリの `login` など)なら、一覧に無い
        let Some(up) = by.get(&at.parent).filter(|_| met.insert(at.parent)) else { return false };
        if up.ours || up.pid == me {
            return false;
        }
        if up.origin.as_ref().is_some_and(|o| o.as_ref() != Some(origin)) {
            return true;
        }
        at = up;
    }
}

/// 止めた記録の1行(1つのセッションの分)。引数は、秘密が入りうるので写さない
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub v: u32,
    pub at_ms: u64,
    pub session: String,
    pub programs: Vec<String>,
    pub count: usize,
    /// 頼んでも終わらず、落としたもの
    pub forced: usize,
    /// 落としてもいなくならなかったもの
    pub stuck: usize,
    /// いちばん長く動いていたものの、立ってからの長さ
    pub age_ms: u64,
}

const LINE_VERSION: u32 = 1;
pub(crate) const FILE: &str = "leftovers.jsonl";

pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

pub(crate) fn keep(data: &Path, line: &Line) -> Result<()> {
    let path = data.join(FILE);
    read_repaired(&path)?;
    append_json(&path, line)
}

/// `since_ms` からあとに止めた数
pub(crate) fn count_since(raw: &[u8], since_ms: u64) -> usize {
    let lines = raw.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Line>(l).ok());
    lines.filter(|l| l.v == LINE_VERSION && l.at_ms >= since_ms).map(|l| l.count - l.stuck.min(l.count)).sum()
}

/// 止める。返すのは、セッションごとの記録。終わるのを待つので、作業スレッドで呼ぶ
pub(crate) fn stop(targets: &[&Proc]) -> Vec<Line> {
    let gone = |p: &&&Proc| proc_gone(p.pid, p.start);
    // 番号が、ほかのものに使い回されていないかを、直前に確かめる
    let send = |p: &&&Proc, sig| process_start(p.pid) == Some(p.start) && unsafe { libc::kill(p.pid as i32, sig) } == 0;
    // 見てから頼むまでに自分で終わったものは、止めた数に入れない
    let targets: Vec<&Proc> = targets.iter().filter(|p| !gone(p) && send(p, libc::SIGTERM)).copied().collect();
    let wait = |long: Duration| {
        let begin = Instant::now();
        while begin.elapsed() < long && !targets.iter().all(|p| gone(&p)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        targets.iter().filter(|p| !gone(p)).map(|p| p.pid).collect::<HashSet<u32>>()
    };
    let forced = wait(ASKED);
    let stuck = if forced.is_empty() {
        HashSet::new()
    } else {
        targets.iter().for_each(|p| _ = send(&p, libc::SIGKILL));
        wait(KILLED)
    };
    let mut by: BTreeMap<&str, Vec<&Proc>> = BTreeMap::new();
    for p in &targets {
        if let Some(Some((session, _))) = &p.origin {
            by.entry(session).or_default().push(p);
        }
    }
    let line = |(session, ps): (&str, Vec<&Proc>)| Line {
        v: LINE_VERSION,
        at_ms: now_ms(),
        session: session.into(),
        programs: ps.iter().map(|p| p.program.clone()).collect::<BTreeSet<_>>().into_iter().collect(),
        count: ps.len(),
        forced: ps.iter().filter(|p| forced.contains(&p.pid)).count(),
        stuck: ps.iter().filter(|p| stuck.contains(&p.pid)).count(),
        age_ms: ps.iter().map(|p| crate::process::age_ms(p.start)).max().unwrap_or(0),
    };
    by.into_iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u32 = 900;

    fn origin(s: &str) -> Option<Option<Origin>> {
        Some(Some((s.into(), format!("pty-{s}"))))
    }

    fn proc(pid: u32, parent: u32, origin: Option<Option<Origin>>) -> Proc {
        Proc { pid, parent, start: 1, origin, ours: false, place: Some(7), program: "x".into() }
    }

    fn ended() -> Ended {
        BTreeMap::from([(("a".into(), "pty-a".into()), 7)])
    }

    fn picked(all: &[Proc]) -> Vec<u32> {
        pick(all, &ended(), ME).iter().map(|p| p.pid).collect()
    }

    #[test]
    fn what_others_may_use_is_not_a_leftover() {
        let of = |line: &str| ours(&line.split(' ').map(String::from).collect::<Vec<_>>());
        for line in [
            "/x/garenne serve",
            "/x/.garenne-wrapped pty-serve",
            "garenne-pty serve",
            "/A/Garenne.app/Contents/MacOS/Garenne",
            "tmux: server",
            "tmux new -d",
            "/h/codex app-server --listen unix://",
            "java -cp x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8",
            "git fsmonitor--daemon run",
        ] {
            assert!(of(line), "{line}");
        }
        for line in ["python3 server.py", "node vite", "garenne inbox --follow", "codex exec hi", ""] {
            assert!(!of(line), "{line}");
        }
    }

    #[test]
    fn only_what_an_ended_session_left_is_picked() {
        let holder = || Proc { ours: true, ..proc(50, 1, Some(None)) };
        let cases: Vec<(&str, Vec<Proc>, Vec<u32>)> = vec![
            ("親を失ったもの", vec![proc(10, 1, origin("a"))], vec![10]),
            ("その子も", vec![proc(10, 1, origin("a")), proc(11, 10, origin("a"))], vec![10, 11]),
            ("環境の読めない親をはさむ", vec![proc(10, 1, None), proc(11, 10, origin("a"))], vec![11]),
            ("印の無いもの", vec![proc(10, 1, Some(None)), proc(11, 1, None)], vec![]),
            ("動いているセッションのもの", vec![proc(10, 1, origin("b"))], vec![]),
            (
                "同じ ID で立て直したもの・印だけ受け継いだ、ほかのペインのもの",
                vec![proc(10, 1, Some(Some(("a".into(), "pty-new".into()))))],
                vec![],
            ),
            ("本体・持ち手・アプリ", vec![Proc { ours: true, ..proc(10, 1, origin("a")) }], vec![]),
            (
                "印を受け継いだアプリの子",
                vec![Proc { ours: true, ..proc(10, 1, origin("a")) }, proc(11, 10, origin("a"))],
                vec![],
            ),
            ("持ち手の下にまだいるもの", vec![holder(), proc(10, 50, origin("a")), proc(11, 1, origin("a"))], vec![11]),
            ("ほかのセッションの下", vec![holder(), proc(10, 50, origin("b")), proc(11, 10, origin("a"))], vec![11]),
            ("`open` で開いたもの", vec![Proc { place: Some(8), ..proc(10, 1, origin("a")) }], vec![]),
            ("どこから立ったか分からない", vec![Proc { place: None, ..proc(10, 1, origin("a")) }], vec![]),
            ("親が一覧に無い(ほかのユーザーのもの)", vec![proc(10, 40, origin("a"))], vec![]),
            ("本体と、その子", vec![proc(ME, 1, origin("a")), proc(10, ME, origin("a"))], vec![]),
            ("親が輪になっている", vec![proc(10, 11, origin("a")), proc(11, 10, origin("a"))], vec![]),
        ];
        for (what, all, want) in cases {
            assert_eq!(picked(&all), want, "{what}");
        }
    }

    /// どう組み合わせても、止めるのは「印を持ち、そのセッションが終わったもの」のうちだけで、本体・持ち手・アプリとその子は入らない
    #[test]
    fn whatever_the_mix_only_marked_ones_of_ended_sessions_are_picked() {
        let origins = [origin("a"), origin("b"), Some(Some(("a".into(), "pty-new".into()))), Some(None), None];
        // 1つのプロセスの形:印 5 × 本体などか 2 × 所 2
        let kinds: Vec<_> =
            (0..20).map(|k| (origins[k % 5].clone(), k / 5 % 2 == 1, Some(7 + (k / 10) as u64))).collect();
        let (mut some, mut n) = (0, 0);
        for shape in 0..20 * 20 * 20 {
            // 親は、前のもの・PID 1・いないもの
            for parents in 0..9 {
                let up = |i: u32, k: u32| [1, 9 + i, 40][k as usize % 3];
                let make = |i: u32, k: usize, parent: u32| {
                    let (origin, ours, place) = kinds[k].clone();
                    Proc { ours, place, ..proc(10 + i, parent, origin) }
                };
                let all = [
                    make(0, shape % 20, 1),
                    make(1, shape / 20 % 20, up(1, parents % 3)),
                    make(2, shape / 400, up(2, parents / 3)),
                ];
                n += 1;
                for p in pick(&all, &ended(), ME) {
                    some += 1;
                    assert_eq!(p.origin, origin("a"), "{all:?}");
                    assert!(!p.ours && p.place == Some(7), "{all:?}");
                    // 同じ印の親をたどって、本体・持ち手・アプリに着くものは入らない
                    let mut at = p;
                    while let Some(up) = all.iter().find(|q| q.pid == at.parent) {
                        assert!(!up.ours, "{all:?}");
                        if up.origin.is_some() && up.origin != origin("a") {
                            break;
                        }
                        at = up;
                    }
                }
            }
        }
        assert!(some > 1000 && n == 72_000, "{some} / {n}");
    }
}
