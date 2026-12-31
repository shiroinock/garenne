//! リードが手を止めているあいだ、何を待っているかを見て残す(記録は `crate::waits`)。

use super::*;
use crate::flow::FlowStatus;
use crate::records::PrTold;
use crate::routine::now;
use crate::task::{PlannedPr, PrState, TaskRec};
use crate::waits::{Event, KEEP_MS, LONGEST_MS, MAX_POLL_MS, Next, On};
use std::collections::{BTreeSet, HashMap};

/// 待ちを見る間(`GARENNE_WAITS_POLL_MS`。0 なら見ない)
pub(super) fn waits_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_WAITS_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 上に聞いてから、これより長くは、答えを待っているとみなさない(人が端末で直に答えると、答えが記録に残らないので)
const DESK_MS: u64 = 2 * 60 * 60_000;

/// 開いている PR の様子
#[derive(Clone, Copy, PartialEq)]
enum Pr {
    /// CI を待っている
    Ci,
    /// マージできる
    Ready,
    /// CI は通ったが、GitHub が止めている(承認が足りない、など)
    Blocked,
    /// リードが何かするまで進まない(CI が落ちた・下書き)
    Stuck,
    /// リードが取り込むまで進まない(ぶつかっている・遅れている)
    Behind,
    /// CI は通り、マージできるかを GitHub が調べている(ふつうは数秒で決まる)。マージを待っているとみなす
    Checking,
    /// もう閉じたかマージされた(記録には、PR の見張りが書く)
    Over,
}

/// PR の URL ごとの、聞けた時刻・head・様子
type Prs = HashMap<String, (tokio::time::Instant, String, Pr)>;

/// タスクごとの、最後に書いた時刻と、そのとき待っていたもの・渡せたチケット
type Kept = HashMap<String, (u64, BTreeSet<On>, Option<Next>)>;

/// PR の URL ごとの、head と、その CI の終わり方(終わっていなければ無し)。もう開いていなければ、その様子
type Ends = HashMap<String, Result<(String, Option<End>, crate::gate::Ran), PrState>>;

/// 見て回るあいだにマージされた(閉じた)PR の、終わりに見た head と CI
type Last = HashMap<String, (String, End, crate::gate::Ran)>;

/// CI の終わり方
enum End {
    Passed,
    /// 付いている検査は通ったが、GitHub がマージを止めている(承認か、まだ付いていない検査を待っている)
    Blocked,
    /// 落ちた。見た検査(流し直すと変わる)
    Failed(crate::gate::Ran),
}

pub(super) async fn watch_waits(core: Arc<Core>, every: Duration) {
    let every = every.min(Duration::from_millis(MAX_POLL_MS));
    // GitHub の答えは遅いことがあるので、分けて聞く(ほかの待ちの記録が欠けないように)。記録を読めなくても、リードには知らせる
    let prs = Arc::new(Mutex::new(Prs::new()));
    tokio::spawn(watch_prs(core.clone(), every, prs.clone()));
    let dir = core.data_dir.clone();
    // 前の本体が書いた待ちが終わっていれば、終わったと書けるように
    let mut kept = match tokio::task::spawn_blocking(move || crate::waits::last(&dir)).await {
        Ok(Ok(k)) => k,
        Ok(Err(e)) => {
            eprintln!("garenne: タスクリードの待ちの記録を読めないので、残さない: {e:#}");
            return;
        }
        Err(_) => return,
    };
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let prs = prs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Err(e) = look(&core, &prs, &mut kept).await {
            eprintln!("garenne: タスクリードの待ちを見られない: {e:#}");
        }
    }
}

impl End {
    /// もう開いていない PR の、CI の終わり(マージできるかは、もう関係ない)
    fn over(seen: &crate::github::Seen) -> Option<End> {
        match crate::gate::ci_passed(seen) {
            Some(true) => Some(End::Passed),
            _ => crate::gate::ci_failed(seen).map(End::Failed),
        }
    }

    /// まだ終わっていなければ無し
    ///
    /// `drafting` は、ワークフローが下書きのまま進めている PR か。下書きを外すまでは、本体が続きを進めるので、通ったと知らせない
    fn of(seen: &crate::github::Seen, drafting: bool) -> Option<End> {
        // 必須の検査がまだ付いていないうちは、終わったとみなさない
        let sure = !(seen.draft && drafting)
            && (seen.running == 0 || matches!(seen.merge_state.as_str(), "CLEAN" | "HAS_HOOKS" | "UNSTABLE"));
        match crate::gate::ci_passed(seen) {
            // マージできるかを調べている途中なら、決まってから知らせる
            Some(true) if seen.merge_state == "UNKNOWN" => None,
            Some(true) if sure && seen.merge_state == "BLOCKED" => Some(End::Blocked),
            Some(true) if sure => Some(End::Passed),
            _ => crate::gate::ci_failed(seen).map(End::Failed),
        }
    }

