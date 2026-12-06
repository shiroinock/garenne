//! シェルのペインで人が立てるエージェントのラッパー(設計の文書の「5. 画面」の「エージェントを見つけて、役を付ける」)。
//!
//! 画面はシェルのペインの `PATH` の先頭に、`claude`・`codex` のラッパーを置いたフォルダを置く。ラッパーは
//! `garenne wrap <エージェント> <引数…>` を呼び、ここで次のことをする。
//!
//! - garenne のペインの外(持ち手のセッションの ID `GARENNE_PTY_SESSION` が無い)なら、本物をそのまま立てる。
//! - garenne が立てたエージェントの中(`GARENNE_AGENT` がある)なら、ID をもらわずに本物へ渡す。外のエージェントの
//!   ID と状態の印は外す(入れ子のエージェントが、外のエージェントの知らせを読んだり、状態を書き換えたりしないように)。
//! - それ以外は、本体に届け出て(`Adopt`)ID と状態の印をもらい、garenne の mod や hook を付けて本物を立てる。
//!   本物が終わったら本体に知らせ(`Release`)、持ち手のセッション(シェル)から印と状態を外す。
//!
//! 届け出られなければ、知らせを出して本物をそのまま立てる(garenne の不具合で、人がエージェントを使えなくならないように)。

use crate::proto::Op;
use crate::session::{AGENT_ENV, Agent};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

/// 持ち手が子に渡す、自分のセッションの ID
pub const PTY_SESSION_ENV: &str = "GARENNE_PTY_SESSION";
/// ラッパーを置いたフォルダ(本物を探すとき、ここを飛ばす)
pub const WRAP_DIR_ENV: &str = "GARENNE_WRAP_DIR";
/// zsh の ZDOTDIR を、garenne のものに差し替える前の値
const ZDOTDIR_ORIG_ENV: &str = "GARENNE_ZDOTDIR_ORIG";

const AGENTS: [Agent; 2] = [Agent::Claude, Agent::Codex];

fn runnable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `PATH` から本物を探す。ラッパーのフォルダと、ラッパーそのものを指すものは飛ばす
pub fn find_real(name: &str, path: &str, wrap_dir: Option<&Path>) -> Option<PathBuf> {
    let wrap = wrap_dir.and_then(|d| d.canonicalize().ok());
    path.split(':').filter(|d| d.starts_with('/')).find_map(|d| {
        let dir = Path::new(d);
        if wrap.is_some() && dir.canonicalize().ok() == wrap {
            return None;
        }
        let p = dir.join(name);
        if !runnable(&p) {
            return None;
        }
        if let Some(w) = &wrap
            && p.canonicalize().is_ok_and(|c| c.parent() == Some(w.as_path()))
        {
            return None;
        }
        Some(p)
    })
}

/// 画面がシェルのペインを立てる前に呼ぶ:ラッパーと zsh の読み込みの仕掛けを `<データの置き場>/wrap` に書き、
/// シェルに渡す環境(差し替えるものだけ)を返す
pub fn setup(data: &Path, exe: &Path) -> Result<BTreeMap<String, String>> {
    let root = data.join("wrap");
    let bin = root.join("bin");
    let zsh = root.join("zsh");
    for d in [&root, &bin, &zsh] {
        garenne_pty::create_private_dir(d)?;
    }
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let exe_s = exe.to_str().context("garenne の場所が UTF-8 でない")?;
    for a in AGENTS {
        let script = format!(
            "#!/bin/sh\n# garenne のラッパー(garenne が書く。手で変えても、画面を立てるたびに書き直す)\nexec {} wrap {} \"$@\"\n",
            sh_quote(exe_s),
            a.name()
        );
        write_if_changed(&bin.join(a.name()), &script, 0o755)?;
    }
    write_if_changed(&zsh.join(".zshenv"), ZSHENV, 0o644)?;
    let bin_s = bin.to_str().context("データの置き場が UTF-8 でない")?.to_string();
    let mut env = BTreeMap::new();
    env.insert(WRAP_DIR_ENV.into(), bin_s.clone());
    let path = std::env::var("PATH").unwrap_or_default();
    let rest: Vec<&str> = path.split(':').filter(|p| !p.is_empty() && *p != bin_s).collect();
    env.insert("PATH".into(), std::iter::once(bin_s.as_str()).chain(rest).collect::<Vec<_>>().join(":"));
    // zsh は rc で PATH を並べ直すことが多いので、ZDOTDIR を差し替えて、最初のプロンプトの前にラッパーを先頭に戻す
    if let Ok(orig) = std::env::var("ZDOTDIR") {
        env.insert(ZDOTDIR_ORIG_ENV.into(), orig);
    }
    env.insert("ZDOTDIR".into(), zsh.to_str().context("データの置き場が UTF-8 でない")?.into());
    Ok(env)
}

