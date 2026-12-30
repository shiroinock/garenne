//! PR を出す段と、関門の段(通すかどうかの決まりは `crate::gate`)。

use super::*;
use crate::flow::{Consent, FlowEvent, Next, RunResult};
use crate::gate::{Verdict, Waited};
use crate::github::{self, Listed, Seen, Slug};
use crate::review::Change;
use crate::review::Since;
use crate::task::{PrState, TaskRec};
use crate::worktree::{Repo, git};

fn ms(name: &str, default: u64) -> Duration {
    Duration::from_millis(std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default))
}

/// 関門が GitHub に聞く間
pub(super) fn gate_poll() -> Duration {
    ms("GARENNE_GATE_POLL_MS", 30_000)
}

/// push が PR に映るのと、CI が付くのを待つ長さ
pub(super) fn gate_grace() -> Duration {
    ms("GARENNE_GATE_GRACE_MS", 180_000)
}

/// 続けてこの回数だけ GitHub に聞けなければ、待たずに人かリードに聞く
pub(super) const MAX_ERRORS: u32 = 10;

pub(super) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

/// 今のブランチの PR を出すのに要るもの
struct Place {
    at: Slug,
    branch: String,
    /// 既定ブランチ
    base: String,
}

fn place(t: &TaskRec) -> Result<Place> {
    let dir = Path::new(&t.worktree);
    let at = github::origin_as(dir, t.origin.as_deref())?;
    let branch = git(dir, &["branch", "--show-current"])?;
    let base = Repo::find(dir)?.default_tip(false)?.branch;
    if branch.is_empty() {
        bail!("どのブランチにもいない");
    }
    if branch == base {
        bail!("既定ブランチ {base} にいるので、PR を出せない。作業のブランチに切り替える");
    }
    Ok(Place { at, branch, base })
}

/// 開いている PR。無ければ、`head` のままマージされたもの
fn current(prs: Vec<Listed>, head: &str) -> Result<Option<Listed>> {
    let mut open: Vec<Listed> = prs.iter().filter(|p| p.state == "OPEN").cloned().collect();
    if open.len() > 1 {
        let urls: Vec<&str> = open.iter().map(|p| p.url.as_str()).collect();
        bail!("このブランチの開いた PR が、2つ以上ある({})", urls.join("、"));
    }
    Ok(open.pop().or_else(|| prs.into_iter().find(|p| p.state == "MERGED" && p.head_ref_oid == head)))
}

/// PR を出した結果
enum Opened {
    Done {
        url: String,
        merged: bool,
        note: String,
        /// PR を作るのに、題と本文を使った予定
        plan: Option<u32>,
        /// 出したブランチ
        branch: String,
    },
    /// リポジトリに push してよいかを聞く(リポジトリと、わけ)
    Ask(String, String),
    /// あいだにやめられた
    Stopped,
}

/// PR `p` を進められないわけ:下の PR が残っている。記録は何分か古いことがあるので、開いているとあるものは GitHub に聞き直す
fn stacked(t: &TaskRec, p: Option<&crate::task::PlannedPr>) -> Result<Option<String>> {
    let Some(p) = p.filter(|p| t.stack_blocker(p).is_some()) else { return Ok(None) };
    let mut now = t.clone();
    for low in t.lowers(p).into_iter().filter(|q| q.state == PrState::Open) {
        let Some(url) = &low.url else { continue };
        let state = crate::worktree::gh_pr(Path::new(&t.worktree), url)?.state;
        now.prs.iter_mut().filter(|q| q.n == low.n).for_each(|q| q.state = state);
        if state != PrState::Merged {
            break;
        }
    }
    Ok(now.stack_blocker(p))
}