    /// commit `head` の、どの終わりを知らせたかの印
    fn mark(&self, head: &str) -> Result<String> {
        Ok(match self {
            End::Passed => format!("{head} ok"),
            End::Blocked => format!("{head} blocked"),
            End::Failed(ran) => format!("{head} ng {}", serde_json::to_string(ran)?),
        })
    }

    /// PR の題に続ける文
    fn text(&self) -> &'static str {
        match self {
            End::Passed => "の CI が通った",
            End::Blocked => {
                "は、付いている CI が通ったが、GitHub がマージを止めている(承認か、まだ付いていない検査を待っている)"
            }
            End::Failed(_) => "の CI が落ちた",
        }
    }
}

/// 覚え `m` のことを、もう知らせてあるか。落ちた CI は、同じ commit の同じ回なら、検査が足されていても同じ
fn same_mark(m: &str, now: &str) -> bool {
    let ran = |s: &str| {
        let (head, ran) = s.split_once(" ng ")?;
        Some((head.to_string(), serde_json::from_str::<crate::gate::Ran>(ran).ok()?))
    };
    match (ran(m), ran(now)) {
        (Some((a, before)), Some((b, after))) => a == b && crate::gate::same_run(&before, &after),
        _ => m == now,
    }
}

/// どの PR の何を知らせたか(PR の URL ごと)。本体が立て直っても、知らせ損ねも、知らせ直しもしないように、ファイルに残す
fn told_file(core: &Core) -> PathBuf {
    core.data_dir.join("pr-told.json")
}

/// 知らせかけたことを、`told` に覚えるときの頭
const TELLING: &str = "telling ";

/// `key` が `mark` になったことを、リードに1度だけ知らせて、覚える。知らせられなければ、覚えない(次の回に知らせ直す)。
/// 知らせる前に、その回の印をファイルに残し、知らせにも付ける。届いてから覚えるまでに本体が落ちても、立て直した本体は同じ印で
/// 知らせるので、重ならない。印には時刻を入れる(閉じて開き直した PR がまた閉じた、などの、同じ文の新しい知らせは届くように)
async fn tell_and_keep(
    core: &Arc<Core>,
    t: &TaskRec,
    lead: &str,
    told: &mut HashMap<String, String>,
    (key, mark): (&str, String),
    body: String,
) -> Result<()> {
    let telling = format!("{TELLING}{key}");
    let at = match begun(told, key, &mark, &body) {
        Some(at) => at.to_string(),
        None => {
            let at = now().to_string();
            let mut next = told.clone();
            next.insert(telling.clone(), format!("{at} {mark}\n{body}"));
            // 残せなかった印は、使わない
            save_told(core, &next).await?;
            *told = next;
            at
        }
    };
    if !super::deliver::tell_once(core, t, lead, body, format!("{at} {key}")).await {
        return Ok(());
    }
    told.remove(&telling);
    told.insert(key.into(), mark);
    save_told(core, told).await
}

/// 同じことを知らせかけていれば、その回の時刻。落ちた CI は、検査が足されていても同じ回とみなす
fn begun<'a>(told: &'a HashMap<String, String>, key: &str, mark: &str, body: &str) -> Option<&'a str> {
    let (at, what) = told.get(&format!("{TELLING}{key}"))?.split_once(' ')?;
    let (was, text) = what.split_once('\n')?;
    (same_mark(was, mark) && text == body).then_some(at)
}

/// PR `url` が開いているのを見た。閉じたと知らせたことも、知らせかけたことも忘れる(また閉じたら、新しい知らせにする)
fn reopened(told: &mut HashMap<String, String>, url: &str) {
    if told.get(url).is_some_and(|m| m == "merged" || m == "closed") {
        told.insert(url.into(), "open".into());
    }
    let telling = format!("{TELLING}{url}");
    let what = told.get(&telling).and_then(|v| v.split_once(' ')).map(|(_, what)| what);
    if what.is_some_and(|w| w.starts_with("merged\n") || w.starts_with("closed\n")) {
        told.remove(&telling);
    }
}

