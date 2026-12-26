use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use garenne_pty::{client, proto::Op, server, socket_path};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// garenne の PTY の持ち手
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 持ち手を動かす(前に出たまま動く)
    Serve,
    /// セッションを立て、ID を出す。持ち手が動いていなければ立てる
    Spawn {
        #[arg(long)]
        cwd: Option<String>,
        #[arg(trailing_var_arg = true, required = true)]
        cmd: Vec<String>,
    },
    /// セッションの一覧を JSON で出す
    List,
    /// 一覧を見張り、変わるたびに全体を JSON の1行で出す
    Watch,
    /// セッションを止める(止まったものは一覧から外す)
    Kill { id: String },
    /// 手元の端末をセッションにつなぐ
    Attach { id: String },
    /// ID のファイルに書いたセッションが生きていればつなぎ、無ければ立てて ID を書いてからつなぐ
    /// (画面のターミナルが使う。どのセッションが自分のものかを、画面がファイルで覚える)
    Open {
        #[arg(long)]
        id_file: PathBuf,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(trailing_var_arg = true, required = true)]
        cmd: Vec<String>,
    },
}

/// garenne-pty 自身が失敗したときの終了コード(`env`・`timeout` と同じ 125)。attach・open はセッションの終了コードを
/// そのまま返すので、セッションが 1 で終わったのか、持ち手とのつなぎが切れたのかを、呼び手(画面)が見分けられるように
const EXIT_OWN_FAILURE: i32 = 125;

#[tokio::main]
async fn main() {
    // 持ち手(serve)は、出力の先が閉じても動き続ける
    if std::env::args_os().nth(1).is_none_or(|a| a != "serve") {
        garenne_pty::quit_when_stdout_closes();
    }
    if let Err(e) = run().await {
        eprintln!("garenne-pty: {}", garenne_pty::visible(&format!("{e:#}")));
        std::process::exit(EXIT_OWN_FAILURE);
    }
}

/// セッションの終了コードを、呼び手の終了コードにする(分からなければ 0)
fn exit_status(exit: Option<u32>) -> i32 {
    exit.map(|c| c.min(255) as i32).unwrap_or(0)
}

/// 子の環境は、呼んだ人の環境(持ち手を最初に立てた人の環境を受け継がせない)
/// UTF-8 でない変数は渡せない(口は JSON なので)。落とさずに飛ばし、知らせる
fn caller_env() -> std::collections::BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| match (k.into_string(), v.into_string()) {
            (Ok(k), Ok(v)) => Some((k, v)),
            (k, _) => {
                eprintln!(
                    "garenne-pty: UTF-8 でない環境変数は子に渡さない: {}",
                    garenne_pty::visible_line(&k.unwrap_or_else(|k| k.to_string_lossy().into_owned()))
                );
                None
            }
        })
        .collect()
}

/// 作業フォルダの既定は、呼んだ人の作業フォルダ
fn cwd_or_here(cwd: Option<String>) -> Result<Option<String>> {
    // 相対パスは呼んだ人の作業フォルダで解決する(持ち手は / で立つので)
    // 呼んだ人の作業フォルダが消えていたら(消した worktree の中など)、黙って / で立てずに断る
    let here = || std::env::current_dir().map_err(|e| anyhow::anyhow!("今の作業フォルダが分からない(消えた?): {e}"));
    let path = match cwd {
        Some(c) if Path::new(&c).is_relative() => Some(here()?.join(&c)),
        Some(c) => Some(c.into()),
        None => Some(here()?),
    };
    // UTF-8 でないフォルダは口(JSON)で渡せない。化けた名前で立てず、断る
    path.map(|p| {
        p.into_os_string()
            .into_string()
            .map_err(|p| anyhow::anyhow!("UTF-8 でない作業フォルダは渡せない: {}", p.to_string_lossy()))
    })
    .transpose()
}