/// zsh の読み込みの仕掛け。ユーザーの ZDOTDIR に戻してからユーザーの .zshenv を読み、最初のプロンプトの前に1度だけ、
/// ラッパーのフォルダを PATH の先頭に戻す(ユーザーの .zprofile や .zshrc が PATH を並べ直しても、ラッパーが先に来るように)
const ZSHENV: &str = r#"# garenne が書く。画面を立てるたびに書き直す
if [[ -n ${GARENNE_ZDOTDIR_ORIG+x} ]]; then
  ZDOTDIR=$GARENNE_ZDOTDIR_ORIG
else
  unset ZDOTDIR
fi
unset GARENNE_ZDOTDIR_ORIG
[[ -r ${ZDOTDIR:-$HOME}/.zshenv ]] && source ${ZDOTDIR:-$HOME}/.zshenv
if [[ -o interactive && -n $GARENNE_WRAP_DIR ]]; then
  _garenne_wrap_path() {
    path=("$GARENNE_WRAP_DIR" ${path:#$GARENNE_WRAP_DIR})
    precmd_functions=(${precmd_functions:#_garenne_wrap_path})
    unfunction _garenne_wrap_path
  }
  precmd_functions+=(_garenne_wrap_path)
fi
"#;

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn write_if_changed(p: &Path, body: &str, mode: u32) -> Result<()> {
    if std::fs::read_to_string(p).ok().as_deref() == Some(body)
        && std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o777 == mode)
    {
        return Ok(());
    }
    let tmp = p.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, body)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, p).with_context(|| format!("書けない: {}", p.display()))?;
    Ok(())
}

/// 本物を、この環境の手直しだけして立て直す(戻らない)
fn exec_plain(real: &Path, args: &[String], remove: &[&str]) -> ! {
    let mut cmd = std::process::Command::new(real);
    cmd.args(args);
    for k in remove {
        cmd.env_remove(k);
    }
    let e = cmd.exec();
    eprintln!("garenne: {} を立てられない: {e}", real.display());
    std::process::exit(127);
}

/// `garenne wrap <エージェント> <引数…>`。戻らない
pub fn run(agent: &str, args: &[String], sock: &Path, data: &Path) -> ! {
    let Some(agent) = AGENTS.into_iter().find(|a| a.name() == agent) else {
        eprintln!("garenne: 知らないエージェント: {agent}");
        std::process::exit(2);
    };
    let wrap_dir = std::env::var_os(WRAP_DIR_ENV).map(PathBuf::from);
    let Some(real) = find_real(agent.name(), &std::env::var("PATH").unwrap_or_default(), wrap_dir.as_deref()) else {
        eprintln!("garenne: 本物の {} が PATH に見つからない", agent.name());
        std::process::exit(127);
    };
    if std::env::var_os(AGENT_ENV).is_some() {
        exec_plain(&real, args, &[crate::SESSION_ENV, "GARENNE_STATUS_TOKEN"]);
    }
    let Some(pty) = std::env::var(PTY_SESSION_ENV).ok().filter(|s| !s.is_empty()) else {
        exec_plain(&real, args, &[]);
    };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(_) => exec_plain(&real, args, &[]),
    };
    let adopted = rt.block_on(adopt(agent, &pty, sock, data));
    let (id, token, extra) = match adopted {
        Ok(v) => v,
        Err(e) => {
            eprintln!("garenne: 本体に届け出られないので、garenne につながずに立てる: {e:#}");
            exec_plain(&real, args, &[]);
        }
    };
    let code = match launch(&real, &extra, args, &id, &token, sock, data) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("garenne: {e:#}");
            127
        }
    };
    if let Err(e) = rt.block_on(crate::client::request_as(sock, Some(id.clone()), Op::Release)) {
        eprintln!("garenne: 終わったことを本体に知らせられない({id}): {e:#}");
    }
    std::process::exit(code);
}