/// リードに、CI が終わった・PR が閉じた(マージも)と知らせる(もう1つのタスクを進めていると、自分では気付きにくいので)。1つだけ
/// 持つリードにも同じように知らせる(数で分けると、2つ目を始めた・片付けた境目で終わったものを取りこぼす)
async fn tell_ends(core: &Arc<Core>, ends: &Ends, told: &mut PrTold) -> Result<()> {
    let tasks = open_tasks(core).await?;
    let was = told.clone();
    told.retain(|u, _| tasks.iter().any(|t| t.prs.iter().any(|p| p.url.as_deref() == u.rsplit(' ').next())));
    for t in &tasks {
        for p in &t.prs {
            let Some(url) = &p.url else { continue };
            // 開いているところを見たことを先に覚える(知らせられないうちにマージされても、マージは知らせる)。開き直されたものは、
            // また知らせる
            if p.state == PrState::Open {
                told.entry(url.clone()).or_insert_with(|| "open".into());
                if matches!(ends.get(url), Some(Ok(_))) {
                    reopened(told, url);
                }
            }
            let (mark, end) = match (p.state, ends.get(url)) {
                (PrState::Merged, _) | (PrState::Open, Some(Err(PrState::Merged))) => {
                    ("merged".into(), "がマージされた")
                }
                (PrState::Open, Some(Err(_))) => ("closed".into(), "が、マージされずに閉じられた"),
                (PrState::Open, Some(Ok((head, Some(e), _)))) => (e.mark(head)?, e.text()),
                _ => continue,
            };
            // 開いているところを見ていないもの(前の版のときに済んだもの)は、覚えるだけにする
            let new = told.get(url).map_or(mark != "merged" && mark != "closed", |m| !same_mark(m, &mark));
            if new {
                // 届けられなければ、次の回に知らせ直す
                let Some(lead) = contact_lead(core, t).await else { continue };
                let body = format!(
                    "タスク {}「{}」の PR {}「{}」{end}(worktree は {})。ほかのタスクを進めているところなら、\
                     先に始めたほうを、切りのよいところで先に進める。",
                    t.id, t.title, p.n, p.title, t.worktree
                );
                tell_and_keep(core, t, &lead, told, (url, mark), body).await?;
                continue;
            }
            told.insert(url.clone(), mark);
        }
    }
    if *told != was {
        save_told(core, told).await?;
    }
    Ok(())
}

async fn save_told(core: &Core, told: &HashMap<String, String>) -> Result<()> {
    keep_file(told_file(core), serde_json::to_vec(told)?).await
}

/// `file` の中身を、`text` に置き換える(途中で落ちても、書きかけにならない)
pub(super) async fn keep_file(file: PathBuf, text: Vec<u8>) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, text).and_then(|()| crate::discard::swap(&tmp, &file))
    })
    .await??;
    Ok(())
}

/// 積んだ PR の取り込みを知らせたことを、`told` に覚えるときの頭
const STACK: &str = "stack:";

/// 続けてこれだけ頼めなければ、リードに任せる
const MAX_ASKS: u32 = 10;

