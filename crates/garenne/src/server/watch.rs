//! タスクの見張り:PR の状態を聞き直し、閉じた PR を聞き、片付けられるものを片付ける。

use super::*;

/// タスクを見張る間(`GARENNE_TASK_POLL_MS`。既定は 5 分、0 なら見張らない)
pub(super) fn task_poll_interval() -> Option<Duration> {
    poll_interval("GARENNE_TASK_POLL_MS")
}

/// 間を変える変数 `name`(ミリ秒。0 なら見ない)。無ければ 5 分
pub(super) fn poll_interval(name: &str) -> Option<Duration> {
    let ms = match std::env::var(name) {
        Ok(v) => match v.trim().parse::<u64>() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("garenne: {name} が数でない({v:?})。既定の 5 分にする");
                300_000
            }
        },
        Err(_) => 300_000,
    };
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 見張りが知らせたこと(同じことを何度も知らせないように)。(種類, タスク, PR の番号) から、知らせた中身へ
pub(super) type Told = std::collections::HashMap<(&'static str, String, u32), String>;

/// 人に出さずに待っている質問(タスク・質問の ID・待っているもの)について、最後に窓口に知らせた時刻
type Waited = std::collections::HashMap<(String, String, String), u64>;

/// 人に出さずに待っている質問が長く続いたら、窓口に知らせる(人には出さない)。続いていれば、間を空けてまた知らせる
async fn tell_long_waits(core: &Arc<Core>, waited: &mut Waited) {
    let long = std::env::var("GARENNE_HOLD_LONG_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2 * 60 * 60 * 1000);
    let now = crate::store::now_ms();
    // 待つことを付けただけで、まだ何も聞いていないタスクは、だれも待たせていないので入れない
    let waits = with_tasks(core, |t| {
        let of = |t: &crate::task::TaskRec| {
            let quiet = t.asks().into_iter().filter_map(|a| Some((t.quiet(&a.id)?, a.id)));
            // 時刻の分からないもの(前の版の記録)は、知らせる時刻を決められないので入れない
            quiet
                .filter_map(|(why, id)| Some((t.quiet_since(&id)?, (t.id.clone(), id, why), t.title.clone())))
                .collect::<Vec<_>>()
        };
        Ok(t.all().flat_map(of).collect::<Vec<_>>())
    });
    let Ok(waits) = waits.await else { return };
    // 上げたあとに直したものがコミットされ、窓口に聞いているものも、長く動かなければ人に出すので、画面に流し直す
    let left = with_tasks(core, |t| {
        let of = |t: &crate::task::TaskRec| {
            let asks = t.asks().into_iter().map(|a| a.id);
            let asks: Vec<_> = asks.filter(|a| super::tasks::handed(t, a) && t.quiet(a).is_none()).collect();
            asks.into_iter().map(|a| (t.clone(), a)).collect::<Vec<_>>()
        };
        Ok(t.all().flat_map(of).collect::<Vec<_>>())
    });
    for (t, ask) in left.await.unwrap_or_default() {
        if super::tasks::left_idle(core, &t, &ask).await.is_some_and(|w| w >= 2 * super::tasks::idle_ms()) {
            core.touch();
        }
    }
    waited.retain(|k, _| waits.iter().any(|(_, w, _)| w == k));
    for (since, key, title) in waits {
        // 上限まで落ちたものと、人が文で答えたものは、人より先に窓口を起こす(動いていれば起こさず、止まったら数え直す)
        let i = key.0.clone();
        let t = with_tasks(core, move |t| Ok(t.get(&i).cloned())).await.ok().flatten();
        let handed = t.as_ref().filter(|t| super::tasks::handed(t, &key.1));
        let idle = match handed {
            Some(t) => super::tasks::left_idle(core, t, &key.1).await,
            None => None,
        };
        // 人に出すところまで来ていれば、画面に流し直す
        if idle.is_some_and(|w| w >= 2 * super::tasks::idle_ms()) {
            core.touch();
        }
        if handed.is_some() && idle.is_none() {
            waited.remove(&key);
            continue;
        }
        if waited.get(&key).map_or(handed.is_none() && now < since + long, |t| now < t + 12 * long) {
            continue;
        }
        let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { continue };
        let (id, why) = (&key.0, &key.2);
        let how = if let Some(h) = t.as_ref().and_then(|t| t.heard_on(&key.1)) {
            format!(
                "人は「{}」と文で答えている(許しではない)。タスクリードがいれば聞き、いなければ代わりに受ける。返事は `garenne task word {}` で文を書き直してから `garenne task raise {} \"<返事>\"`。このまま動かなければ、人にもう一度出る。",
                h.text, key.1, key.1
            )
        } else if idle.is_some() {
            format!(
                "決めた回数まで落ちて止まっている。直したものがコミットされれば、やり直せる。人に決めてほしいことがあれば `garenne task raise {} \"<見立て>\"` で上げる(先に `garenne task word`)。このまま動かなければ、人に出る。",
                key.1
            )
        } else if why == crate::ask::LEAD {
            format!(
                "タスクリード(いなければメインエージェント)が決めるのを待っている。`garenne task show {id}` で様子を見て、タスクリードがいれば聞き、いなければ代わりに決める。"
            )
        } else {
            format!(
                "進んでいるかをタスクリードに確かめ、要らなくなった条件は `garenne task hold done <番号> --task {id}` で外す(番号は `garenne task show {id}` で見る)。"
            )
        };
        let min = now.saturating_sub(since) / 60_000;
        let body = format!("タスク {id}「{title}」は、「{why}」を {min} 分待っている。人には出していない。{how}");
        // ふつうの知らせでは起きないので、動いてほしいものは質問として送る
        let kind = if idle.is_some() { crate::proto::Kind::Question } else { crate::proto::Kind::Info };
        match core_notify(core, desk, kind, body).await {
            Ok(_) => _ = waited.insert(key, now),
            Err(e) => {
                eprintln!("garenne: タスク {id} が長く待っていることを、メインエージェントに知らせられない: {e:#}")
            }
        }
    }
}

/// 開いているタスクを `every` ごとに見張る:結び付いた PR の状態を GitHub に聞き直し、マージされずに閉じた
/// PR があれば、置き換えるか取りやめるかをリード(いなければ窓口)に聞き、片付けの条件が揃えば片付ける
/// (設計の文書の「3.」の「束ね役を本体にした理由」)
pub(super) async fn watch_tasks(core: Arc<Core>, every: Duration) {
    let mut told = Told::new();
    let mut waited = Waited::new();
    loop {
        tokio::time::sleep(every).await;
        tell_long_waits(&core, &mut waited).await;
        tell_askers(&core).await;
        settle_tickets(&core, false).await;
        finish_merged(&core);
        // 人が画面で答えたのに、知らせる先がいなかったもの・読まれないまま相手がいなくなったものを知らせる
        // (終わったタスクのものは、窓口に)
        let answered = with_tasks(&core, |t| {
            Ok(t.all().filter(|t| t.answers.iter().any(|a| a.to_tell())).map(|t| t.id.clone()).collect::<Vec<_>>())
        });
        for id in answered.await.unwrap_or_default() {
            tell_answers(&core, &id).await;
        }
        // することが残っているのに止まっているワークフロー(知らせる先がいなかった、記録を書けなかった)を進め、
        // 知らせた相手がいなくなったものは、知らせ直す
        let flows = with_tasks(&core, |t| {
            Ok(t.all()
                .filter(|t| t.goes_on() && t.flow.as_ref().is_some_and(|f| f.active() || f.action().is_some()))
                .cloned()
                .collect::<Vec<_>>())
        });
        for t in flows.await.unwrap_or_default() {
            // 関門で答えを待つあいだに手でマージされたら、答えを待たずに段を流し直す(もうマージされたのを見て終わる)
            let merged = |t: &crate::task::TaskRec| {
                let f = t.flow.as_ref().filter(|f| f.gating());
                f.filter(|f| matches!(f.status, crate::flow::FlowStatus::Asking { .. })).is_some_and(|f| {
                    let here = |p: &&crate::task::PlannedPr| p.url.is_some() && p.url == f.pr;
                    t.prs.iter().find(here).is_some_and(|p| p.state == crate::task::PrState::Merged)
                })
            };
            // 聞いた commit から進んだら、答えても効かないので、聞くのをやめて段を流し直す
            let moved = match t.flow.as_ref().and_then(|f| f.asked_commit()) {
                Some(on) => {
                    let (dir, on) = (PathBuf::from(&t.worktree), on.to_string());
                    let head = tokio::task::spawn_blocking(move || clean_head(&dir)).await;
                    matches!(head, Ok(Ok(Ok(h))) if h != on)
                }
                None => false,
            };
            if moved {
                let (id, seen) = (t.id.clone(), t.flow.clone());
                let ev = crate::flow::FlowEvent::Retried;
                let _ = with_tasks(&core, move |t| t.flow(&id, |t| Ok((t.flow == seen).then_some(ev)))).await;
                kick_flow(&core, t.id);
            } else if merged(&t) {
                let id = t.id.clone();
                let ev = crate::flow::FlowEvent::Retried;
                let _ = with_tasks(&core, move |t| t.flow(&id, |t| Ok(merged(t).then_some(ev)))).await;
                kick_flow(&core, t.id);
            } else if t.flow.as_ref().is_some_and(|f| f.action().is_some()) {
                kick_flow(&core, t.id);
            } else {
                retell_flow(&core, &t).await;
            }
        }
        let open = match with_tasks(&core, |t| {
            Ok(t.all().filter(|t| !t.closed && (!t.prs.is_empty() || t.done)).cloned().collect::<Vec<_>>())
        })
        .await
        {
            Ok(v) => v,
            // 読めなかった回は飛ばす(覚えを捨てて、同じことを知らせ直さないように)
            Err(e) => {
                eprintln!("garenne: タスクの記録を読めないので、この見張りは飛ばす: {e:#}");
                continue;
            }
        };
        // 終わったタスクの覚えは捨てる
        told.retain(|(_, id, _), _| open.iter().any(|t| &t.id == id));
        for t in open {
            watch_task(&core, t, &mut told).await;
        }
    }
}

pub(super) async fn watch_task(core: &Arc<Core>, t: crate::task::TaskRec, told: &mut Told) {
    use crate::proto::Kind;
    use crate::task::PrState;
    let id = t.id.clone();
    let linked = t.prs.iter().any(|p| matches!(p.state, PrState::Open | PrState::Closed) && p.url.is_some());
    let mut failed = false;
    let t = if linked {
        match refresh_some(core, &id).await {
            Ok((r, errs)) => {
                // 聞けないのは、記録にだけ1度残す(gh の認証が切れた、など。直れば続きから見張る)
                let key = ("refresh", id.clone(), 0);
                if errs.is_empty() {
                    told.remove(&key);
                } else {
                    failed = true;
                    let msg = errs.join("; ");
                    if told.get(&key) != Some(&msg) {
                        eprintln!("garenne: タスク {id} の PR の状態を GitHub に聞けない: {msg}");
                        told.insert(key, msg);
                    }
                }
                r
            }
            Err(e) => {
                eprintln!("garenne: タスク {id} を見張れない: {e:#}");
                return;
            }
        }
    } else {
        t
    };
    if t.closed {
        return;
    }
    // 閉じたままでなくなった PR(答えた・開き直された)の覚えは捨てる(また閉じたら、聞き直す)
    told.retain(|(k, i, n), _| {
        !(*k == "closed" && i == &id && !t.prs.iter().any(|p| p.n == *n && p.state == PrState::Closed))
    });
    let closed: Vec<_> = t.prs.iter().filter(|p| p.state == PrState::Closed).collect();
    let to = if closed.is_empty() && !t.blockers().is_empty() { None } else { contact(core, &t).await };
    for p in closed {
        // 知らせた相手が今の宛て先なら、知らせ直さない(相手が答えずに終わったら、今の宛て先に知らせ直す)
        let key = ("closed", id.clone(), p.n);
        let Some(to) = &to else { break };
        if told.get(&key) == Some(to) {
            continue;
        }
        let ask = crate::ask::pr_id(&id, p.n);
        let Some(body) = t.asks().into_iter().find(|a| a.id == ask).map(|a| a.notice(false)) else { continue };
        if tell(core, &t, to, Kind::Question, body).await {
            told.insert(key, to.clone());
        }
    }
    // 聞けなかった PR があるうちは、片付けない(片付けの中でも聞き直して断るので、知らせが重ならないように)
    // 見送りの数は、続けて見送ったときだけ数える(片付けを試さなかった見張りで、数え直す)
    // GitHub に聞けないあいだも、見送りとして数える(gh の認証が切れたままでも、黙って止まり続けないように)
    if failed {
        let why = told.get(&("refresh", id.clone(), 0)).cloned().unwrap_or_default();
        let to = match to {
            Some(t) => Some(t),
            None => contact(core, &t).await,
        };
        put_off(core, &t, told, to.as_deref(), GH_UNREACHABLE, &why).await;
        return;
    }
    if !t.blockers().is_empty() {
        reset_put_off(told, &id);
        // ほかは片付けられるのに、ワークフローが待ったままなら知らせる(`flow done` の打ち忘れなどで、黙って枠を
        // 持ち続けないように)。同じ相手には、同じ段について1度だけ
        let ready = t.pr_blockers().is_empty() && (t.done || t.prs.iter().any(|p| p.url.is_some()));
        if ready
            && let Some(f) = t.flow.as_ref().filter(|f| f.waiting())
            && let Some(to) = contact(core, &t).await
        {
            let key = ("flow", id.clone(), 0);
            let mark = format!("{to}\n{}\n{}", f.at, f.next_run());
            let how = if t.human_flow() {
                "続けるか、やめるかは人が決める(`garenne asks` で見る。やめたら、本体が片付ける)。".to_string()
            } else {
                format!(
                    "続けるなら `garenne task show {id}` で様子を見て進め、もう要らなければ `garenne task flow stop --task {id}` でやめる(やめたら、本体が片付ける)。"
                )
            };
            let body = format!(
                "タスク {id}「{}」はほかに片付けられない理由が無いが、ワークフロー {} が段 {} で待っているので、片付けない。{how}",
                t.title, f.name, f.at
            );
            if told.get(&key) != Some(&mark) && tell(core, &t, &to, Kind::Info, body).await {
                told.insert(key, mark);
            }
        }
        return;
    }
    // 本体が自分で片付けるのは、完了と決めたタスクか、PR を1つでも作ったタスクだけ(予定を取りやめただけの
    // タスクは、計画を考え直している途中かもしれないので、リードか人が片付けを頼む)。片付けを頼まれて
    // 聞いた変更に、捨ててよいと答えてあれば、片付けるつもりだと分かっている
    if !t.done && !t.clean_agreed && !t.prs.iter().any(|p| p.url.is_some()) {
        reset_put_off(told, &id);
        return;
    }
    // 子のタスクが開いているあいだは片付けない(子のタスクの報告は、このタスクのリードに届くので)
    let id2 = id.clone();
    let children = with_tasks(core, move |ts| {
        Ok(ts.all().filter(|c| !c.closed && c.parent.as_deref() == Some(id2.as_str())).count())
    })
    .await
    .unwrap_or(1);
    if children > 0 {
        put_off(core, &t, told, to.as_deref(), "子のタスクが開いている", "").await;
        return;
    }
    // 動いているリードに、人が画面で答えたことを知らせ終えるまで片付けない(ひとことを読む前に止めないように。
    // リードがいなければ、片付けたあとでも窓口に知らせる)
    let id2 = id.clone();
    let untold = with_tasks(core, move |t| Ok(t.get(&id2).is_some_and(|t| t.untold().next().is_some())));
    if untold.await.unwrap_or(true) && contact_lead(core, &t).await.is_some() {
        put_off(core, &t, told, to.as_deref(), "人の答えを、まだ知らせていない", "").await;
        return;
    }
    // 人に聞いて待っているあいだも片付けない(聞いたことが、答える前に消えないように)
    if task_asking(core, &t).await {
        put_off(core, &t, told, to.as_deref(), "人の答えを待っている", "").await;
        return;
    }
    // あとから渡したチケットが済むまでは片付けない(前の PR がどれもマージ済みでも、手を付ける前に止めないように)
    if holds_ticket(core, &id).await {
        put_off(core, &t, told, to.as_deref(), "済んでいないチケットがある", "").await;
        return;
    }
    // タスクのセッションが動いているあいだ(待っていない)は片付けない(終わりの報告などを、途中で切らないように)
    if task_busy(core, &t).await {
        put_off(core, &t, told, to.as_deref(), "タスクのセッションが動いている", "").await;
        return;
    }
    match clean_task(core, &id, None, true).await {
        Ok(rec) => {
            told.retain(|(_, i, _), _| i != &id);
            // 窓口に知らせる(リードは片付けで止めたので)。窓口がいなければ、記録(`garenne task list`)に残るだけ
            if let Ok(desk) = holder_of(core, crate::session::Role::Desk).await {
                let body = format!("タスク {id}「{}」を、本体が片付けた。枠 {} は空いた。", rec.title, rec.worktree);
                if let Err(e) = core_notify(core, desk, Kind::Info, body).await {
                    eprintln!("garenne: タスク {id} を片付けたことを、メインエージェントに知らせられない: {e:#}");
                }
            }
        }
        Err(e) => {
            // 一時のこと(GitHub や origin に届かない、リードが動いている)は、記録に残して次の見張りでやり直す
            if let Some(tr) = e.downcast_ref::<Transient>() {
                put_off(core, &t, told, to.as_deref(), tr.0, &tr.1).await;
                return;
            }
            reset_put_off(told, &id);
            // ほかの頼みが先に片付けたなら、何も言わない
            let id2 = id.clone();
            let now = with_tasks(core, move |t| Ok(t.get(&id2).cloned())).await.ok().flatten();
            let Some(now) = now.filter(|r| !r.closed) else { return };
            // 残った変更は、聞くこととして記録してある。残すと答えてあれば、聞き直さない
            let left = e.downcast_ref::<LeftBehind>().is_some();
            let ask = now
                .asks()
                .into_iter()
                .find(|a| now.left.as_ref().is_some_and(|l| a.id == crate::ask::left_id(&id, l.asked)));
            if left && ask.is_none() {
                return;
            }
            // 片付けられない理由(残った変更など)は、中身か宛て先が変わったときだけ知らせる
            let msg = format!("{e:#}");
            let key = ("clean", id.clone(), 0);
            // 宛て先は選び直す(片付けが止めたリードに送らないように)
            let to = contact(core, &t).await;
            let Some(to) = &to else {
                eprintln!(
                    "garenne: タスク {id} を片付けられないが、知らせる先(タスクリードかメインエージェント)が無い: {msg}"
                );
                return;
            };
            // 残った変更は、聞くことの ID で見分ける(ファイルの名前が同じまま中身が変わると、文は変わらないので)
            let mark = match ask.as_ref().filter(|_| left) {
                Some(a) => format!("{to}\n{}", a.id),
                None => format!("{to}\n{msg}"),
            };
            if told.get(&key) == Some(&mark) {
                return;
            }
            let body = match ask.filter(|_| left) {
                Some(a) => match now.left.as_ref().is_some_and(|l| l.raised.is_some()) {
                    true => {
                        let wait: Vec<_> = now.open_holds().map(|h| h.why.as_str()).collect();
                        let next = match wait.is_empty() {
                            true => "人の答えを待つ。".into(),
                            false => format!(
                                "「{}」が済むまで、人の画面には出さない。済んだら `garenne task hold done <番号> --task {id}`(番号は `garenne task show {id}` で見る)。",
                                wait.join("・")
                            ),
                        };
                        format!("{}\n見立ては、もう上げてある。{next}", a.notice(true))
                    }
                    false => format!("{}\n{}", a.notice(false), left_how(&a.id)),
                },
                None => format!(
                    "タスク {id}「{}」の PR がどれも片付けられる状態になったので、本体が片付けようとしたが、できなかった:\n{msg}",
                    t.title
                ),
            };
            if tell(core, &t, to, Kind::Question, body).await {
                told.insert(key, mark);
            }
        }
    }
}

/// 見張りの片付けを、次の見張りに回すわけ(GitHub や origin に届かない、リードが動いている)
#[derive(Debug)]
/// (わけの種類, 細かいこと)。数えるのは種類で(エラーの文が毎回違っても、続けて見送ったと数えるように)
pub(super) struct Transient(pub(super) &'static str, pub(super) String);

impl std::fmt::Display for Transient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.1.is_empty() { f.write_str(self.0) } else { write!(f, "{}: {}", self.0, self.1) }
    }
}

impl std::error::Error for Transient {}

/// タスクの中のセッション(リードを含む)のどれかが動いていて、待って(idle)いないか
pub(super) async fn task_busy(core: &Arc<Core>, t: &crate::task::TaskRec) -> bool {
    for id in &t.sessions {
        if session_busy(core, id).await {
            return true;
        }
    }
    false
}

/// セッション `id` が動いていて、待って(idle)いないか。まだ読んでいない知らせがあれば、動いているとみなす。
/// 待っていると分からなければ(状態が届いていない、持ち手に聞けない、記録が読めない)も、動いているとみなす(作業中のリードを止めないように)。状態は、本体の写しでなく
/// 持ち手に直に聞く(写しは、エージェントの状態の変わり目に遅れることがあるので)
pub(super) async fn session_busy(core: &Arc<Core>, id: &str) -> bool {
    session_not_in(core, id, &["idle"]).await
}

/// タスクのセッションのどれかが作業しているか。`task_busy` と違い、人の許しや答えを待って止まっているもの(blocked)も、
/// 待っているとみなす
pub(super) async fn task_working(core: &Arc<Core>, t: &crate::task::TaskRec) -> bool {
    for id in &t.sessions {
        if session_not_in(core, id, &["idle", "blocked"]).await {
            return true;
        }
    }
    false
}

async fn session_not_in(core: &Arc<Core>, id: &str, waiting: &[&str]) -> bool {
    let l = id.to_string();
    let r = match with_sessions(core, move |s, _| Ok(s.get(&l).cloned())).await {
        Ok(Some(r)) => r,
        Ok(None) => return false,
        Err(_) => return true,
    };
    // つながらない環境のものは、状態が届かない。作業はこの Mac の外で続くので、画面を閉じても止まらない
    if r.stopped || r.cut_off().is_some() {
        return false;
    }
    match agent_running(core, &r).await {
        Ok(false) => return false,
        Ok(true) => {}
        Err(_) => return true,
    }
    // まだ読んでいない知らせ(本体が見張りで送ったものを除く)があれば、これから動く(頼みを読まずに止めない
    // ように。本体の知らせを数えると、ほかの人が答えたあと読まれずに残ったものが、片付けを止め続けるので)
    let (c, id) = (core.clone(), r.id.clone());
    match tokio::task::spawn_blocking(move || c.lock().peek_unread(&id)).await {
        Ok(Ok((unread, _))) if unread.iter().all(|n| n.from == crate::TASK_SENDER) => {}
        _ => return true,
    }
    agent_state(&r).await.is_none_or(|st| !waiting.contains(&st.as_str()))
}

/// 持ち手に届いている、エージェントの様子(idle・blocked など。分からなければ None)
pub(super) async fn agent_state(r: &crate::session::SessionRec) -> Option<String> {
    ask_pty(&r.pty_sock).await?.into_iter().find(|i| i.id == r.pty)?.status.map(|st| st.state)
}

/// 見張りの見送りの数え(数・知らせた覚え・わけの種類)を捨てる(続けて見送ったときだけ数えるように)
pub(super) fn reset_put_off(told: &mut Told, id: &str) {
    told.remove(&("later", id.to_string(), 0));
    told.remove(&("later", id.to_string(), 1));
    told.remove(&("refresh", id.to_string(), 2));
}

/// 見送りのわけ:GitHub に PR の状態を聞けない
pub(super) const GH_UNREACHABLE: &str = "GitHub に PR の状態を聞けない";

/// 見張りが片付けを続けて見送ったら知らせる回数
pub(super) const PUT_OFF_TELL: u32 = 3;

/// 見張りが片付けを次に回す。理由が変わったら記録に残して数え直し、同じ理由で続けて `PUT_OFF_TELL` 回見送ったら、
/// 窓口(いなければリード)に1度だけ知らせる(状態を知らせないリードや、取ってこられない PR の head で、黙って止まり続けないように)
pub(super) async fn put_off(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    told: &mut Told,
    to: Option<&str>,
    kind: &str,
    detail: &str,
) {
    let id = &t.id;
    let why = if detail.is_empty() { kind.to_string() } else { format!("{kind}: {detail}") };
    // 種類が変われば、数え直す(新しい種類も、続けば知らせる)。細かいことが変わったら、記録にだけ残す
    let kind_key = ("refresh", id.clone(), 2);
    let key = ("refresh", id.clone(), 1);
    let count_key = ("later", id.clone(), 0);
    let told_key = ("later", id.clone(), 1);
    if told.get(&key) != Some(&why) {
        eprintln!("garenne: タスク {id} の片付けを、次の見張りに回す: {why}");
        told.insert(key, why.clone());
    }
    if told.get(&kind_key).map(String::as_str) != Some(kind) {
        told.insert(kind_key, kind.to_string());
        told.remove(&count_key);
        told.remove(&told_key);
    }
    let n = told.get(&count_key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) + 1;
    told.insert(count_key, n.to_string());
    if n < PUT_OFF_TELL || told.contains_key(&told_key) {
        return;
    }
    // 窓口に知らせる(見送りのわけがリードのことでも、動ける人に届くように)。窓口がいなければ、リードに
    let to = match holder_of(core, crate::session::Role::Desk).await {
        Ok(d) => d,
        Err(_) => match to {
            Some(t) => t.to_string(),
            None => return,
        },
    };
    // GitHub に聞けないときは、片付けられる状態かも分からないので、片付けは勧めない
    let body = if kind == GH_UNREACHABLE {
        format!(
            "タスク {id}「{}」の見張りで、本体は {n} 回続けて GitHub に PR の状態を聞けなかった({why})。gh の認証やネットワークを確かめる。",
            t.title
        )
    } else {
        format!(
            "タスク {id}「{}」の見張りで、本体は {n} 回続けて片付けを見送った({why})。様子を見て、片付けてよければ `garenne task clean {id}` を頼む。",
            t.title
        )
    };
    // 知らせられたときだけ、知らせたと覚える(届かなければ、次の見張りで知らせ直す)
    if tell(core, t, &to, crate::proto::Kind::Info, body).await {
        told.insert(told_key, String::new());
    }
}
