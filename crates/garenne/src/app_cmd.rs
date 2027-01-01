//! 画面が呼ぶもの:ペインのシェルの用意と、古いサーバーの入れ替え。

use super::Cmd;
use anyhow::Result;
use garenne::{client, visible};
use std::path::Path;

pub(crate) async fn run(sock: &Path, data: &Path, cmd: &Cmd) -> Result<()> {
    match cmd {
        Cmd::ShellSetup { current } => {
            let exe = std::env::current_exe()?;
            // 今のものにできなくても、ペインのラッパーは用意する(画面は、失敗するとシェルに何も足さないので)
            if *current && let Err(e) = garenne::session::claim_garenne(data, &exe) {
                eprintln!("garenne: この garenne を今のものにできない: {}", visible(&format!("{e:#}")));
            }
            let env = garenne::wrap::setup(data, &exe)?;
            println!("{}", serde_json::to_string(&env)?);
            Ok(())
        }
        Cmd::RestartStaleCore { newer_too } => {
            // 画面は裏で呼んで答えを見ないので、失敗したら本体の記録(`<ソケット>.log`)にも書き残す
            let done = client::restart_stale_server(sock, data, *newer_too).await;
            // 前の版に戻すときは、黙って何もしないで終わると、戻したつもりで元の本体が動き続ける
            let done = match done {
                Ok(false) if *newer_too => client::runs_current(sock, data).await.map(|_| false),
                d => d,
            };
            match done {
                Ok(true) => {
                    println!("立て直した");
                    Ok(())
                }
                Ok(false) => Ok(()),
                Err(e) => {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut log = sock.as_os_str().to_owned();
                    log.push(".log");
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .append(true)
                        .custom_flags(libc::O_NOFOLLOW)
                        .open(std::path::PathBuf::from(log))
                    {
                        let _ = writeln!(f, "garenne: 前の版の本体を入れ替えられなかった: {e:#}");
                    }
                    Err(e)
                }
            }
        }
        _ => unreachable!(),
    }
}