/// 下の PR が全部マージされた、積んだ PR(`task pr plan --on`)を、向き先の新しい分で更新するよう GitHub に頼み、リードに知らせる。
/// PR ごとに1度だけ。手元のファイルとブランチには触らない。`failed` は、続けて頼めなかった数
async fn take_in_lower(
    core: &Arc<Core>,
    ends: &Ends,
    told: &mut PrTold,
    failed: &mut HashMap<String, u32>,
) -> Result<()> {
    use crate::github::Update;
    for t in open_tasks(core).await? {
        for p in t.prs.iter().filter(|p| p.state == PrState::Open) {
            let Some(url) = &p.url else { continue };
            let Some(on) = p.on else { continue };
            // 積んだ先を付け直したら、また頼む
            let key = format!("{STACK}{on} {url}");
            let was = told.get(&key).cloned();
            if was.as_deref() == Some("told") || matches!(ends.get(url), Some(Err(_))) {
                continue;
            }
            let mut lowers = t.lowers(p);
            lowers.retain(|q| q.state != PrState::Cancelled);
            let merged = |q: &&PlannedPr| {
                let seen = q.url.as_ref().and_then(|u| ends.get(u));
                q.state == PrState::Merged || matches!(seen, Some(Err(PrState::Merged)))
            };
            let Some(lower) = lowers.first().filter(|_| lowers.iter().all(merged)) else { continue };
            // 伝える相手がいなければ、いるようになってから頼む
            let Some(lead) = contact_lead(core, &t).await else { continue };
            // ワークフローが進めている PR は、head が動くと段がやり直しになるので、終わるのを待つ。まだ PR の無いワークフローは、
            // いまいるブランチのものとみなす。ほかの PR を見ているあいだに始まったかもしれないので、読み直す
            let Ok(fresh) = open_task(core, &t.id).await else { continue };
            let flow = fresh.flow.as_ref().filter(|f| f.active());
            let asking = flow.is_some_and(|f| matches!(f.status, FlowStatus::Asking { .. }));
            let own = flow.is_some_and(|f| f.pr.as_ref() == Some(url));
            let flow = flow.is_some_and(|f| f.pr.is_none());
            let (dir, u) = (PathBuf::from(&t.worktree), url.clone());
            let before = was.as_deref().and_then(|w| w.strip_prefix("asked:"));
            let asked = match before {
                // 頼んだあと、知らせる前に止まった
                Some(b) => Ok(Update::Asked(b.into())),
                None if own => Ok(Update::Held),
                _ => tokio::task::spawn_blocking(move || crate::github::update_branch(&dir, &u, flow)).await?,
            };
            if asked.is_ok() {
                failed.remove(url);
            }
            let (mark, end) = match asked {
                Ok(Update::Asked(b)) => {
                    if before.is_none() {
                        told.insert(key.clone(), format!("asked:{b}"));
                        save_told(core, told).await?;
                    }
                    // シェルで意味を持つ文字の入った名前は、コマンドに入れない
                    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
                    let pull = match b.chars().all(plain) && !b.starts_with('-') {
                        true => format!("ブランチ {b} で `git pull --no-rebase origin {b}` を流して"),
                        false => "この PR のブランチを、手元でも origin に".into(),
                    };
                    let end = format!(
                        "向き先の新しい分の取り込みを GitHub に頼んだ。CI は、取り込んだ commit で始まる。手元のブランチは動かして\
                         いないので、{pull}合わせてから、手元の検査とレビューを流す"
                    );
                    ("told".to_string(), end)
                }
                Ok(Update::Already) => ("told".to_string(), "向き先の新しい分は、もう入っている".into()),
                Ok(Update::Left(why)) => ("told".to_string(), format!("本体からは取り込めない:{why}。自分で取り込む")),
                // 下のマージを待って止まったのかもしれないので、そのことは1度だけ知らせる
                Ok(Update::Held) if !asking || was.as_deref() == Some("held") => continue,
                Ok(Update::Held) => (
                    "held".to_string(),
                    "ワークフローがこのブランチで止まって聞いているので、終わるまで本体は取り込みを頼まない。下のマージを待っていたなら、\
                     向き先の新しい分を自分で取り込んでから、ワークフローをやり直す"
                        .to_string(),
                ),
                // 既定ブランチになるまで待つ。そのことは1度だけ知らせる
                Ok(Update::Base(b)) if was == Some(format!("base:{b}")) => continue,
                Ok(Update::Base(b)) => (
                    format!("base:{b}"),
                    format!(
                        "向き先が {b} なので、既定ブランチ向きになるまで待つ。下のブランチが消えれば GitHub が変える。{b} に向けた\
                         ままにするなら、自分で取り込む"
                    ),
                ),
                Err(e) => {
                    eprintln!("garenne: タスク {} の PR {} の取り込みを頼めない: {e:#}", t.id, p.n);
                    let n = failed.entry(url.clone()).or_default();
                    *n += 1;
                    if *n < MAX_ASKS {
                        continue;
                    }
                    let why = crate::github::one_line(&format!("{e:#}"));
                    ("told".to_string(), format!("本体から取り込みを頼めない({MAX_ASKS} 回続けて失敗した:{why})。自分で取り込む"))
                }
            };
            failed.remove(url);
            let body = format!(
                "下の PR {}「{}」がマージされたので、積んだ PR {}「{}」({url})を見た。{end}。",
                lower.n, lower.title, p.n, p.title
            );
            tell_and_keep(core, &t, &lead, told, (&key, mark), body).await?;
        }
    }
    Ok(())
}

/// 記録した終わり `m` と、いまの終わりが同じ回か。落ちたものは、検査が足されただけなら同じ。通ったものは、足された検査も通って
/// 初めてマージできるので、別に数える
fn same_end(m: &str, now: &str) -> bool {
    use crate::waits::CiEnd;
    type Mark = (String, CiEnd, crate::gate::Ran);
    let read = |s: &str| serde_json::from_str::<Mark>(s).ok();
    match (read(m), read(now)) {
        (Some((a, CiEnd::Failed, before)), Some((b, CiEnd::Failed, after))) => {
            a == b && crate::gate::same_run(&before, &after)
        }
        // 承認が付いて、止まっていたマージができるようになっただけなら、CI は終わり直していない
        (Some((a, was, before)), Some((b, end, after))) if was != CiEnd::Failed && end != CiEnd::Failed => {
            a == b && before == after
        }
        _ => m == now,
    }
}

/// CI が終わったのを見た PR を、同じ回は1度だけ記録する(落ちたことも。タスクリードに知らせられたかには寄らない)
async fn keep_ends(core: &Arc<Core>, ends: &Ends, last: &mut Last, kept: &mut HashMap<String, String>) -> Result<()> {
    let open = ends.iter().filter_map(|(url, end)| match end {
        Ok((head, Some(end), ran)) => Some((url, head, end, ran)),
        _ => None,
    });
    let mut unsaved = BTreeSet::new();
    for (url, head, end, ran) in open.chain(last.iter().map(|(url, (head, end, ran))| (url, head, end, ran))) {
        let (how, ran) = match end {
            End::Passed => (crate::waits::CiEnd::Passed, ran),
            End::Blocked => (crate::waits::CiEnd::Blocked, ran),
            End::Failed(ran) => (crate::waits::CiEnd::Failed, ran),
        };
        let mark = serde_json::to_string(&(head, how, ran))?;
        if kept.get(url).is_some_and(|m| same_end(m, &mark)) {
            continue;
        }
        // 書けなければ、次の回に書き直す
        if save(core, Event::CiEnded { url: url.clone(), end: how, mark: mark.clone() }).await {
            kept.insert(url.clone(), mark);
        } else {
            unsaved.insert(url.clone());
        }
    }
    last.retain(|url, _| unsaved.contains(url));
    Ok(())
}

