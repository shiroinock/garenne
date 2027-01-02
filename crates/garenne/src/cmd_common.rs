//! サブコマンドの処理どうしが使うもの(引数の読み取り・タスクの ID・サーバーが返したものの表示)。

use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, visible};
use std::io::Read;

/// 長い文を受ける引数。`-` なら標準入力から読む(流し込まれていないか、空なら断る)。`what` は、断るときの呼び名、
/// `max` は受け手の上限(バイト)
pub(crate) fn text_of(given: Option<String>, what: &str, max: usize) -> Result<Option<String>> {
    if given.as_deref() != Some("-") {
        return Ok(given);
    }
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        bail!("{what}が無い(標準入力に流し込むか、引数で渡す)");
    }
    let mut raw = Vec::new();
    std::io::stdin().take(max as u64 + 1).read_to_end(&mut raw).with_context(|| format!("{what}を読めない"))?;
    if raw.len() > max {
        bail!("{what}が長すぎる({max} バイトまで)。長いものはファイルに書き、その場所を書く");
    }
    let text = String::from_utf8(raw).with_context(|| format!("{what}が UTF-8 でない"))?;
    if text.trim().is_empty() {
        bail!("{what}が空(標準入力から読んだ)");
    }
    Ok(Some(text))
}

/// チケットとタスクの説明。リードを立てるときの引数の1つになるので、NUL も断る
pub(crate) fn description(given: Option<String>) -> Result<Option<String>> {
    let text = text_of(given, "説明", garenne::ticket::MAX_BODY)?;
    garenne::ticket::check_description(text.as_deref())?;
    Ok(text)
}

/// タスクの ID:指したもの、無ければ、このセッションがいまいるフォルダでしている仕事のもの。セッションの外か、前の版の
/// 本体なら GARENNE_TASK_ID
pub(crate) async fn task_id(sock: &std::path::Path, id: Option<String>) -> Result<String> {
    task_id_for(sock, id, None, false).await
}

/// 同じく、チケット `ticket` を指しているとき
pub(crate) async fn task_id_for(
    sock: &std::path::Path,
    id: Option<String>,
    ticket: Option<String>,
    sure: bool,
) -> Result<String> {
    if let Some(id) = id {
        return Ok(id);
    }
    // 環境の ID は、セッションを立てたときのもの。もう1つのタスクも持つことがあるので、本体に、いまいるフォルダで聞く
    if client::caller_session().is_some() {
        let named = ticket.is_some();
        match client::request(sock, Op::Here { ticket }).await {
            Ok((res, _)) => {
                // 本体は、タスクを2つ持つときだけ一言を返す。シェルが元のフォルダに戻っていることがあるので、ID も求める
                // (ID を指せば、フォルダと食い違うときに本体が断る)
                if let (true, false, Some(h)) = (sure, named, &res.hint) {
                    bail!(
                        "タスクを2つ持っているあいだは、この頼みはタスクの ID を指す(いまいるフォルダからだと、{}ことになる)",
                        visible(&h.replace("のこととして扱った", "のこととして扱う"))
                    );
                }
                print_link(&res, None);
                if let Some(t) = res.tasks.and_then(|v| v.into_iter().next()) {
                    return Ok(t.id);
                }
            }
            // 前の版の本体は、この頼みを知らない
            Err(e) if format!("{e:#}").starts_with("頼みが読めない") => {}
            Err(e) => return Err(e),
        }
    }
    let env = std::env::var(garenne::task::TASK_ENV).ok().filter(|s| !s.is_empty());
    env.with_context(|| format!("タスクの ID を指す(タスクの中のセッションなら {} から取る)", garenne::task::TASK_ENV))
}

/// どのチケットのものかを付けられなかったことを出す。`wanted` は、指したチケット(前の版の本体は、読み飛ばして成功を返す)
pub(crate) fn print_link(res: &garenne::proto::Response, wanted: Option<&str>) {
    if let Some(id) = wanted.filter(|id| !client::ticket_recorded(res, id)) {
        eprintln!(
            "garenne: 頼んだことは済んだが、チケット {} のものだとは記録されていない(動いている本体が前の版)。本体を新しくしてから頼んだものに付く",
            visible(id)
        );
    }
    if let Some(h) = &res.hint {
        eprintln!("garenne: {}", visible(h));
    }
}

pub(crate) async fn task_act(
    sock: &std::path::Path,
    id: String,
    act: garenne::proto::TaskAct,
) -> Result<garenne::task::TaskRec> {
    use garenne::proto::TaskAct;
    let wanted = match &act {
        TaskAct::Plan { ticket, .. } | TaskAct::FlowStart { ticket, .. } => ticket.clone(),
        _ => None,
    };
    let (res, _) = client::request(sock, Op::TaskAct { id, act }).await?;
    print_link(&res, wanted.as_deref());
    res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")
}

pub(crate) fn print_asks(asks: &[garenne::ask::Ask]) {
    for a in asks {
        let title = a.title.as_ref().map(|t| format!("「{}」", visible(t))).unwrap_or_default();
        let from = a.from.as_ref().map(|f| format!("({f} から)")).unwrap_or_default();
        println!("{}\t{}{title}{from}", a.id, visible(&a.question));
        for l in a.brief.as_ref().or(a.background.as_ref()).iter().flat_map(|b| b.lines()) {
            println!("  {}", visible(l));
        }
        if let Some(d) = &a.detail {
            println!("  くわしく:");
            d.lines().for_each(|l| println!("    {}", visible(l)));
        }
        if a.human {
            println!("  人が決める(画面で答えるか、人に言われたことを --human に添えて答える)");
        }
        if a.stuck {
            println!("  タスクリードだけでは片付かないので、人にも出している(直せたら、タスクリードも答えられる)");
        }
        for c in &a.choices {
            let text = c.text.as_ref().map(|t| format!(" <{}>", visible(t))).unwrap_or_default();
            let human = if a.needs_human(&c.key) && !a.human { "(人が決める。--human が要る)" } else { "" };
            let effect = c.effect.as_ref().map(|e| format!(":{}", visible(e))).unwrap_or_default();
            println!("  - {}{text}\t{}{effect}{human}", c.key, visible(&c.label));
        }
    }
}

/// 本体が立てたセッションの持ち手につなぎ、離れるか終わるまで待つ。終わったら、その終了コードで終わる
pub(crate) async fn attach_to(sock: &std::path::Path, id: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let look = async || {
        let (res, _) = client::request(sock, Op::Sessions).await?;
        anyhow::Ok(res.sessions.unwrap_or_default().into_iter().find(|s| s.rec.id == id))
    };
    let s = look().await?.with_context(|| format!("本体が立てたセッションに無い: {id}"))?;
    if s.rec.pane {
        bail!("{id} はシェルのペインで立てたエージェント。そのペインで使う(シェルの持ち手に二重につながないように)");
    }
    if let Some(code) = garenne_pty::client::attach(std::path::Path::new(&s.rec.pty_sock), &s.rec.pty).await? {
        // 起動し直したのなら、新しいほうにつなぎ直す
        loop {
            match look().await.ok().flatten() {
                Some(n) if n.rec.pty != s.rec.pty => break,
                Some(n) if n.relaunching => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                _ => std::process::exit(code as i32),
            }
        }
        // 自分を起動し直す(前のつなぎの、入力を読むスレッドが残っていて、次に打ったものを取ってしまうので)
        print!("\x1bc");
        std::io::Write::flush(&mut std::io::stdout())?;
        let e = std::process::Command::new(std::env::current_exe()?).args(["attach", id]).exec();
        return Err(e).context("つなぎ直せない");
    }
    Ok(())
}
