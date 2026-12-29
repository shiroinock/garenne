//! マージの段と、小さい指摘を issue に残す段。決まりは `spec/workflow_restart.qnt` に合わせる。

use super::*;
use crate::flow::{Consent, FlowEvent, RunResult};
use crate::gate::{Verdict, Waited};
use crate::github;
use crate::merge::{self, When};
use crate::scope::{Kind, Level};
use crate::task::{PrState, TaskRec};
use crate::workflow::{Step, StepKind};

/// 頼んだマージが PR に映るのを、これだけ見る
const LOOKS: u32 = 10;

/// 今の様子(もう `n` 番を動かしていなければ None)
pub(super) async fn now(s: &StepCtx<'_>, n: u32) -> Result<Option<TaskRec>> {
    let id = s.t.id.clone();
    let t = with_tasks(s.core, move |t| Ok(t.get(&id).cloned())).await?;
    Ok(t.filter(|t| running(Some(t), n)))
}

/// マージしてよいかを、頼む直前に決める
enum Ready {
    Go {
        at: github::Slug,
        url: String,
        /// 確かめたときの、PR の向き先
        base: String,
    },
    No(Looked),
    /// 人に聞く(許しが効くものと、わけ)
    Ask(Consent, String, String),
}

/// `level` は、任せる範囲の表で、マージをどこまで任せてあるか。`other` は、ふつうの条件から外れるもの(`merge_other`)
fn ready(t: &TaskRec, head: &str, level: Level, other: Level, waited: Waited) -> Result<Ready> {
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let wf = crate::workflow::parse(&f.def)?;
    let i = wf.steps.iter().position(|s| s.id == f.at).context("定義に今の段が無い")?;
    let Some((StepKind::Gate { require, .. }, gate)) = i.checked_sub(1).map(|i| (&wf.steps[i].kind, &wf.steps[i].id))
    else {
        bail!("マージの段のすぐ前に、関門が無い");
    };
    // 関門と同じ確かめを、もう一度する(聞いて待つあいだに、head も方針も CI も変わりうる)
    let l = look(t, require, head, waited)?;
    if !matches!(l.verdict, Verdict::Pass | Verdict::Merged) {
        return Ok(Ready::No(l));
    }
    // 関門が見たのと別の PR(閉じて、同じ commit で出し直したものなど)は、関門からやり直す
    if f.pr.as_ref() != Some(&l.url) {
        let why = format!("PR が、関門を通ったものから {} に替わった", l.url);
        return Ok(Ready::No(Looked { verdict: Verdict::Moved(why), ..l }));
    }
    if l.verdict == Verdict::Merged {
        return Ok(Ready::No(l));
    }
    if !crate::gate::passed(f, gate, head) {
        let why = format!("今の commit({head})では、関門を通っていない");
        return Ok(Ready::No(Looked { verdict: Verdict::Moved(why), ..l }));
    }
    // 頼むと「あとで自動でマージする」予約になり、やめても取り消されず、方式も選べない
    if l.queue {
        let why = "マージの順番待ち(merge queue)を使うリポジトリには、まだ対応していない。手でマージする".into();
        return Ok(Ready::No(Looked { verdict: Verdict::Stuck(why), ..l }));
    }
    let (url, base, open_ci) = (l.url, l.base, l.open_ci);
    // 前に頼んだものの返事を聞いていなければ、聞かずにマージする設定でも、頼み直す前に聞く
    let unknown = |(n, h): &&(u32, String)| h == head && !f.consented(Consent::Resend, &n.to_string());
    if let Some((sent, _)) = f.sent.as_ref().filter(unknown) {
        let why = format!(
            "{url} のマージを頼んだが({sent} 番)、返事を確かめられなかった。GitHub では、まだマージされていない。ワークフローをやめても、頼んだ分は取り消されない"
        );
        return Ok(Ready::Ask(Consent::Resend, sent.to_string(), why));
    }
    let at = github::origin(Path::new(&t.worktree))?;
    let set = merge::setting(&at)?.merge;
    let level = if set == Some(When::Ask) { Level::Ask } else { level };
    let held = t.open_holds().next().is_some();
    if f.consented(Consent::Merge, head) {
        return Ok(Ready::Go { at, url, base });
    }
    let mut passed = format!("関門を通った: {url}");
    // ふつうのマージの条件から外れるものは、慎重なほうに合わせる
    let odd = if level == Level::Ask { Vec::new() } else { unusual(t, f, &wf.steps[..i], &open_ci, head)? };
    let level = if odd.is_empty() { level } else { level.max(other) };
    if !odd.is_empty() {
        passed.push_str(&format!("\nふつうのマージと違うところ:\n- {}", odd.join("\n- ")));
    }
    // 任せてあるのは、ユーザーのリポジトリと、設定で名指ししたものだけ
    let left = level != Level::Ask
        && (set == Some(When::Auto) || github::login(Path::new(&t.worktree), &at)?.eq_ignore_ascii_case(&at.owner));
    match level {
        // 待つことが残っているあいだは、任せてあっても、窓口が決めていても、進めない
        Level::Go if left && !held => Ok(Ready::Go { at, url, base }),
        Level::Tell if left && !held && f.consented(Consent::DeskMerge, head) => Ok(Ready::Go { at, url, base }),
        Level::Tell if left => {
            Ok(Ready::Ask(Consent::DeskMerge, head.to_string(), format!("{passed}\n{}", findings(f))))
        }
        _ => Ok(Ready::Ask(Consent::Merge, head.to_string(), passed)),
    }
}

