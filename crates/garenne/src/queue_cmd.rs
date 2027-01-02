//! `garenne queue`:重い処理の順番待ち。

use super::QueueCmd;
use anyhow::{Context, Result, bail};
use garenne::places::{self, HERE, Need};
use garenne::proto::Op;
use garenne::queue::{HELD_ENV, Job, JobView, Priority, QueueView, WEIGHT_ENV, Weight, command_line, length};
use garenne::store::now_ms;
use garenne::{client, visible};
use std::path::Path;

pub(crate) async fn run(sock: &Path, data: &Path, cmd: &QueueCmd) -> Result<()> {
    match cmd {
        QueueCmd::Run { weight, priority, alone, at, argv } => {
            if *alone && *weight == garenne::queue::Weight::Light {
                bail!("--alone は、重いもの(--weight heavy)にだけ付けられる");
            }
            // 読めない設定のわけは、列に並んでから `garenne queue` に出す
            if let (Some(at), Ok(all)) = (at, garenne::places::load()) {
                match all.iter().find(|p| p.name == *at).map(|p| &p.connect) {
                    None => bail!("{} という実行先は、places.toml に無い", visible(at)),
                    Some(garenne::places::Connect::Handoff) => {
                        bail!("{} では、コマンドを流せない(仕事だけを任せる先)", visible(at))
                    }
                    _ => {}
                }
            }
            let ask = Ask { argv: argv.clone(), weight: *weight, priority: *priority, alone: *alone, at: at.clone() };
            return run_in_turn(sock, data, ask).await;
        }
    }
}

pub(crate) async fn show(sock: &Path, json: bool) -> Result<()> {
    let (res, _) = client::request(sock, Op::Queue).await?;
    let q = res.queue.context("本体が列の様子を返さなかった")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&q)?);
    } else {
        print(&q);
    }
    Ok(())
}

/// 順番を待つ頼み
struct Ask {
    argv: Vec<std::ffi::OsString>,
    weight: Weight,
    priority: Priority,
    alone: bool,
    /// 指した実行先
    at: Option<String>,
}

impl Ask {
    fn cmd(&self) -> String {
        command_line(&self.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>())
    }

    fn needs(&self) -> Vec<Need> {
        let mut needs = garenne::command_needs::needs_of(&self.cmd());
        // 標準入力と環境変数は、ほかの先へは渡らない
        // 向こうで効かないと、違うものを確かめることになるもの(`_` で終わるものは、その先が何でも)
        const ENVS: [&str; 14] = [
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTC_BOOTSTRAP",
            "RUSTUP_TOOLCHAIN",
            "RUST_TEST_",
            "CARGO_ENCODED_",
            "CARGO_BUILD_",
            "CARGO_PROFILE_",
            "CARGO_UNSTABLE_",
            "CARGO_INCREMENTAL",
            "NIX_CONFIG",
        ];
        let matters = |name: &str| {
            // できたファイルの置き場は、送れば関係ない
            (name.starts_with("CARGO_TARGET_") && name != "CARGO_TARGET_DIR")
                || ENVS.iter().any(|e| name == *e || (e.ends_with('_') && name.starts_with(e)))
        };
        let xcode = std::env::var("DEVELOPER_DIR").is_ok_and(|d| picks_xcode(&d, &needs));
        if xcode || stdin_may_have_data() || std::env::vars_os().any(|(k, _)| k.to_str().is_some_and(matters)) {
            let own: Need = "human-files".parse().expect("決まった言葉");
            if !needs.contains(&own) {
                needs.push(own);
            }
        }
        needs
    }
}

/// 環境変数 `DEVELOPER_DIR` の `dir` で、`needs` に要る Xcode を選んでいるか(Nix の開発環境が自分の SDK に向けたものは数えない)
fn picks_xcode(dir: &str, needs: &[Need]) -> bool {
    !dir.is_empty() && !dir.starts_with("/nix/") && needs.iter().any(|n| n.to_string().starts_with("xcode"))
}

/// 標準入力に、読めるものがありうるか(ファイルか、書く側の開いているパイプ)
fn stdin_may_have_data() -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(libc::STDIN_FILENO, &mut st) } != 0 {
        return false;
    }
    let mut n: libc::c_int = 0;
    match st.st_mode & libc::S_IFMT {
        libc::S_IFREG => true,
        libc::S_IFIFO | libc::S_IFSOCK => {
            let mut p = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            let ended = unsafe { libc::poll(&raw mut p, 1, 0) } > 0 && p.revents & libc::POLLHUP != 0;
            // 中身を残したまま、書く側が閉じていることもある
            !ended || unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &raw mut n) != 0 || n > 0 }
        }
        _ => false,
    }
}