/// push して、PR が無ければ作る。どこで落ちても、流し直せば続きからになる
fn open_pr(t: &TaskRec, head: &str, going: &dyn Fn() -> bool) -> Result<Opened> {
    let dir = Path::new(&t.worktree);
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let Place { at, branch, base } = place(t)?;
    let have = current(github::prs_of(dir, &at, &branch)?, head)?;
    if let Some(p) = have.as_ref().filter(|p| p.state == "MERGED") {
        return Ok(Opened::Done {
            url: p.url.clone(),
            merged: true,
            note: "もうマージされていた".into(),
            plan: None,
            branch,
        });
    }
    if let Some(p) = have.as_ref().filter(|p| p.base_ref_name != base) {
        bail!("PR {} の向き先が、既定ブランチ {base} でない", p.url);
    }
    // 既定ブランチ向きに出すので、下の PR が残っていると、その変更まで一緒にマージされる
    let mine = match &have {
        // まだ結び付けていないものは、このあと次の予定に結び付く
        Some(h) => t.prs.iter().find(|p| p.url.as_ref() == Some(&h.url)).or_else(|| t.next_pr()),
        None => t.next_pr(),
    };
    if let Some(why) = stacked(t, mine)? {
        bail!("{why}");
    }
    // 題と本文は、リードが書いたものだけを使う。push する前に、そろっているかを見る
    let text = match &have {
        Some(_) => None,
        None => {
            let plan = t.next_pr();
            let plan = plan.with_context(|| {
                let left = t.prs.iter().filter(|p| p.state == PrState::NotCreated);
                let left: Vec<_> = left.map(|p| format!("{}「{}」", p.n, p.title)).collect();
                match left.is_empty() {
                    true => format!("出す予定の PR が無い。`garenne task pr plan <題> --body-file <本文> --task {} --last`(チケットの PR の続きがあるなら `--more`)で足す", t.id),
                    false => format!(
                        "このワークフローのチケットの、出す予定の PR が無い(残っているのは、ほかのチケットのもの: {})。チケットを指し間違えていないかを見る。無ければ `garenne task pr plan <題> --body-file <本文> --ticket <ID> --task {} --last`(続きがあるなら `--more`)で足す",
                        left.join("・"),
                        t.id
                    ),
                }
            })?;
            let body = plan.body.clone().with_context(|| {
                format!(
                    "PR {} の本文が無い。`garenne task pr write {} --body-file <本文> --task {}` で書く",
                    plan.n, plan.n, t.id
                )
            })?;
            Some((plan.n, plan.title.clone(), body))
        }
    };
    if !f.consented(Consent::Push, &at.to_string()) {
        let me = github::login(dir, &at)?;
        if !me.eq_ignore_ascii_case(&at.owner) {
            return Ok(Opened::Ask(at.to_string(), format!("{at} の持ち主は、gh のログイン({me})と違う")));
        }
    }
    if !going() {
        return Ok(Opened::Stopped);
    }
    let drafts = crate::workflow::parse(&f.def)?.drafts();
    // 直して出し直すときは、下書きに戻してから push する(直すたびに、全部の検査が流れないように)。自分で出した PR だけ
    if let Some(p) = have.as_ref().filter(|p| drafts && !p.is_draft && f.pr.as_ref() == Some(&p.url)) {
        github::origin_as(dir, t.origin.as_deref())?;
        // 下書きを使えないリポジトリでは、ふつうの PR のまま出し直す
        github::set_draft(dir, &at, &p.url, true).or_else(|e| if github::no_drafts(&e) { Ok(()) } else { Err(e) })?;
        // 戻しているあいだに、やめられたかもしれない
        if !going() {
            return Ok(Opened::Stopped);
        }
    }
    // GitHub に聞いているあいだに、変わったかもしれない
    github::origin_as(dir, t.origin.as_deref())?;
    github::push(dir, head, &branch)?;
    let Some((n, title, body)) = text else {
        let url = have.map(|p| p.url).unwrap_or_default();
        return Ok(Opened::Done {
            note: format!("もうある PR に push した: {url}"),
            url,
            merged: false,
            plan: None,
            branch,
        });
    };
    if !going() {
        return Ok(Opened::Stopped);
    }
    let made = github::create(dir, &at, &branch, &base, &title, crate::private_file(&body)?.path(), drafts);
    let url = made?;
    Ok(Opened::Done { note: format!("PR を作った: {url}"), url, merged: false, plan: Some(n), branch })
}

