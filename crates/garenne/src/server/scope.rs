//! 任せる範囲の表への頼み:見せる・人が決めた表にする・変わったことを、窓口とリードに知らせる。

use super::*;
use crate::scope::{self, Kind, Level, Scope, ScopeAct, ScopeView};

pub(super) async fn with_scope<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Scope) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.scope.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

pub(super) async fn scope_op(core: &Arc<Core>, act: ScopeAct, from: Option<String>) -> Result<Response> {
    let answer = |v: ScopeView| Response { ok: true, scope: Some(v), ..Default::default() };
    match act {
        ScopeAct::Show => with_scope(core, |s| Ok(s.view(scope::wanted()))).await.map(answer),
        ScopeAct::Accept { mark } => {
            access::scope_by_human(&caller(core, &from).await?)?;
            with_scope(core, move |s| s.accept(scope::wanted()?, &mark)).await?;
            tokio::spawn(tell_changes(core.clone()));
            with_scope(core, |s| Ok(s.view(scope::wanted()))).await.map(answer)
        }
    }
}

/// 役に渡す文
pub(super) async fn scope_text(core: &Arc<Core>) -> Result<String> {
    let text = with_scope(core, |s| Ok(s.table().text())).await?;
    Ok(format!(
        "{text}\n人に許しを聞くときは、`garenne ask permit` で聞く(項目が決まっていて、聞く理由は、上の「{}」の「:」の前の名前から選ぶ)。\
         出た文を、そのまま返事に貼る。\n「{}」のものは、人に聞くか、窓口に上げてから進める。どれに当たるか迷ったら、慎重なほうに合わせる。\
         「{}」の範囲で大事なことを決めたら、`garenne decision add <要約> --body <わけ> --scope <表の名前>` で残す。\
         表はあとで変わることがあり、いまのものは `garenne scope` で見る。",
        Level::Ask.label(),
        Level::Ask.label(),
        Level::Go.label()
    ))
}

/// チケット `t` のリポジトリで、`kind` をどこまで任せるか
pub(super) async fn scope_of(core: &Arc<Core>, kind: Kind, repo: &str) -> Result<Level> {
    let dir = PathBuf::from(repo);
    with_scope(core, move |s| {
        let t = s.table();
        // リポジトリごとの決まりが無ければ、どのリポジトリかを調べない
        if t.repo.is_empty() {
            return Ok(t.level(kind, None));
        }
        // 決められなければ(origin が無い、push する先が違う、など)、そのリポジトリだけの決まりを見落とさないよう、慎重にする
        Ok(match crate::github::origin(&dir) {
            Ok(o) if o.host == "github.com" => t.level(kind, Some(&format!("{}/{}", o.owner, o.repo))),
            _ => t.careful(kind),
        })
    })
    .await
}

/// 変わったことを、窓口と、動いているリードに知らせる(立てたときに渡した表は、古くなるので)。届けられなければ、届くまで試す。
/// 途中で本体が落ちたら、立ち上がったときに知らせ直す
pub(super) async fn tell_changes(core: Arc<Core>) {
    let _one = core.telling_scope.lock().await;
    let mut done = std::collections::BTreeSet::new();
    let mut last = Vec::new();
    loop {
        let Ok(changes) = with_scope(&core, |s| Ok(s.untold().to_vec())).await else { return };
        if changes.is_empty() {
            return;
        }
        if changes != last {
            done.clear();
            last = changes.clone();
        }
        let lines: Vec<String> = changes.iter().map(|c| format!("- {}", c.line())).collect();
        let body = format!(
            "人が、任せる範囲の表を変えた。いまの表は `garenne scope` で見る。変わったところ:\n{}",
            lines.join("\n")
        );
        let mut to: Vec<String> = holder_of(&core, crate::session::Role::Desk).await.into_iter().collect();
        let tasks = open_tasks(&core).await;
        let mut failed = tasks.is_err();
        for t in tasks.unwrap_or_default() {
            to.extend(contact_lead(&core, &t).await);
        }
        for id in to {
            if done.contains(&id) {
                continue;
            }
            let kind = crate::proto::Kind::Info;
            match core_notify_as(&core, crate::TASK_SENDER, id.clone(), kind, body.clone(), None).await {
                Ok(_) => {
                    done.insert(id);
                }
                Err(e) => {
                    failed = true;
                    eprintln!("garenne: 任せる範囲が変わったことを {id} に知らせられない: {e:#}");
                }
            }
        }
        if !failed && let Err(e) = with_scope(&core, move |s| s.told(&changes)).await {
            failed = true;
            eprintln!("garenne: 任せる範囲が変わったことを知らせたのを書けない: {e:#}");
        }
        if failed {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}

/// 記録が読めず、任せる範囲を慎重にしていることを、窓口に知らせる(窓口がいなければ、できるまで待つ)
pub(super) async fn tell_scope_reset(core: Arc<Core>) {
    let body = "任せる範囲の表の記録に読めない行があり、人が最後に決めた表が分からない。人が決め直すまで、慎重にしている\
                (未着手を始めるときも、人の言葉が要る)。様子は `garenne scope` で見る。人に伝え、決め直してもらう。";
    while with_scope(&core, |s| Ok(s.reset())).await.unwrap_or(false) {
        if let Ok(desk) = holder_of(&core, crate::session::Role::Desk).await {
            let kind = crate::proto::Kind::Report;
            match core_notify_as(&core, crate::TASK_SENDER, desk, kind, body.into(), None).await {
                Ok(_) => return,
                Err(e) => eprintln!("garenne: 任せる範囲を慎重にしていることを、窓口に知らせられない: {e:#}"),
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