/// 並び直すときに、前にだめだったことを伝える
#[derive(Default)]
struct Tried {
    avoid: Vec<String>,
    down: Option<(String, String)>,
    /// 始められなかった回数。つながるのに何度も始められないものを、いつまでも繰り返さない
    fails: u32,
    /// 枠を持ったものの中から頼んでいる
    nested: bool,
}

/// `garenne queue run`:順番を待ち、自分を `argv` に置き換える。戻るのは、流せなかったときだけ。列を使えなければ、
/// 一言出してそのまま流す
async fn run_in_turn(sock: &Path, data: &Path, ask: Ask) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let (bin, args) = ask.argv.split_first().context("流すコマンドが無い")?;
    let mut cmd = std::process::Command::new(bin);
    cmd.args(args);
    // もう枠を持っているものの中なら、並ばない。軽い枠しか持っていないのに重いものを流すときは、重い枠を待つ(重いものは軽い枠を
    // 待たないので、持ったまま待っても止まらない)
    let held = std::env::var_os(HELD_ENV).is_some_and(|s| s == sock.as_os_str());
    let light = std::env::var_os(WEIGHT_ENV).is_some_and(|w| w == Weight::Light.name());
    // 中から呼んだものも、ここではさせないことや、指した先があれば、決め直す(ほかの先の枠を待っても、互いに待ち合わない)
    let elsewhere =
        held && ask.at.as_deref() != Some(HERE) && (ask.at.is_some() || places::kept_from_here(&ask.needs()));
    if !held || (light && ask.weight == Weight::Heavy) || elsewhere {
        let queued_ms = now_ms();
        let mut tried = Tried { nested: held, ..Default::default() };
        loop {
            match wait_turn(sock, data, &ask, queued_ms, &tried).await? {
                Turn::Alone(why) => {
                    // 実行先を分けているのに黙ってここで流すと、ここではさせないと決めたことを始めてしまう
                    if ask.at.as_deref() != Some(HERE) && (ask.at.is_some() || !places::only_here()) {
                        bail!(
                            "列を使えないので、どこで流すかを決められない({})。この機械で流してよければ --at {HERE} を付ける",
                            garenne::visible_line(&why)
                        );
                    }
                    eprintln!("garenne: 重い処理の列を使えないので、並ばずに流す({})", garenne::visible_line(&why));
                    cmd.env_remove(WEIGHT_ENV);
                }
                Turn::Here => _ = cmd.env(WEIGHT_ENV, ask.weight.name()),
                Turn::At(at) => {
                    let name = at.name.clone();
                    let shown = garenne::visible_line(&name);
                    // すぐ並び直して、使っていた枠を空ける
                    tried.down = None;
                    match run_at(sock, at, &ask).await? {
                        Missed::Down(why) => {
                            tried.fails += 1;
                            if tried.fails >= 5 {
                                let why = format!("{shown} で、{} 回続けて始められない: {why}", tried.fails);
                                garenne::far::finish(garenne::far::Outcome::NotStarted(why))
                            }
                            eprintln!("garenne: {shown} につながらない({why})。列に戻って待つ");
                            tried.down = Some((name, why));
                        }
                        Missed::Refused(why) if ask.at.is_some() => {
                            garenne::far::finish(garenne::far::Outcome::Refused(why))
                        }
                        Missed::Refused(why) => {
                            eprintln!("garenne: {shown} には送れない({why})。ほかで流せるのを待つ");
                            tried.avoid.push(name);
                        }
                    }
                    continue;
                }
            }
            break;
        }
        cmd.env(HELD_ENV, sock);
    }
    let e = cmd.exec();
    eprintln!("garenne: {} を流せない: {e}", garenne::visible_line(&bin.to_string_lossy()));
    // シェルと同じ終了コード
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

/// 送って流せなかったわけ(コマンドは動いていない)
enum Missed {
    /// つながらないか、向こうで始められない
    Down(String),
    /// この中身は送れないか、向こうのディスクの空きが足りない
    Refused(String),
}