pub(super) async fn open_pr_step(s: &StepCtx<'_>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let (core, t, h) = (s.core.clone(), s.t.clone(), head.clone());
    let going = move |c: &Arc<Core>, id: &str| running(c.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(id), n);
    let got = blocking(move || open_pr(&t, &h, &|| going(&core, &t.id))).await;
    let (url, branch, merged, note, plan) = match got {
        Ok(Opened::Done { url, branch, merged, note, plan }) => (url, branch, merged, note, plan),
        Ok(Opened::Ask(at, why)) => return s.need(n, Consent::Push, at, why).await,
        Ok(Opened::Stopped) => return Ok(true),
        Err(e) => return s.void(n, "で、PR を出せなかった", format!("{e:#}"), None, None).await,
    };
    let wf = crate::workflow::parse(&s.f.def)?;
    let id = s.t.id.clone();
    let state = if merged { PrState::Merged } else { PrState::Open };
    // 予定を足すことがあるので、マージを見てチケットを済みにするのと重ねない
    let _one = s.core.giving.lock().await;
    with_tasks(s.core, move |t| {
        t.raised_on(&id, &branch, &url)?;
        link(t, &id, &url, state, Some(head), plan)?;
        t.flow(&id, |t| Ok(running(Some(t), n).then_some(FlowEvent::Opened { url })))?;
        t.flow(&id, |t| {
            Ok(t.flow
                .as_ref()
                .filter(|_| running(Some(t), n))
                .map(|f| FlowEvent::ended(n, RunResult::Passed, note, f.after(&wf, true))))
        })
    })
    .await
    .map(|_| true)
}

/// 関門を1回見た結果
pub(super) struct Looked {
    pub url: String,
    /// 見た PR の head と、向き先
    pub head: Option<String>,
    pub base: String,
    /// 作業フォルダのブランチ
    pub branch: String,
    /// マージの順番待ち(merge queue)を使う
    pub queue: bool,
    /// 最後に読んだ PR の様子(PR が無ければ無し)
    pub seen: Option<Seen>,
    pub verdict: Verdict,
}

/// 関門を1回見る
pub(super) fn look(t: &TaskRec, require: &[String], head: &str, waited: Waited) -> Result<Looked> {
    look_at(t, Some(require), head, waited)
}

/// `require` が無ければ、下書きの PR に付いた CI だけを見る
fn look_at(t: &TaskRec, require: Option<&[String]>, head: &str, waited: Waited) -> Result<Looked> {
    let dir = Path::new(&t.worktree);
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let Place { at, branch, base } = place(t)?;
    // このワークフローで出した PR(どの head で手でマージされていても、それと分かる)。閉じたか、出していなければ、
    // ブランチから探す
    let ours: Option<(String, Seen)> = match &f.pr {
        Some(url) => Some((url.clone(), github::see(dir, &at, url)?)).filter(|(_, s)| s.state != PrState::Closed),
        None => None,
    };
    let (url, seen) = match ours {
        Some(x) => x,
        None => match current(github::prs_of(dir, &at, &branch)?, head)? {
            Some(p) => (p.url.clone(), github::see(dir, &at, &p.url)?),
            None => {
                let verdict = Verdict::Stuck(format!("ブランチ {branch} の PR が無い"));
                return Ok(Looked { url: String::new(), head: None, base, branch, queue: false, seen: None, verdict });
            }
        },
    };
    let judge = |seen: &Seen| match require {
        Some(r) => crate::gate::judge(f, r, seen, &base, head, waited),
        None => crate::gate::draft_ci(f, seen, &base, head, waited),
    };
    let mut last = seen;
    let mut verdict = judge(&last);
    if verdict == Verdict::Pass && require.is_none() {
        let user = crate::policy::user_file();
        let Change { effects, .. } = crate::review::change(dir, head, Since::Main, user.as_deref())?;
        let on_ci = crate::review::each(&effects, |e| &e.ci);
        verdict = match crate::gate::dropped(f, &on_ci, head) {
            Some(why) => Verdict::Moved(why),
            None => crate::gate::draft_on_ci(&on_ci, &last, waited),
        };
    }
    if matches!(verdict, Verdict::Pass | Verdict::Ask(Consent::NoCi, _))
        && let Some(require) = require
    {
        let (got, on_ci) = policy(t, require, head)?;
        // 人に聞く前に、GitHub で見るとした検査も通っていること。CI が1つも無くても、進めてよいかを聞く前に見る(よいと
        // 答えても、進めないので)
        verdict = match (crate::gate::on_ci(&on_ci, &last, waited), verdict) {
            (Verdict::Pass, Verdict::Pass) => got,
            (Verdict::Pass, _) if matches!(got, Verdict::Moved(_)) => got,
            (Verdict::Pass, ask) => ask,
            (v, _) => v,
        };
        if verdict == Verdict::Pass {
            // 方針を読むあいだに、head が進んだかもしれない
            last = github::see(dir, &at, &url)?;
            verdict = judge(&last);
            if verdict == Verdict::Pass {
                verdict = crate::gate::on_ci(&on_ci, &last, waited);
            }
        }
    }
    // GitHub がマージを止めているわけが、方針の検査が付かない・落ちたことなら、待ち続けずにそう言う
    if let Some(require) = require
        && matches!(verdict, Verdict::Wait(_))
        && last.merge_state == "BLOCKED"
        && waited.ci
        && last.running == 0
    {
        // 方針が変わってやり直すなら、名前は見ない
        verdict = match policy(t, require, head)? {
            (moved @ Verdict::Moved(_), _) => moved,
            (_, on_ci) => match crate::gate::on_ci(&on_ci, &last, waited) {
                v @ (Verdict::Stuck(_) | Verdict::Fail(_)) => v,
                _ => verdict,
            },
        };
    }
    // PR がもうあって `open-pr` を通らないワークフローでも、下の変更まで一緒にマージしない
    if matches!(verdict, Verdict::Pass | Verdict::Ask(..)) {
        let mine = t.prs.iter().find(|p| p.url.as_ref() == Some(&url)).or_else(|| t.next_pr());
        if let Some(why) = stacked(t, mine)? {
            verdict = Verdict::Stuck(why);
        }
    }
    Ok(Looked { url, head: Some(last.head.clone()), base, branch, queue: last.queue, seen: Some(last), verdict })
}