async fn adopt(agent: Agent, pty: &str, sock: &Path, data: &Path) -> Result<(String, String, Vec<String>)> {
    let cwd = std::env::current_dir()?
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
    crate::client::ensure_server(sock, data).await?;
    let pty_sock = garenne_pty::socket_path()
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("持ち手のソケットの場所が UTF-8 でない"))?;
    let codex_home = crate::session::codex_home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok());
    let (res, _) =
        crate::client::request_as(sock, None, Op::Adopt { agent, pty: pty.into(), pty_sock, cwd, codex_home }).await?;
    match (res.session, res.token, res.args) {
        (Some(id), Some(t), Some(a)) => Ok((id, t, a)),
        _ => bail!("本体の答えが足りない"),
    }
}

/// 本物を子として立て、終わるのを待って終了コードを返す
fn launch(
    real: &Path,
    extra: &[String],
    args: &[String],
    id: &str,
    token: &str,
    sock: &Path,
    data: &Path,
) -> Result<i32> {
    let exe = std::env::current_exe()?;
    let bin = crate::session::garenne_bin_dir(data, &exe)?;
    let mut cmd = std::process::Command::new(real);
    cmd.args(extra).args(args);
    cmd.env(crate::SESSION_ENV, id)
        .env("GARENNE_STATUS_TOKEN", token)
        .env(AGENT_ENV, "1")
        .env("GARENNE_BIN", &exe)
        .env("GARENNE_CORE_SOCK", sock)
        .env("GARENNE_DATA_DIR", data);
    // 声かけのとおり `garenne inbox` と打てば、この garenne が走るよう、PATH の先頭に置く
    let path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{}:{path}", bin.display()));
    // 端末からのシグナル(Ctrl+C など)は、同じプロセスグループの子が自分で受ける。ラッパーは、子が終わるのを
    // 見届けて本体に知らせるまで残る。ほかのプロセスがラッパーに送ったもの(`kill -HUP <ラッパー>`)は子に回す。
    // 立てるあいだはシグナルを止めておき(立てる途中で受けてラッパーだけが終わらないように)、子では戻す
    let sigs = [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTERM];
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    let mut old: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        for s in sigs {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
        let old_c = old;
        cmd.pre_exec(move || {
            libc::pthread_sigmask(libc::SIG_SETMASK, &old_c, std::ptr::null_mut());
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    if let Ok(c) = &spawned {
        CHILD.store(c.id() as i32, std::sync::atomic::Ordering::SeqCst);
        unsafe {
            for s in sigs {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = forward as *const () as usize;
                sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
                libc::sigemptyset(&mut sa.sa_mask);
                libc::sigaction(s, &sa, std::ptr::null_mut());
            }
        }
    }
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
    }
    let mut child = spawned.with_context(|| format!("{} を立てられない", real.display()))?;
    let st = child.wait()?;
    use std::os::unix::process::ExitStatusExt;
    Ok(st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)))
}

/// 立てた子の PID(シグナルを回す先)
static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// ほかのプロセスが送ったシグナルを子に回す。端末が送ったもの(送り手の PID が 0)は、子も同じものを受けているので
/// 回さない(Ctrl+C が子に2回届かないように)
extern "C" fn forward(sig: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    let child = CHILD.load(std::sync::atomic::Ordering::SeqCst);
    let sender = if info.is_null() { 0 } else { unsafe { (*info).si_pid } };
    if child > 0 && sender != 0 && sender != child {
        unsafe {
            libc::kill(child, sig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_real_skips_wrapper_dir() {
        let t = std::env::temp_dir().join(format!("garenne-wrap-test-{}", std::process::id()));
        let (w, r) = (t.join("wrap"), t.join("real"));
        for d in [&w, &r] {
            std::fs::create_dir_all(d).unwrap();
            let p = d.join("claude");
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:relative:{}", w.display(), r.display());
        assert_eq!(find_real("claude", &path, Some(&w)), Some(r.join("claude")));
        assert_eq!(find_real("claude", &path, None), Some(w.join("claude")));
        assert_eq!(find_real("codex", &path, Some(&w)), None);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn setup_writes_wrappers() {
        let t = std::env::temp_dir().join(format!("garenne-wrap-setup-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let env = setup(&t, Path::new("/bin/echo")).unwrap();
        let bin = t.join("wrap/bin");
        assert_eq!(env[WRAP_DIR_ENV], bin.to_str().unwrap());
        assert!(env["PATH"].starts_with(bin.to_str().unwrap()));
        let s = std::fs::read_to_string(bin.join("claude")).unwrap();
        assert!(s.contains("exec '/bin/echo' wrap claude \"$@\""), "{s}");
        assert!(t.join("wrap/zsh/.zshenv").is_file());
        std::fs::remove_dir_all(&t).unwrap();
    }
}