/// 本体の決めた実行先 `to` に送って流し、同じ終わり方で終わる(戻らない)。始められなかったときだけ、わけを返す。相手は、本体が選んだ
/// ときのものを使う(設定を読み直すと、選んだあとに書き換わった別の相手へ送りうる)
async fn run_at(sock: &Path, to: garenne::proto::At, ask: &Ask) -> Result<Missed> {
    use garenne::far;
    let argv = ask.argv.iter().map(|a| a.to_str().map(String::from).context("コマンドが UTF-8 でない"));
    let argv: Vec<String> = argv.collect::<Result<_>>()?;
    let host = to.host.context("本体が、送る相手を返さなかった")?;
    let cwd_text = std::env::current_dir()?.to_string_lossy().into_owned();
    let cwd = std::env::current_dir()?;
    let (sock, rt) = (sock.to_path_buf(), tokio::runtime::Handle::current());
    let sent = move |s: &far::Start| {
        let op = garenne::proto::Op::QueueSent { number: s.job.clone(), tree: s.tree.clone(), cwd: cwd_text };
        // 伝わらなくても流す(関門で数えられないだけ)
        let told = rt.block_on(async {
            let ask = garenne::client::request(&sock, op);
            tokio::time::timeout(std::time::Duration::from_secs(10), ask).await.context("本体が答えない")?
        });
        if let Err(e) = told {
            eprintln!("garenne: 流す中身の番号を、本体に残せない: {}", garenne::visible_line(&format!("{e:#}")));
        }
    };
    match tokio::task::spawn_blocking(move || far::run(&host, &cwd, &argv, sent)).await? {
        far::Outcome::Offline(why) | far::Outcome::NotStarted(why) => Ok(Missed::Down(why)),
        // 同じ先に頼み直すと、片付けを何度もくり返すので、送れないときと同じに、ほかの先を選ぶ
        far::Outcome::Refused(why) | far::Outcome::Full(why) => Ok(Missed::Refused(why)),
        o => far::finish(o),
    }
}

/// 順番が来たあと、どう流すか
enum Turn {
    /// この機械で流す
    Here,
    /// ほかの実行先で流す
    At(garenne::proto::At),
    /// 列を使えない(わけ)
    Alone(String),
}

/// 順番を待つ
async fn wait_turn(sock: &Path, data: &Path, ask: &Ask, queued_ms: u64, tried: &Tried) -> Result<Turn> {
    use garenne::client;
    use std::time::Duration;
    use tokio::io::AsyncBufReadExt;
    use tokio::time::{Instant, sleep, timeout};
    let (cmd, needs) = (ask.cmd(), ask.needs());
    let op = || garenne::proto::Op::QueueRun {
        cmd: cmd.clone(),
        cwd: std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
        task: std::env::var(garenne::task::TASK_ENV).ok().filter(|t| !t.is_empty()),
        weight: ask.weight,
        priority: ask.priority,
        alone: ask.alone,
        queued_ms,
        needs: needs.clone(),
        at: ask.at.clone(),
        avoid: tried.avoid.clone(),
        down: tried.down.clone(),
        nested: tried.nested,
    };
    if let Err(e) = client::ensure_server(sock, data).await {
        return Ok(Turn::Alone(format!("{e:#}")));
    }
    // 本体が入れ替わっているあいだは、つながらなくても待つ
    let mut swapping: Option<Instant> = None;
    let mut told = false;
    loop {
        let got = match timeout(Duration::from_secs(10), client::request(sock, op())).await {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("本体が答えない")),
        };
        let (res, mut stream) = match got {
            Ok(x) => x,
            Err(e) => {
                let why = format!("{e:#}");
                if why.contains(garenne::proto::STOPPING) {
                    swapping.get_or_insert_with(Instant::now);
                }
                match swapping {
                    Some(at) if at.elapsed() < Duration::from_secs(60) => {
                        // 誰も立て直さなければ、自分で立てる
                        if at.elapsed() > Duration::from_secs(10) {
                            let _ = client::ensure_server(sock, data).await;
                        }
                        sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    _ => return Ok(Turn::Alone(why)),
                }
            }
        };
        let mut line = String::new();
        let mut next = std::pin::pin!(stream.read_line(&mut line));
        let read = match timeout(Duration::from_millis(500), &mut next).await {
            Ok(r) => r,
            Err(_) => {
                if !told {
                    told = true;
                    tell_waiting(&res);
                }
                next.await
            }
        };
        if read.unwrap_or(0) == 0 {
            // 本体が入れ替わった。元の順番で並び直す
            swapping = Some(Instant::now());
            sleep(Duration::from_millis(500)).await;
            continue;
        }
        let go: garenne::proto::Response = serde_json::from_str(&line).context("本体の答えが読めない")?;
        if !go.ok {
            bail!("{}", go.error.unwrap_or_default());
        }
        if told {
            eprintln!("garenne: 順番が来たので流す({}待った)", length(now_ms().saturating_sub(queued_ms)));
        }
        let asked_here = ask.at.as_deref() == Some(HERE);
        return match go.at {
            Some(at) if at.name != HERE => {
                eprintln!("garenne: {} で流す(できたファイルは、こちらには戻らない)", garenne::visible_line(&at.name));
                Ok(Turn::At(at))
            }
            // 前の版の本体は、要ることも指した先も読まずに、ここで流させようとする
            None if !asked_here && (ask.at.is_some() || !places::only_here()) => {
                bail!("動いている本体が、実行先の設定を見ていない(版が古いか、設定の置き場が違う)。本体を立て直す")
            }
            _ => Ok(Turn::Here),
        };
    }
}