async fn watch_prs(core: Arc<Core>, every: Duration, prs: Arc<Mutex<Prs>>) {
    let (mut ends, mut last, mut failed) = (Ends::new(), Last::new(), HashMap::new());
    let dir = core.data_dir.clone();
    // 読めなければ、もう1度書くことがあるだけ
    let kept = tokio::task::spawn_blocking(move || crate::waits::last_ends(&dir)).await;
    let mut kept = kept.map_err(Into::into).flatten().unwrap_or_default();
    // 読めなければ、知らせていないとみなす(知らせ損ねるより、もう1度知らせるほうがよい)
    let mut told: HashMap<String, String> =
        std::fs::read(told_file(&core)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    while !core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        if let Err(e) = look_prs(&core, every * 3, &prs, &mut ends, &mut last).await {
            eprintln!("garenne: 開いている PR を見られない: {e:#}");
        }
        let stuck = prs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, p)| matches!(p.2, Pr::Stuck | Pr::Behind))
            .map(|(u, _)| u.clone())
            .collect();
        let was = std::mem::replace(&mut *core.stuck_prs.lock().unwrap_or_else(|e| e.into_inner()), stuck);
        // 看板の「マージ待ち」が変わる
        if was != *core.stuck_prs.lock().unwrap_or_else(|e| e.into_inner()) {
            core.touch();
        }
        if let Err(e) = keep_ends(&core, &ends, &mut last, &mut kept).await {
            eprintln!("garenne: CI が終わったことを記録できない: {e:#}");
        }
        if let Err(e) = tell_ends(&core, &ends, &mut told).await {
            eprintln!("garenne: CI が終わったことを、タスクリードに知らせられない: {e:#}");
        }
        if let Err(e) = take_in_lower(&core, &ends, &mut told, &mut failed).await {
            eprintln!("garenne: 積んだ PR を見られない: {e:#}");
        }
        tokio::time::sleep(every).await;
    }
}

/// セッションの手の様子
#[derive(PartialEq)]
enum Hand {
    /// 動かしている(分からないときも)
    Busy,
    /// 止めている(終わったものも)
    Idle,
    /// 人の許しか答えを待って止まっている
    Blocked,
}

async fn hand(core: &Arc<Core>, id: &str) -> Hand {
    let s = id.to_string();
    let rec = match with_sessions(core, move |t, _| Ok(t.get(&s).cloned())).await {
        Ok(Some(rec)) => rec,
        Ok(None) => return Hand::Idle,
        Err(_) => return Hand::Busy,
    };
    if rec.stopped || matches!(agent_running(core, &rec).await, Ok(false)) {
        return Hand::Idle;
    }
    // 許しを待っているあいだに届いた知らせは読めないので、読んでいないものがあっても止まっている
    if agent_state(&rec).await.as_deref() == Some("blocked") {
        return Hand::Blocked;
    }
    // 裏の副エージェントが動いているなら、仕事は進んでいる
    if !core.subagents.lock().unwrap_or_else(|e| e.into_inner()).of(id).is_empty() {
        return Hand::Busy;
    }
    if session_busy(core, id).await { Hand::Busy } else { Hand::Idle }
}

async fn look(core: &Arc<Core>, prs: &Prs, kept: &mut Kept) -> Result<()> {
    let tasks = open_tasks(core).await?;
    let asks = asks(core).await?.0;
    // 余った枠で始めるものは、渡せる相手が限られるので入れない
    let ready = with_tickets(core, |t| {
        Ok(t.ready().iter().filter(|t| t.spare.is_none()).map(|t| t.repo.clone()).collect::<Vec<_>>())
    })
    .await?;
    let (queued, running) = with_queue(core, |q| q.tasks()).await?;
    for t in &tasks {
        let queue = (queued.contains(&t.id), running.contains(&t.id));
        let on = waiting(core, t, &tasks, prs, &asks, queue).await.unwrap_or_default();
        let next = match ready.contains(&t.repo) {
            _ if on.is_empty() || ready.is_empty() => None,
            true => Some(Next::Here),
            false => Some(Next::Elsewhere),
        };
        keep(core, kept, &t.id, on, next).await;
    }
    let gone: Vec<String> = kept.keys().filter(|id| !tasks.iter().any(|t| &t.id == *id)).cloned().collect();
    for id in gone {
        keep(core, kept, &id, BTreeSet::new(), None).await;
        kept.retain(|k, (_, on, _)| k != &id || !on.is_empty());
    }
    Ok(())
}