/// 任せる範囲の表の `merge`(CI が全部通り、直すと決めた重い指摘が残っていない)から外れるところ。人が段を「このまま進める」と
/// 答えたのは、その段を済ませることだけへの許しなので、マージするかは別に決める。`steps` は、マージの段より前の段。`open_ci` は、
/// まだ通っていない CI
fn unusual(t: &TaskRec, f: &crate::flow::Flow, steps: &[Step], open_ci: &[String], head: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let user = crate::policy::user_file();
    let files = crate::review::change(Path::new(&t.worktree), head, crate::review::Since::Main, user.as_deref())?.files;
    let files = files.iter().map(|f| f.to_string_lossy());
    let guards = files.filter(|f| f.starts_with(".github/workflows/") || f == "docs/SECURITY.md");
    out.extend(guards.map(|f| format!("守りに関わるファイルを変えている: {}", github::one_line(&f))));
    if f.consented(Consent::NoCi, head) {
        out.push("PR に CI が付いていない".into());
    }
    out.extend(open_ci.iter().map(|c| format!("必須でない CI が通っていない: {}", github::one_line(c))));
    let sees_ci = |s: &Step| matches!(&s.kind, StepKind::Gate { require, .. } if require.iter().any(|r| r == "ci"));
    if !steps.iter().any(sees_ci) {
        out.push("関門が、CI を確かめる形になっていない".into());
    }
    for s in steps {
        let mut runs = f.runs.iter().rev().filter(|r| r.step == s.id && r.head == head);
        if runs.next().is_none_or(|r| r.result != Some(RunResult::Waived)) {
            continue;
        }
        let name = s.label.as_deref().unwrap_or(&s.id);
        // 進めると決めたときに、残っていたもの
        let last = runs.find(|r| r.result != Some(RunResult::Waived));
        match last.and_then(|r| r.review.as_ref()) {
            Some(v) if v.accepted_important().next().is_some() => {
                let left = v
                    .accepted_important()
                    .map(|(_, i)| format!("直していない重い指摘: {}", github::one_line(&i.summary)));
                out.extend(left);
            }
            // 確かめられなかったものを、人が飛ばすと決めた(落ちてはいない)
            None if last.is_some_and(|r| r.verify.is_some() && r.result == Some(RunResult::Void)) => {}
            _ => out.push(format!("{name}が通っていない(人が、このまま進めると決めた)")),
        }
    }
    Ok(out)
}

/// 窓口が決める前に見る、レビューの指摘の片付き方
fn findings(f: &crate::flow::Flow) -> String {
    let nits = merge::nits(f).len();
    let rejected: Vec<String> = merge::passed_over(f, crate::review::Severity::Important)
        .iter()
        .map(|i| format!("\n- {}(わけ:{})", i.summary, i.reason.as_deref().unwrap_or("-")))
        .collect();
    let list = if rejected.is_empty() { "無し".into() } else { rejected.concat() };
    format!("見送った重い指摘:{list}\n残っている小さい指摘:{nits} 件")
}