fn tell_waiting(res: &garenne::proto::Response) {
    let Some((q, me)) = res.queue.as_ref().zip(res.queued) else { return };
    let Some(i) = q.waiting.iter().position(|j| j.job.id == me) else { return };
    let same = |j: &&JobView| j.job.weight == q.waiting[i].job.weight;
    let eta = q.waiting[i].eta_ms.map(|ms| format!("。あと{}くらい", length(ms))).unwrap_or_default();
    eprintln!(
        "garenne: 重い処理の列で待つ({}ものが、動いている {} 件・前に {} 件{eta})。様子は `garenne queue` で見る",
        q.waiting[i].job.weight.label(),
        q.running.iter().filter(same).count(),
        q.waiting[..i].iter().filter(same).count(),
    );
    if let Some(w) = q.warning.as_ref().filter(|_| q.waiting[i].disk) {
        eprintln!("garenne: 注意:{}", garenne::visible(w));
    }
}

/// `garenne queue` の出力
fn print(q: &QueueView) {
    let who = |j: &JobView| match (&j.title, j.role, &j.job.by) {
        (Some(t), ..) => format!("タスク「{}」", garenne::visible_line(t)),
        (None, Some(garenne::session::Role::Desk), _) => "メインエージェント".into(),
        (None, _, Some(_)) => "タスクの外のセッション".into(),
        (None, _, None) => "人".into(),
    };
    let what = |j: &JobView| {
        let cmd = garenne::visible_line(&j.job.cmd);
        let cut: String = cmd.chars().take(100).collect();
        if cut.len() < cmd.len() { format!("{cut}…") } else { cut }
    };
    let now = now_ms();
    let since = |at: u64| length(now.saturating_sub(at));
    let ends = |j: &JobView| match j.ends_ms {
        Some(at) => format!("{}ごろ終わる", garenne::routine::clock_label(at)),
        None if j.usual_ms.is_some() && j.job.started_ms.is_some() => "いつもより長い".into(),
        None => "終わりは分からない".into(),
    };
    println!(
        "動いているもの({}。重いものは {} つ、軽いものは {} つ、重いものと並べる短いものは {} つまで)",
        q.running.len(),
        q.heavy,
        q.light,
        q.short
    );
    let weight = |j: &Job| match (j.aside, j.short) {
        (true, _) => "短い(並べて流す)",
        (false, true) => "短い",
        _ => j.weight.label(),
    };
    for j in &q.running {
        let usual = j.usual_ms.map(|ms| format!("(いつもは{})", length(ms))).unwrap_or_default();
        let ran = since(j.job.started_ms.unwrap_or(now));
        let at = j.job.sent.as_ref().map(|s| format!("@{}", garenne::visible_line(&s.at))).unwrap_or_default();
        println!("  {}{at}\t{ran}{usual}\t{}\t{}\t{}", weight(&j.job), ends(j), who(j), what(j));
    }
    println!("待っているもの({}。流す順)", q.waiting.len());
    for j in &q.waiting {
        let eta = j.eta_ms.map(|ms| format!("(あと{}くらい)", length(ms))).unwrap_or_default();
        let kind = format!("{}・{}", weight(&j.job), j.job.priority.label());
        println!("  {kind}\t{}待った{eta}\t{}\t{}\t{}", since(j.job.queued_ms), ends(j), who(j), what(j));
        if let Some(why) = &j.hold {
            println!("    流せる先が無い:{}", garenne::visible_line(why));
        }
    }
    if let Some(w) = &q.warning {
        eprintln!("garenne: 注意:{}", garenne::visible(w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_xcode_keeps_the_work_here() {
        let needs = |n: &str| vec![n.parse().unwrap()];
        let app = "/Applications/Xcode_27.app/Contents/Developer";
        assert!(picks_xcode(app, &needs("xcode >= 1")) && !picks_xcode(app, &needs("tool.cargo >= 1")));
        assert!(!picks_xcode("/nix/store/x-apple-sdk", &needs("xcode >= 1")) && !picks_xcode("", &needs("xcode >= 1")));
    }
}