/// 取り直した既定ブランチの先端の方針で、流したものが足りているかと、人の承認が要るかを見る。GitHub で見る検査の名前も返す
fn policy(t: &TaskRec, require: &[String], head: &str) -> Result<(Verdict, Vec<String>)> {
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let user = crate::policy::user_file();
    let change = |start| crate::review::change(Path::new(&t.worktree), head, start, user.as_deref());
    // 別のブランチから始めたタスクでも、そのブランチの分まで PR に入るので、その全部を見る
    let Change { effects, .. } = change(Since::Main)?;
    let on_ci = crate::review::each(&effects, |e| &e.ci);
    if let Some(why) = crate::gate::dropped(f, &on_ci, head) {
        return Ok((Verdict::Moved(why), Vec::new()));
    }
    if let Some(why) = crate::gate::lacking(f, require, &effects, &change(Since::Start(&t.start))?.effects) {
        return Ok((Verdict::Moved(why), on_ci));
    }
    let asked: Vec<String> = effects
        .iter()
        .filter_map(|e| {
            e.approval.as_ref().filter(|a| a.value == crate::policy::Approval::User).map(|_| github::one_line(&e.path))
        })
        .collect();
    if !asked.is_empty() && !f.consented(Consent::Policy, head) {
        let why = format!("方針が人の承認を求めるファイル:\n- {}", asked.join("\n- "));
        return Ok((Verdict::Ask(Consent::Policy, why), on_ci));
    }
    Ok((Verdict::Pass, on_ci))
}

/// GitHub に聞けなかったときの、待っているもの
pub(super) fn asking_again(e: &anyhow::Error) -> String {
    format!("GitHub に聞けるようになるの({})", github::one_line(&format!("{e:#}")))
}

/// 待つものが変わったときだけ、記録に書く
pub(super) async fn waiting(s: &StepCtx<'_>, n: u32, on: String) -> Result<()> {
    let id = s.t.id.clone();
    with_tasks(s.core, move |t| {
        t.flow(&id, |t| {
            let run = t.flow.as_ref().filter(|_| running(Some(t), n)).and_then(|f| f.runs.last());
            let new = run.is_some_and(|r| r.waits.last().is_none_or(|w| w.on != on));
            Ok(new.then_some(FlowEvent::Waiting { n, on }))
        })
    })
    .await
    .map(drop)
}