pub(super) async fn merge_step(s: &StepCtx<'_>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let from = tokio::time::Instant::now();
    let mut errors = 0;
    let (at, url, base) = loop {
        let Some(t) = now(s, n).await? else { return Ok(true) };
        let late = from.elapsed() >= gate_grace();
        let h = head.clone();
        let level = scope_of(s.core, Kind::Merge, &t.repo).await?;
        let other = scope_of(s.core, Kind::MergeOther, &t.repo).await?;
        // 確かめたときの積み順(確かめているあいだに積んだと書かれたら、確かめ直す)
        let stack = |t: &TaskRec| t.prs.iter().map(|p| (p.n, p.on)).collect::<Vec<_>>();
        let seen = stack(&t);
        let wait = match blocking(move || ready(&t, &h, level, other, Waited { push: late, ci: late })).await {
            Ok(Ready::Go { at, url, base }) => {
                // やめるのと頼むのを、同じ鍵の中でする。先に「頼んだ」と書くので、ここから先で落ちても、頼んだかもしれないと
                // 分かる。確かめているあいだに待つことが付いていたら、書かずに確かめ直す(聞く側に回る)
                let (id, h) = (s.t.id.clone(), head.clone());
                let sent = with_tasks(s.core, move |t| {
                    t.flow(&id, |t| {
                        let held = t.open_holds().next().is_some();
                        let ok = t.flow.as_ref().is_some_and(|f| f.consented(Consent::Merge, &h));
                        let go = running(Some(t), n) && (ok || !held) && stack(t) == seen;
                        Ok(go.then_some(FlowEvent::MergeSent { n, head: h }))
                    })
                });
                let t = sent.await?;
                if !running(Some(&t), n) {
                    return Ok(true);
                }
                if t.flow.as_ref().is_some_and(|f| f.merging()) {
                    break (at, url, base);
                }
                continue;
            }
            Ok(Ready::Ask(what, on, why)) => return s.need(n, what, on, why).await,
            Ok(Ready::No(l)) => match settle(s, n, &head, l).await? {
                Some(on) => {
                    errors = 0;
                    on
                }
                None => return Ok(true),
            },
            Err(e) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return s.void(n, "で、マージしてよいかを確かめられない", format!("{e:#}"), None, None).await;
                }
                asking_again(&e)
            }
        };
        waiting(s, n, wait).await?;
        tokio::time::sleep(gate_poll()).await;
    };
    let (d, a, u, h) = (PathBuf::from(&s.t.worktree), at.clone(), url.clone(), head.clone());
    let asked = blocking(move || github::merge(&d, &a, &u, &h)).await;
    // 終了コードでなく、PR の様子で決める
    let mut why = asked.as_ref().err().map(|e| crate::visible(&format!("{e:#}"))).unwrap_or_default();
    for i in 0..LOOKS {
        if i > 0 {
            tokio::time::sleep(gate_poll().min(Duration::from_secs(3))).await;
        }
        let (d, a, u) = (PathBuf::from(&s.t.worktree), at.clone(), url.clone());
        match blocking(move || github::see(&d, &a, &u)).await {
            Ok(p) if p.state == PrState::Merged => {
                // 向き先は、頼みで指せない。最後の確かめのあとに変えられていたら、分かるようにする
                let what = if p.base == base {
                    "マージした".to_string()
                } else {
                    format!("マージしたが、PR の向き先が {base} から {} に変えられていた", github::one_line(&p.base))
                };
                return merged(s, n, &url, Some(p.head), &what).await;
            }
            // 断られたのなら、待っても変わらない
            Ok(_) if asked.is_err() => break,
            Ok(_) => why = "頼みは通ったが、まだマージされていない(マージの順番待ちなど)".into(),
            Err(e) => why = crate::visible(&format!("{e:#}")),
        }
    }
    s.need(
        n,
        Consent::Resend,
        n.to_string(),
        format!("{url} のマージを頼んだが、マージされたのを確かめられない。{why}"),
    )
    .await
}