/// ID のファイルのセッションが生きていればその ID、無ければ立てて ID をファイルに書く。
/// ファイルに鍵をかけてからするので、同時に開いても1つだけ立つ
async fn open_session(sock: &Path, id_file: &Path, cmd: Vec<String>, cwd: Option<String>) -> Result<String> {
    if let Some(dir) = id_file.parent().filter(|d| !d.as_os_str().is_empty()) {
        garenne_pty::create_private_dir(dir)?;
    }
    // リンクはたどらない。自分の持ち物の普通のファイルだけを使う(別の人が置いたリンクの先を書き換えないように)
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(id_file)
        .with_context(|| format!("ID のファイルを開けない(リンクは使えない): {}", id_file.display()))?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::getuid() } {
        anyhow::bail!("ID のファイルが、自分の普通のファイルでない: {}", id_file.display());
    }
    // 鍵は f を閉じるときに外れる
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        anyhow::bail!("ID のファイルに鍵をかけられない: {}", id_file.display());
    }
    let mut saved = String::new();
    f.read_to_string(&mut saved)?;
    let saved = saved.trim();
    if !saved.is_empty() {
        let (res, _) = client::request(sock, Op::List).await?;
        let alive = res.sessions.unwrap_or_default().iter().any(|s| s.id == saved && s.exit.is_none());
        if alive {
            return Ok(saved.to_string());
        }
    }
    let (cols, rows) = client::terminal_size();
    let (res, _) = client::request(
        sock,
        Op::Spawn { cmd, cwd: cwd_or_here(cwd)?, env: Some(caller_env()), cols, rows, status_token: None },
    )
    .await?;
    let id = res.id.context("持ち手が、立てたセッションの ID を返さなかった")?;
    let saved = (|| -> std::io::Result<()> {
        f.set_len(0)?;
        f.rewind()?;
        writeln!(f, "{id}")?;
        f.sync_all()
    })();
    if let Err(e) = saved {
        // 覚えられなかったセッションは、次に開いても見つからず残り続けるので、止めて外す
        let _ = client::request(sock, Op::Kill { id: id.clone() }).await;
        anyhow::bail!("ID のファイルに書けない({}): {e}", id_file.display());
    }
    Ok(id)
}

async fn run() -> Result<()> {
    let path = socket_path();
    match Cli::parse().cmd {
        Cmd::Serve => server::serve(&path).await,
        Cmd::Spawn { cwd, cmd } => {
            client::ensure_server(&path).await?;
            let (cols, rows) = client::terminal_size();
            let (res, _) = client::request(
                &path,
                Op::Spawn { cmd, cwd: cwd_or_here(cwd)?, env: Some(caller_env()), cols, rows, status_token: None },
            )
            .await?;
            println!("{}", res.id.unwrap_or_default());
            Ok(())
        }
        Cmd::List => {
            let (res, _) = client::request(&path, Op::List).await?;
            println!("{}", serde_json::to_string_pretty(&res.sessions.unwrap_or_default())?);
            Ok(())
        }
        Cmd::Watch => {
            let mut w = client::watch(&path).await?;
            let mut out = std::io::stdout();
            while let Some(ev) = w.next().await? {
                // 1行ずつ出し切る(管につないだときも、すぐ読めるように)。読み手が閉じたら黙って終わる
                if writeln!(out, "{}", serde_json::to_string(&ev)?).and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
            Ok(())
        }
        Cmd::Kill { id } => client::request(&path, Op::Kill { id }).await.map(|_| ()),
        Cmd::Attach { id } => {
            let exit = client::attach(&path, &id).await?;
            // stdin を読むスレッドが残るので、ここで終える。セッションの終了コードを自分の終了コードにする
            std::process::exit(exit_status(exit))
        }
        Cmd::Open { id_file, cwd, cmd } => {
            client::ensure_server(&path).await?;
            let id = open_session(&path, &id_file, cmd, cwd).await?;
            let exit = client::attach(&path, &id).await?;
            std::process::exit(exit_status(exit))
        }
    }
}