/// タスク `t` が待っているもの。だれかが手を動かしているか、リードがいないか、何を待っているか分からなければ None。
/// `queue` は、頼んだ重い処理が、列で待っているか・動いているか
async fn waiting(
    core: &Arc<Core>,
    t: &TaskRec,
    tasks: &[crate::task::TaskRec],
    prs: &Prs,
    asks: &[crate::ask::Ask],
    queue: (bool, bool),
) -> Option<BTreeSet<On>> {
    let lead = contact_lead(core, t).await?;
    let mut blocked = false;
    for s in &t.sessions {
        match hand(core, s).await {
            Hand::Busy => return None,
            Hand::Blocked => blocked = true,
            Hand::Idle => {}
        }
    }
    let mut on = BTreeSet::new();
    let open: Vec<_> = t.prs.iter().filter(|p| p.state == PrState::Open).filter_map(|p| p.url.as_ref()).collect();
    // 長く聞けていないものは、分からないとみなす
    let fresh = |at: &tokio::time::Instant| at.elapsed() < Duration::from_millis(2 * LONGEST_MS);
    let seen: Vec<Pr> =
        open.iter().filter_map(|u| prs.get(*u)).filter(|(at, ..)| fresh(at)).map(|(.., p)| *p).collect();
    let has = |p| seen.contains(&p);
    on.extend(queue.0.then_some(On::Queue));
    on.extend(queue.1.then_some(On::Check));
    on.extend(has(Pr::Ci).then_some(On::Ci));
    on.extend((has(Pr::Ready) || has(Pr::Checking)).then_some(On::Merge));
    match flow_wait(t) {
        // 段は、順番を待っているあいだも、動いていることになっている
        Some(On::Check) if queue.0 => {}
        // 関門は、CI のほかのもの(承認など)も待つ。PR の様子が分かっていれば、そちらを使う
        Some(On::Ci) if seen.iter().any(|p| *p != Pr::Over) => {}
        w => on.extend(w),
    }
    // タスクを2つ持つリードの質問を、もう一方の開いているタスクの待ちにしない(もう終わったタスクのことなら、こちらの待ち)
    let mine = |a: &crate::ask::Ask| match &a.task {
        Some(id) if *id == t.id => true,
        Some(id) if tasks.iter().any(|o| o.id == *id) => false,
        _ => a.from.as_ref().is_some_and(|f| t.sessions.contains(f)),
    };
    if blocked || has(Pr::Blocked) || asks.iter().any(|a| mine(a) && a.for_human()) {
        on.insert(On::Human);
    }
    on.extend(waits_for_answer(core, t, &lead).await.then_some(On::Desk));
    if on.is_empty() {
        // 様子の分からない PR があれば、待つものが無いとは言えない
        if seen.len() < open.len() || has(Pr::Over) {
            return None;
        }
        on.insert(On::Nothing);
    }
    Some(on)
}

/// ワークフローの段を待っているか
fn flow_wait(t: &TaskRec) -> Option<On> {
    let f = t.flow.as_ref().filter(|f| f.active())?;
    match &f.status {
        FlowStatus::Ready | FlowStatus::Running { .. } if f.gating() => Some(On::Ci),
        // エージェントの段は、リードか、任せた相手の番
        FlowStatus::Running { .. } if !f.agent_step() => Some(On::Check),
        _ => None,
    }
}