/// マージされたのを記録して、次の段へ進む
pub(super) async fn merged(s: &StepCtx<'_>, n: u32, url: &str, head: Option<String>, what: &str) -> Result<bool> {
    let wf = crate::workflow::parse(&s.f.def)?;
    let (id, note, url) = (s.t.id.clone(), format!("{what}: {url}"), url.to_string());
    with_tasks(s.core, move |t| {
        let plan = t.get(&id).and_then(|r| r.prs.iter().find(|p| p.url.as_deref() == Some(&url))).map(|p| p.n);
        if let Some(p) = plan {
            t.seen(&id, p, PrState::Merged, head)?;
        }
        t.flow(&id, |t| Ok(running(Some(t), n).then_some(FlowEvent::Opened { url: url.clone() })))?;
        t.flow(&id, |t| {
            let f = t.flow.as_ref().filter(|_| running(Some(t), n));
            Ok(f.map(|f| FlowEvent::ended(n, RunResult::Passed, note, f.after(&wf, true))))
        })
    })
    .await?;
    super::tickets::finish_merged(s.core);
    Ok(true)
}

/// 小さい指摘を残した結果
enum Left {
    Skipped(String),
    Wrote(String),
    Stopped,
}

fn leave(t: &TaskRec, going: &dyn Fn() -> bool) -> Result<Left> {
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let mut nits = merge::nits(f);
    if nits.is_empty() {
        return Ok(Left::Skipped("見送った小さい指摘は無い".into()));
    }
    let dir = Path::new(&t.worktree);
    let at = github::origin(dir)?;
    let Some(issue) = merge::setting(&at)?.nits else {
        return Ok(Left::Skipped(format!(
            "小さい指摘が {} 件ある。書く issue の設定が無いので、記録に残すだけにした",
            nits.len()
        )));
    };
    let Some(pr) = &f.pr else { return Ok(Left::Skipped("このワークフローで出した PR が無い".into())) };
    // 記録した PR と違うリポジトリ(origin を切り替えたなど)の issue には書かない
    github::number(&at, pr)?;
    // 二重に書かない(書いたあと、記録する前に落ちることがある)
    let mark = merge::mark(pr);
    if let Some(url) = github::comment_with(dir, &at, issue, &mark)? {
        return Ok(Left::Wrote(format!("もう書いてある: {url}")));
    }
    // PR に入らなかった commit(作り直したブランチなど)には、リンクが届かない。PR の head を、行を付けずに指す
    let last = github::see(dir, &at, pr)?.head;
    for n in &mut nits {
        if crate::worktree::git(dir, &["merge-base", "--is-ancestor", &n.head, &last]).is_err() {
            (n.head, n.line) = (last.clone(), None);
        }
    }
    if !going() {
        return Ok(Left::Stopped);
    }
    let url = github::comment(dir, &at, issue, &merge::comment(&at, pr, &nits))?;
    Ok(Left::Wrote(format!("小さい指摘 {} 件を書いた: {url}", nits.len())))
}

pub(super) async fn nits_step(s: &StepCtx<'_>) -> Result<bool> {
    // 作業フォルダには触らないので、コミットしていない変更があってもよい
    let d = PathBuf::from(&s.t.worktree);
    let head = blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await?;
    let n = s.f.next_run();
    let t = s.write(FlowEvent::Run { n, head, to: None }).await?;
    if !running(Some(&t), n) {
        return Ok(true);
    }
    // 前の本体が送りかけたものが、届いて一覧に出るのを待つ
    if s.f.runs.last().is_some_and(|r| r.step == s.f.at && r.result.is_none()) {
        tokio::time::sleep(gate_poll().min(Duration::from_secs(10))).await;
    }
    let (core, id) = (s.core.clone(), s.t.id.clone());
    let going = move || running(core.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(&id), n);
    let (result, note) = match blocking(move || leave(&t, &going)).await {
        Ok(Left::Skipped(why)) => (RunResult::Skipped, why),
        Ok(Left::Wrote(what)) => (RunResult::Passed, what),
        Ok(Left::Stopped) => return Ok(true),
        Err(e) => return s.void(n, "で、小さい指摘を issue に書けない", format!("{e:#}"), None, None).await,
    };
    let wf = crate::workflow::parse(&s.f.def)?;
    s.end(n, move |f| FlowEvent::ended(n, result, note, f.after(&wf, true))).await
}