/// 通す以外に決まったことを当てる。まだ待つなら、待つものを返す
pub(super) async fn settle(s: &StepCtx<'_>, n: u32, head: &str, l: Looked) -> Result<Option<String>> {
    let wf = crate::workflow::parse(&s.f.def)?;
    match l.verdict {
        Verdict::Wait(on) => return Ok(Some(on)),
        Verdict::Pass => return Ok(Some("もう一度確かめるの".into())),
        Verdict::Merged => merged(s, n, &l.url, l.head, "もうマージされていた").await?,
        Verdict::Fail(why) => {
            s.end(n, move |f| FlowEvent::ended(n, RunResult::Failed, why, f.after(&wf, false))).await?
        }
        Verdict::Moved(why) => {
            s.end(n, move |f| {
                let next = match f.back(&wf) {
                    Some(step) => Next::Step { step },
                    None => Next::Ask { reason: why.clone(), limit: false },
                };
                FlowEvent::ended(n, RunResult::Void, why, next)
            })
            .await?
        }
        Verdict::Ask(what, why) => s.need(n, what, head.into(), why).await?,
        Verdict::Stuck(why) => s.void(n, "を通れない", why, None, None).await?,
    };
    Ok(None)
}

/// 見つけた PR を、タスクに結び付けて記録する
async fn found(s: &StepCtx<'_>, n: u32, l: &Looked) -> Result<()> {
    // 知らない PR は、ブランチから引いたもの(`look`)なので、そのブランチで上がったわけは、この PR のもの
    let (id, url, head, branch) = (s.t.id.clone(), l.url.clone(), l.head.clone(), l.branch.clone());
    let state = if l.verdict == Verdict::Merged { PrState::Merged } else { PrState::Open };
    let _one = s.core.giving.lock().await;
    with_tasks(s.core, move |t| {
        t.raised_on(&id, &branch, &url)?;
        link(t, &id, &url, state, head, None)?;
        t.flow(&id, |t| Ok(running(Some(t), n).then_some(FlowEvent::Opened { url })))
    })
    .await
    .map(drop)
}

/// PR を、出す予定に結び付ける(もう結び付けてあれば、そのまま。予定が無ければ足す)。`made` は、題と本文を使った予定
/// (作っているあいだに足された予定に、取り違えて付けないように)
fn link(
    t: &mut crate::task::Tasks,
    id: &str,
    url: &str,
    state: PrState,
    head: Option<String>,
    made: Option<u32>,
) -> Result<()> {
    let rec = t.get(id).context("タスクが無い")?;
    if rec.closed || rec.prs.iter().any(|p| p.url.as_deref() == Some(url)) {
        return Ok(());
    }
    let made = made.filter(|n| rec.prs.iter().any(|p| p.n == *n && p.state == PrState::NotCreated));
    let plan = match made.or_else(|| rec.next_pr().map(|p| p.n)) {
        Some(n) => n,
        None => {
            let (title, ticket) = (rec.title.clone(), rec.flow.as_ref().and_then(|f| f.ticket.clone()));
            // ワークフローが出す PR は1本。続きがあれば、リードが予定に足す(足せば、済んだチケットも担当ありに戻る)
            let of = crate::task::For { more: ticket.is_some().then_some(false), ticket, also: Vec::new() };
            t.plan_for(id, &title, None, of)?.prs.last().context("足した予定が無い")?.n
        }
    };
    t.link(id, plan, url, state, head).map(drop)
}

/// PR の下書きを外す。どこで落ちても、流し直せば続きからになる
pub(super) async fn ready_step(s: &StepCtx<'_>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let (core, t, h) = (s.core.clone(), s.t.clone(), head.clone());
    let got = blocking(move || {
        let mut lifted = false;
        let mut l = look_at(&t, None, &h, Waited { push: true, ci: true })?;
        // 外したことを書く前に本体が落ちた、など。もう外れていれば、流れている CI は関門が待つ
        if matches!(l.verdict, Verdict::Wait(_)) && l.seen.as_ref().is_some_and(|x| x.head == h && !x.draft) {
            l.verdict = Verdict::Pass;
        }
        if l.verdict == Verdict::Pass {
            let dir = Path::new(&t.worktree);
            let at = place(&t)?.at;
            let now = github::see(dir, &at, &l.url)?;
            if now.head != h {
                bail!("見ているあいだに、PR の head が {} に替わった", now.head);
            }
            // GitHub に聞いているあいだに、やめられたかもしれない
            let going = running(core.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(&t.id), n);
            if now.draft && going {
                github::set_draft(dir, &at, &l.url, false)?;
                lifted = true;
            }
        }
        Ok((l, lifted))
    });
    let (l, lifted) = match got.await {
        Ok(got) => got,
        Err(e) => return s.void(n, "で、PR の下書きを外せなかった", format!("{e:#}"), None, None).await,
    };
    match l.verdict {
        Verdict::Pass => {
            let wf = crate::workflow::parse(&s.f.def)?;
            let note = if lifted { "PR の下書きを外した" } else { "PR は、もう下書きでなかった" }.to_string();
            s.end(n, move |f| FlowEvent::ended(n, RunResult::Passed, note, f.after(&wf, true))).await
        }
        // 実機チェックのあいだに、CI を流し直した、など
        Verdict::Wait(on) => s.void(n, "で、PR の下書きを外せなかった", format!("{on}を待っている"), None, None).await,
        _ => settle(s, n, &head, l).await.map(|_| true),
    }
}

