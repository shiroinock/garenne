//! 本体が立てたセッションの画面につなぐ。

use anyhow::{Context, Result, bail};
use garenne::client;
use garenne::proto::Op;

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