/// 開いている PR の様子を聞く。聞いてから `keep` までのものは聞き直さず、聞けなかったものは、前の様子のままにする
async fn look_prs(core: &Arc<Core>, keep: Duration, prs: &Mutex<Prs>, ends: &mut Ends, last: &mut Last) -> Result<()> {
    let lock = || prs.lock().unwrap_or_else(|e| e.into_inner());
    // タスク・worktree・予定の番号・URL・ワークフローが下書きで進めているなら、いま GitHub を見る段か
    let mut open: Vec<(String, PathBuf, u32, String, Option<bool>)> = Vec::new();
    // 前に開いているのを見たものは、ほかの見張りが先にマージに気付いていても(タスクが終わっていても)、CI の終わりを見るために、
    // もう1度だけ見る
    let tracked: BTreeSet<String> = ends.iter().filter(|(_, e)| e.is_ok()).map(|(u, _)| u.clone()).collect();
    let watched = move |t: &TaskRec, p: &crate::task::PlannedPr| {
        !t.closed && p.state == PrState::Open || p.url.as_ref().is_some_and(|u| tracked.contains(u))
    };
    let w = watched.clone();
    let some = move |t: &&TaskRec| t.prs.iter().any(|p| w(t, p));
    for t in with_tasks(core, move |t| Ok(t.all().filter(some).cloned().collect::<Vec<_>>())).await? {
        let flow = t.flow.as_ref().filter(|f| f.drafting());
        for p in t.prs.iter().filter(|p| watched(&t, p)) {
            let drafting = flow.filter(|f| f.pr == p.url).map(crate::flow::Flow::gating);
            open.extend(p.url.clone().map(|u| (t.id.clone(), PathBuf::from(&t.worktree), p.n, u, drafting)));
        }
    }
    lock().retain(|u, _| open.iter().any(|(.., url, _)| url == u));
    ends.retain(|u, _| open.iter().any(|(.., url, _)| url == u));
    for (task, dir, n, url, drafting) in open {
        if lock().get(&url).is_some_and(|(at, ..)| at.elapsed() < keep) {
            continue;
        }
        let u = url.clone();
        let seen = tokio::task::spawn_blocking(move || crate::github::see(&dir, &crate::github::origin(&dir)?, &u));
        // 聞けないわけは、PR の見張りが残す
        let Ok(Ok(seen)) = seen.await else { continue };
        let passed = crate::gate::ci_passed(&seen);
        let state = match (passed, seen.merge_state.as_str()) {
            _ if seen.state != PrState::Open => Pr::Over,
            (Some(false), _) => Pr::Stuck,
            (_, "DIRTY" | "BEHIND") => Pr::Behind,
            _ if seen.mergeable == "CONFLICTING" => Pr::Behind,
            // ワークフローが、下書きのまま CI を待っている。通ったあとの、実機チェックや質問の答えを待つあいだは入れない
            _ if seen.draft && drafting.is_some_and(|waits| waits || passed.is_none()) => Pr::Ci,
            _ if seen.draft => Pr::Stuck,
            (None, _) => Pr::Ci,
            (Some(true), "CLEAN" | "HAS_HOOKS" | "UNSTABLE") => Pr::Ready,
            // まだ付いていない必須の検査があるか、承認が足りない
            _ if seen.running > 0 => Pr::Ci,
            (Some(true), "BLOCKED") => Pr::Blocked,
            _ => Pr::Checking,
        };
        if seen.state != PrState::Open
            && let Some(end) = End::over(&seen)
        {
            last.insert(url.clone(), (seen.head.clone(), end, crate::gate::ran(&seen)));
        }
        let end = match seen.state {
            PrState::Open => Ok((seen.head.clone(), End::of(&seen, drafting.is_some()), crate::gate::ran(&seen))),
            over => Err(over),
        };
        ends.insert(url.clone(), end);
        // 調べ直しているだけなら、同じ commit の、GitHub が決めた前の様子がまだ当てはまる
        let before = lock().get(&url).filter(|(_, head, _)| *head == seen.head).map(|(.., was)| *was);
        let checking = matches!(state, Pr::Checking | Pr::Ci) && passed == Some(true) && seen.merge_state == "UNKNOWN";
        let state = before.filter(|b| checking && matches!(b, Pr::Ready | Pr::Blocked | Pr::Behind)).unwrap_or(state);
        let known = before == Some(state);
        let ev = Event::Ready { task, n, head: seen.head.clone() };
        // 書けなければ、次に見たときに書き直す
        if state == Pr::Ready && !known && !save(core, ev).await {
            continue;
        }
        // 調べている途中のものは、次の回に聞き直す
        let now = tokio::time::Instant::now();
        let at = if checking { now.checked_sub(keep).unwrap_or(now) } else { now };
        lock().insert(url, (at, seen.head, state));
    }
    Ok(())
}