/// `require` が無ければ、下書きの PR に付いた CI だけを待つ
pub(super) async fn gate_step(s: &StepCtx<'_>, require: Option<Vec<String>>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let from = tokio::time::Instant::now();
    let (mut errors, mut green) = (0, false);
    loop {
        // 承認と一緒にマージも聞くなら、答えたあとでもう一度聞かなくて済むように、チケットのことも先に見る
        if s.f.before_merge() {
            see_tickets(s, &head).await?;
        }
        // 様子は、毎回読み直す(待つあいだに、やめられることがある)
        let Some(t) = now(s, n).await? else { return Ok(true) };
        let late = from.elapsed() >= gate_grace();
        let (r, h, known) = (require.clone(), head.clone(), t.flow.as_ref().and_then(|f| f.pr.clone()));
        let told = s.core.questions.lock().unwrap_or_else(|e| e.into_inner()).said(&t.id);
        let write = scope_of(s.core, crate::scope::Kind::Nits, &t.repo).await?;
        let got = blocking(move || {
            let mut l = look_at(&t, r.as_deref(), &h, Waited { push: late, ci: late })?;
            // 承認と一緒にマージも聞くなら、マージの質問と同じものを並べる(答えれば、マージの段ではもう聞かない)
            let both = t.flow.as_ref().is_some_and(|f| f.before_merge());
            if let (Verdict::Ask(Consent::Policy, why), Some(seen), true) = (&mut l.verdict, &l.seen, both) {
                if !late && unsettled(seen) {
                    l.verdict = Verdict::Wait("CI が全部終わるの".into());
                } else {
                    why.push_str(&notes(&t, &h, seen, &told, write)?);
                }
            }
            Ok(l)
        })
        .await;
        let wait = match got {
            Err(e) => {
                errors += 1;
                green = false;
                if errors >= MAX_ERRORS {
                    return s.void(n, "で、GitHub や方針を確かめられない", format!("{e:#}"), None, None).await;
                }
                asking_again(&e)
            }
            Ok(l) => {
                errors = 0;
                // はじめて見た PR は、先に記録してから見直す(前の PR について許したことを、当てないように)
                if !l.url.is_empty() && known.as_ref() != Some(&l.url) {
                    found(s, n, &l).await?;
                    continue;
                }
                let v = &l.verdict;
                // 遅れて付く CI を見落とさないよう、続けて2回見て通す
                if *v == Verdict::Pass && green {
                    // 次の段は、今の commit で始まる。通ったのを見ていない commit で始めない
                    if require.is_none()
                        && let Some(why) = s.moved(&head, "下書きの CI を待つあいだに").await?
                    {
                        return s.void(n, "で、下書きの CI が通ったのと別の中身になった", why, None, None).await;
                    }
                    let wf = crate::workflow::parse(&s.f.def)?;
                    let ran = l.seen.iter().flat_map(|x| &x.checks).any(|c| c.ok == Some(true) && !c.skipped);
                    let note = match require.is_some() {
                        true => "関門を通った",
                        false if ran => "下書きの PR の CI が通った",
                        false => "下書きの PR では、流れた CI が無かった(関門で見る)",
                    }
                    .to_string();
                    return s.end(n, move |f| FlowEvent::ended(n, RunResult::Passed, note, f.after(&wf, true))).await;
                }
                green = *v == Verdict::Pass;
                match settle(s, n, &head, l).await? {
                    Some(on) => on,
                    None => return Ok(true),
                }
            }
        };
        waiting(s, n, wait).await?;
        tokio::time::sleep(gate_poll()).await;
    }
}