/// 上(窓口か、親のタスクのリード)に聞いて、まだ何も返ってきていないか。聞いた相手か人から知らせが届いたら、返ってきたと
/// みなす
async fn waits_for_answer(core: &Arc<Core>, t: &TaskRec, lead: &str) -> bool {
    let mut asked: BTreeSet<String> = up_from(core, lead, Some(t.clone())).await.into_iter().collect();
    asked.extend(holder_of(core, crate::session::Role::Desk).await);
    let (c, lead) = (core.clone(), lead.to_string());
    let look = move || -> Result<bool> {
        let mut s = c.lock();
        let back = s.recent(&lead, 200, usize::MAX)?;
        for to in asked {
            let all = s.recent(&to, 200, usize::MAX)?;
            let q = all.iter().find(|(n, _)| n.from == lead && n.kind == crate::proto::Kind::Question);
            let at = q.map(|(n, _)| n.at_ms).filter(|at| now().saturating_sub(*at) < DESK_MS);
            let came = |at: u64| back.iter().any(|(n, _)| (n.from == to || n.from == "human") && n.at_ms >= at);
            if at.is_some_and(|at| !came(at)) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    matches!(tokio::task::spawn_blocking(look).await, Ok(Ok(true)))
}

/// 変わったか、続いていて間が空いたら書く
async fn keep(core: &Arc<Core>, kept: &mut Kept, id: &str, on: BTreeSet<On>, next: Option<Next>) {
    let now = now();
    let same = match kept.get(id) {
        Some((at, was, had)) => (was, had) == (&on, &next) && (on.is_empty() || now.saturating_sub(*at) < KEEP_MS),
        None => on.is_empty(),
    };
    // 書けなければ、次に見たときに書き直す
    if !same && save(core, Event::Waiting { task: id.into(), on: on.clone(), next }).await {
        kept.insert(id.into(), (now, on, next));
    }
}

async fn save(core: &Arc<Core>, ev: Event) -> bool {
    let dir = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || crate::waits::record(&dir, now(), ev)).await;
    done.map_err(Into::into)
        .flatten()
        .inspect_err(|e| eprintln!("garenne: タスクリードの待ちを記録できない: {e:#}"))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rerun_that_passes_again_is_a_new_end() {
        use crate::waits::CiEnd::*;
        let mark = |head: &str, end, ran: &[(&str, &str)]| {
            let ran: Vec<_> = ran.iter().map(|(n, at)| (n.to_string(), Some(at.to_string()))).collect();
            serde_json::to_string(&(head, end, ran)).unwrap()
        };
        let first = mark("a", Passed, &[("linux", "1")]);
        assert!(same_end(&first, &first));
        // 流し直して通った・下書きを外して検査が増えた・別の commit は、別の終わり
        assert!(!same_end(&first, &mark("a", Passed, &[("linux", "2")])));
        assert!(!same_end(&first, &mark("a", Passed, &[("linux", "1"), ("mac", "2")])));
        assert!(!same_end(&first, &mark("b", Passed, &[("linux", "1")])));
        // 承認が付いただけなら、同じ終わり
        assert!(same_end(&mark("a", Blocked, &[("linux", "1")]), &first));
        // 落ちたものは、残りの検査が付いただけなら同じ
        let bad = mark("a", Failed, &[("linux", "1")]);
        assert!(same_end(&bad, &mark("a", Failed, &[("linux", "1"), ("mac", "2")])));
        assert!(!same_end(&bad, &mark("a", Failed, &[("linux", "3")])));
    }

    /// 下書きの CI が通ったことは、人やリードが手で進めている PR なら知らせ、ワークフローが続きを進めるものなら知らせない
    #[test]
    fn a_passed_draft_is_told_unless_the_workflow_goes_on() {
        let check = |ok| crate::github::Check {
            name: "linux".into(),
            required: true,
            ok: Some(ok),
            skipped: false,
            cancelled: false,
            started: None,
        };
        let seen = |draft, ok| crate::github::Seen {
            state: PrState::Open,
            head: "h".into(),
            base: "main".into(),
            draft,
            mergeable: "MERGEABLE".into(),
            merge_state: if draft { "DRAFT" } else { "CLEAN" }.into(),
            checks: vec![check(ok)],
            queue: false,
            running: 0,
        };
        assert!(matches!(End::of(&seen(true, true), false), Some(End::Passed)));
        assert!(End::of(&seen(true, true), true).is_none());
        assert!(matches!(End::of(&seen(false, true), true), Some(End::Passed)));
        assert!(matches!(End::of(&seen(true, false), true), Some(End::Failed(_))));
    }

    /// 知らせかけて落ちたあと、同じことなら同じ回の印を使い、開き直されていれば使わない
    #[test]
    fn a_begun_notice_is_taken_up_only_for_the_same_thing() {
        let ng = |names: &[&str]| {
            let ran: crate::gate::Ran = names.iter().map(|n| (n.to_string(), Some("1".into()))).collect();
            format!("h ng {}", serde_json::to_string(&ran).unwrap())
        };
        let mut told = HashMap::from([(format!("{TELLING}u"), format!("7 {}\n文", ng(&["a"])))]);
        // 検査が足されていても、同じ回
        assert_eq!(begun(&told, "u", &ng(&["a", "b"]), "文"), Some("7"));
        assert_eq!(begun(&told, "u", &ng(&["b"]), "文"), None);
        assert_eq!(begun(&told, "u", "h ok", "文"), None);
        // 開いているのを見ても、CI の知らせかけは残す
        reopened(&mut told, "u");
        assert!(begun(&told, "u", &ng(&["a"]), "文").is_some());

        told.insert(format!("{TELLING}u"), "8 closed\n文".into());
        assert_eq!(begun(&told, "u", "closed", "文"), Some("8"));
        reopened(&mut told, "u");
        assert_eq!(begun(&told, "u", "closed", "文"), None);
    }
}
