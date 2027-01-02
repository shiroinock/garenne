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
//!
//! 人が役の付け替えで立て直しを頼むと(レビューの役の、読むだけの道具の縛りを付ける・外す)、本体がラッパーに
//! SIGUSR1 を送る。ラッパーは本物に SIGTERM を送って止め、本体から立て直す引数(同じ会話の resume と道具の縛り)を
//! もらって、同じ ID のまま本物を立て直す。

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
/// ペインで garenne を打てるように、画面の garenne を呼ぶ台本を置くフォルダ(画面の garenne ごと)
pub const CLI_DIR_ENV: &str = "GARENNE_CLI_DIR";
/// 持ち手のセッションの端末の名前(持ち手が子に渡す)
pub const PTY_TTY_ENV: &str = "GARENNE_PTY_TTY";
/// zsh の ZDOTDIR を、garenne のものに差し替える前の値
const ZDOTDIR_ORIG_ENV: &str = "GARENNE_ZDOTDIR_ORIG";

const AGENTS: [Agent; 2] = [Agent::Claude, Agent::Codex];

fn runnable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `PATH` から本物を探す。ラッパーのフォルダ(`wrap_dirs` のどれか)と、ラッパーそのものを指すものは飛ばす
pub fn find_real(name: &str, path: &str, wrap_dirs: &[PathBuf]) -> Option<PathBuf> {
    let wraps: Vec<PathBuf> = wrap_dirs.iter().filter_map(|d| d.canonicalize().ok()).collect();
    let is_wrap = |d: Option<PathBuf>| d.is_some_and(|d| wraps.contains(&d));
    // 相対の項目(空は今のフォルダ)も、シェルと同じく今のフォルダから引く(node_modules/.bin など)
    path.split(':').find_map(|d| {
        let dir = Path::new(if d.is_empty() { "." } else { d });
        if is_wrap(dir.canonicalize().ok()) {
            return None;
        }
        let p = dir.join(name);
        if !runnable(&p) || is_wrap(p.canonicalize().ok().and_then(|c| c.parent().map(Path::to_path_buf))) {
            return None;
        }
        Some(p)
    })
}

/// garenne につながずに立てる引数か(版や使い方を見る、1回で終わる実行、ログインする、設定を変える、など。
/// セッションにならない)。サブコマンドは、先に置いた全体のオプションを値ごと飛ばして見る
fn non_session(agent: Agent, args: &[String]) -> bool {
    let (subs, with_value, print): (&[&str], &[&str], &[&str]) = match agent {
        Agent::Claude => (
            &["mcp", "config", "update", "doctor", "install", "migrate-installer", "setup-token", "plugin", "auth"],
            &[
                "--model",
                "--effort",
                "--settings",
                "--plugin-dir",
                "--add-dir",
                "--permission-mode",
                "--resume",
                "-r",
                "--session-id",
                "--agents",
                "--mcp-config",
                "--allowedTools",
                "--disallowedTools",
                "--tools",
                "--append-system-prompt",
                "--system-prompt",
                "--output-format",
                "--input-format",
                "--fallback-model",
            ],
            &["-p", "--print"],
        ),
        Agent::Codex => (
            &[
                "exec",
                "e",
                "review",
                "login",
                "logout",
                "mcp",
                "mcp-server",
                "app-server",
                "completion",
                "apply",
                "sandbox",
                "debug",
                "features",
                "help",
                "cloud",
            ],
            &[
                "-c",
                "--config",
                "-m",
                "--model",
                "-p",
                "--profile",
                "-C",
                "--cd",
                "-s",
                "--sandbox",
                "-a",
                "--ask-for-approval",
                "-i",
                "--image",
                "--enable",
                "--disable",
                "--add-dir",
            ],
            &[],
        ),
    };
    let flags = ["--version", "-v", "-V", "--help", "-h"];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.as_str();
        if a == "--" {
            return false;
        }
        if flags.contains(&a) || print.contains(&a) {
            return true;
        }
        if with_value.contains(&a) {
            it.next();
        } else if !a.starts_with('-') {
            return subs.contains(&a);
        }
    }
    false
}

/// resume で立て直す会話の ID(`claude --resume <ID>`・`claude -r <ID>`・`claude --resume=<ID>`・
/// `codex resume <ID>`)。ID を選ぶ画面を開くもの(`--resume` だけ、`codex resume --last` など)は分からないので無い
pub fn resume_target(agent: Agent, args: &[String]) -> Option<String> {
    let id = |v: &str| (!v.is_empty() && !v.starts_with('-')).then(|| v.to_string());
    match agent {
        Agent::Claude => {
            // 分かれた会話(--fork-session)は、新しい会話なので引き継がない
            if args.iter().take_while(|a| *a != "--").any(|a| a == "--fork-session") {
                return None;
            }
            let mut it = args.iter();
            while let Some(a) = it.next() {
                if a == "--" {
                    return None;
                }
                if let Some(v) = a.strip_prefix("--resume=") {
                    return id(v);
                }
                if a == "--resume" || a == "-r" {
                    return it.next().and_then(|v| id(v));
                }
            }
            None
        }
        Agent::Codex => {
            // サブコマンドの前の全体のオプションは、値ごと飛ばす(non_session と同じ)
            let with_value = ["-c", "--config", "-m", "--model", "-p", "--profile", "-C", "--cd", "-s", "--sandbox"];
            let with_value = [&with_value[..], &["-a", "--ask-for-approval", "-i", "--image", "--enable", "--disable"]];
            let with_value: Vec<&str> = with_value.concat();
            let mut it = args.iter();
            while let Some(a) = it.next() {
                let a = a.as_str();
                if a == "--" {
                    return None;
                }
                if with_value.contains(&a) || a == "--add-dir" {
                    it.next();
                } else if !a.starts_with('-') {
                    if a != "resume" {
                        return None;
                    }
                    // resume のあとの最初の位置引数が ID(値を取るオプションは値ごと飛ばす。--last のときは ID が無い)
                    while let Some(b) = it.next() {
                        let b = b.as_str();
                        if b == "--last" || b == "--" {
                            return None;
                        }
                        if with_value.contains(&b) || b == "--add-dir" {
                            it.next();
                        } else if !b.starts_with('-') {
                            return id(b);
                        }
                    }
                    return None;
                }
            }
            None
        }
    }
}

/// Codex の設定に、ユーザー自身の hook があるか(garenne の hook を `-c` で渡すと、同じ出来事の hook と信頼の
/// 記録を置き換えてしまうので、あればつながない)
fn codex_has_hooks() -> bool {
    let Some(home) = crate::session::codex_home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok()) else {
        return false;
    };
    std::fs::read_to_string(Path::new(&home).join("config.toml")).is_ok_and(|c| {
        // 表の見出し(`[hooks]`・`[profiles.x.hooks]`)や、点でつないだ鍵(`profiles.x.hooks = …`)のどこかに hooks が
        // あれば、あるとみなす(多めに見る。取りこぼすと、ユーザーの hook を黙って置き換えてしまうので)
        c.lines().map(str::trim_start).filter(|l| !l.starts_with('#')).any(|l| {
            let key = l.split(['=', ']']).next().unwrap_or("");
            key.trim_start_matches('[').split('.').any(|seg| seg.trim().trim_matches('"') == "hooks")
        })
    })
}

/// 画面がシェルのペインを立てる前に呼ぶ:ラッパーと zsh の読み込みの仕掛けを `<データの置き場>/wrap` に書き、
/// シェルに渡す環境(差し替えるものだけ)を返す
/// garenne の場所ごとのフォルダの名前(場所の文字の FNV-1a。版をまたいでも同じになるように、自前で計算する)
pub(crate) fn exe_key(exe: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in exe.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Nix の wrapProgram が包んだもの(`<bin>/.garenne-wrapped`)なら、包んだ側(`<bin>/garenne`)を返す(包んだ側が足す
/// PATH の git・gh などを、ラッパーから呼んだときにも受け継ぐように)。そうでなければ、そのまま
pub(crate) fn nix_wrapper(exe: &Path) -> std::path::PathBuf {
    let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if let Some(inner) = name.strip_prefix('.').and_then(|n| n.strip_suffix("-wrapped"))
        && let Some(dir) = exe.parent()
    {
        let outer = dir.join(inner);
        if outer.is_file() {
            return outer;
        }
    }
    exe.to_path_buf()
}

pub fn setup(data: &Path, exe: &Path) -> Result<BTreeMap<String, String>> {
    let root = data.join("wrap");
    let bin = root.join("bin");
    let zsh = root.join("zsh");
    for d in [&root, &bin, &zsh] {
        garenne_pty::create_private_dir(d)?;
    }
    let exe = nix_wrapper(&exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf()));
    let exe_s = exe.to_str().context("garenne の場所が UTF-8 でない")?;
    for a in AGENTS {
        // garenne が見つからない(更新して古い版を消した、など)ときは、ラッパーのフォルダを PATH から外して本物を立てる
        let script = format!(
            "#!/bin/sh\n# garenne のラッパー(garenne が書く。手で変えても、画面を立てるたびに書き直す)\n\
             g={}\nif [ -x \"$g\" ]; then exec \"$g\" wrap {name} \"$@\"; fi\n\
             if [ -n \"$GARENNE_WRAP_FALLBACK\" ]; then echo \"garenne: 本物の {name} が見つからない\" >&2; exit 127; fi\n\
             GARENNE_WRAP_FALLBACK=1; export GARENNE_WRAP_FALLBACK\n\
             d={}\nPATH=$(printf '%s' \"$PATH\" | tr ':' '\\n' | grep -vxF \"$d\" | paste -sd: -)\nexport PATH\nexec {name} \"$@\"\n",
            sh_quote(exe_s),
            sh_quote(bin.to_str().context("データの置き場が UTF-8 でない")?),
            name = a.name()
        );
        write_if_changed(&bin.join(a.name()), &script, 0o755)?;
    }
    // garenne 自身も置く(人がシェルのペインで garenne を打てるように。画面が使っているのと同じもの)。画面の
    // garenne ごとのフォルダに置く(ペインの中から立てた開発版の画面が、ほかの画面のペインの garenne を差し替えないように)
    let cli = root.join("cli").join(exe_key(exe_s));
    garenne_pty::create_private_dir(&root.join("cli"))?;
    garenne_pty::create_private_dir(&cli)?;
    let me = format!(
        "#!/bin/sh\n# garenne の CLI(garenne が書く。手で変えても、画面を立てるたびに書き直す)\n\
         g={}\nif [ -x \"$g\" ]; then exec \"$g\" \"$@\"; fi\n\
         echo \"garenne: $g が無い(更新して古い版が消えた?)。画面を立て直す\" >&2\nexit 127\n",
        sh_quote(exe_s)
    );
    write_if_changed(&cli.join("garenne"), &me, 0o755)?;
    write_if_changed(&zsh.join(".zshenv"), ZSHENV, 0o644)?;
    let bin_s = bin.to_str().context("データの置き場が UTF-8 でない")?.to_string();
    let mut env = BTreeMap::new();
    env.insert(WRAP_DIR_ENV.into(), bin_s.clone());
    let node = std::env::var("NODE_OPTIONS").ok();
    let moz = std::env::var_os("MOZ_HEADLESS").is_some();
    let (path, cleaned) = crate::windows::for_people(&std::env::var("PATH").unwrap_or_default(), node.as_deref(), moz);
    env.extend(cleaned.into_iter().map(|(k, v)| (k.to_string(), v)));
    let rest: Vec<&str> = path.split(':').filter(|p| !p.is_empty() && *p != bin_s).collect();
    let cli_s = cli.to_str().context("データの置き場が UTF-8 でない")?.to_string();
    env.insert(CLI_DIR_ENV.into(), cli_s.clone());
    let rest: Vec<&str> = rest.into_iter().filter(|p| *p != cli_s).collect();
    env.insert("PATH".into(), [bin_s.as_str(), cli_s.as_str()].into_iter().chain(rest).collect::<Vec<_>>().join(":"));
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
    path=("$GARENNE_WRAP_DIR" ${GARENNE_CLI_DIR:+"$GARENNE_CLI_DIR"} ${${path:#$GARENNE_WRAP_DIR}:#$GARENNE_CLI_DIR})
    precmd_functions=(${precmd_functions:#_garenne_wrap_path})
    unfunction _garenne_wrap_path
  }
  precmd_functions+=(_garenne_wrap_path)
fi
"#;

pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub(crate) fn write_if_changed(p: &Path, body: &str, mode: u32) -> Result<()> {
    if std::fs::read_to_string(p).ok().as_deref() == Some(body)
        && std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o777 == mode)
    {
        return Ok(());
    }
    // 同じプロセスの中で同時に書いても、ぶつからない名前にする
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = p.with_extension(format!("tmp{}-{n}", std::process::id()));
    std::fs::write(&tmp, body)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    crate::discard::swap(&tmp, p).with_context(|| format!("書けない: {}", p.display()))?;
    Ok(())
}

/// 本物を、この環境の手直しだけして立て直す(戻らない)
fn exec_plain(real: &Path, args: &[std::ffi::OsString], remove: &[&str]) -> ! {
    let mut cmd = std::process::Command::new(real);
    cmd.args(args);
    for k in remove {
        cmd.env_remove(k);
    }
    let e = cmd.exec();
    eprintln!("garenne: {} を立てられない: {e}", crate::visible_line(&real.display().to_string()));
    std::process::exit(127);
}

/// 端末に出すエラーの文(制御文字は見える形にする)
fn shown(e: &anyhow::Error) -> String {
    crate::visible(&format!("{e:#}"))
}

/// `garenne wrap <エージェント> <引数…>`。戻らない
pub fn run(agent: &str, args: &[std::ffi::OsString], sock: &Path, data: &Path) -> ! {
    let Some(agent) = AGENTS.into_iter().find(|a| a.name() == agent) else {
        eprintln!("garenne: 知らないエージェント: {agent}");
        std::process::exit(2);
    };
    // 環境からラッパーのフォルダが落ちていても(エージェントが環境を絞ったときなど)、自分を本物と取り違えないよう、
    // 既定の置き場も飛ばす
    let mut wrap_dirs = vec![data.join("wrap/bin")];
    wrap_dirs.extend(std::env::var_os(WRAP_DIR_ENV).map(PathBuf::from));
    let Some(real) = find_real(agent.name(), &std::env::var("PATH").unwrap_or_default(), &wrap_dirs) else {
        eprintln!("garenne: 本物の {} が PATH に見つからない", agent.name());
        std::process::exit(127);
    };
    if std::env::var_os(AGENT_ENV).is_some() {
        exec_plain(&real, args, &[crate::SESSION_ENV, "GARENNE_STATUS_TOKEN"]);
    }
    let Some(pty) = std::env::var(PTY_SESSION_ENV).ok().filter(|s| !s.is_empty()) else {
        exec_plain(&real, args, &[]);
    };
    // 自分の端末が、そのセッションの端末であること(tmux などで別の端末に移ったものは、印を受け継いだだけ)
    if !own_tty(std::env::var(PTY_TTY_ENV).ok().as_deref()) {
        exec_plain(&real, args, &[]);
    }
    // 人が端末で使うもの(入出力が端末)だけをつなぐ。版を見る・ログインするなど、セッションにならないものはつながない
    let tty = unsafe { libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1 };
    let lossy: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if !tty || non_session(agent, &lossy) {
        exec_plain(&real, args, &[]);
    }
    if crate::environment::elsewhere(agent, &lossy) {
        eprintln!("garenne: クラウドのセッションなので、garenne につながずに始める(一覧には出ず、通知も届かない)");
        exec_plain(&real, args, &[]);
    }
    if agent == Agent::Codex && codex_has_hooks() {
        eprintln!(
            "garenne: Codex の設定に hook があるので、garenne につながずに立てる(garenne の hook で置き換えてしまうので)"
        );
        exec_plain(&real, args, &[]);
    }
    // 本物の環境に要るものを、届け出の前に用意する(用意できなければ、つながずに本物を立てる)
    let prepared = std::env::current_exe()
        .map_err(anyhow::Error::from)
        .and_then(|exe| Ok((crate::session::garenne_bin_dir(data, &exe)?, exe)));
    let (bin, exe) = match prepared {
        Ok(v) => v,
        Err(e) => {
            eprintln!("garenne: 用意ができないので、garenne につながずに立てる: {}", shown(&e));
            exec_plain(&real, args, &[]);
        }
    };
    // 届け出から本物を立てるまで、シグナルを止めておく(途中で Ctrl+C を受けてラッパーだけが終わり、届け出の印が
    // 残らないように)。非同期の仕掛けのスレッドも、この止め方を受け継ぐ
    let old = block_signals();
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(_) => {
            restore_signals(&old);
            exec_plain(&real, args, &[]);
        }
    };
    // 状態の印はラッパーが作る(届け出の答えが途切れても、自分で持ち手から外せるように)
    let token = match crate::session::status_token() {
        Ok(t) => t,
        Err(_) => {
            restore_signals(&old);
            exec_plain(&real, args, &[]);
        }
    };
    // 立て直しの頼み(SIGUSR1)を受ける仕掛けは、届け出の前に据える(届け出で立て直せると言うので)
    install_relaunch();
    // 本体が答えなくても待ち続けない(本体を立てるところから始まることがあるので、長めにする)
    let resume = resume_target(agent, &lossy);
    let adopted = rt.block_on(within(ADOPT_WAIT, adopt(agent, &pty, &token, sock, data, resume.clone())));
    let (id, extra) = match adopted {
        Ok(Adopted::Opening(id)) => {
            restore_signals(&old);
            eprintln!(
                "garenne: その会話は、{id} で始めているところなので、ここでは始めない。`garenne attach {id}` で開ける"
            );
            std::process::exit(1);
        }
        Ok(Adopted::Joined(id, args)) => (id, args),
        Err(e) => {
            eprintln!("garenne: 本体に届け出られないので、garenne につながずに立てる: {}", shown(&e));
            // 本体が印を付けたあとに答えが途切れたときのために、持ち手から自分の印を外す(付いていなければ何もしない)
            let _ = rt.block_on(within(CLEAR_WAIT, clear_token(&pty, &token)));
            restore_signals(&old);
            exec_plain(&real, args, &[]);
        }
    };
    // 立て直すときに引き継ぐ、人の引数(モデルなど)
    let kept = kept_args(&lossy);
    let (mut extra, mut args, mut old) = (extra, args.to_vec(), old);
    let code = loop {
        // 届け出のあいだに人が Ctrl+C などを押していたら、本物を立てずに終わる(取り消したエージェントを立てないように)
        let code = match pending_signal() {
            Some(sig) => break 128 + sig,
            None => match launch(&real, &extra, &args, &id, &token, sock, data, &exe, &bin, resume.as_deref(), old) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("garenne: {}", shown(&e));
                    break 127;
                }
            },
        };
        // 立て直しの途中の印は、頼みを下ろすより先に立てる(あいだに届いた頼みを落とさないように)
        RELAUNCHING.store(true, std::sync::atomic::Ordering::SeqCst);
        // 立て直すのは、頼みでラッパーが送った SIGTERM で終わったとき(終了コード 143)だけ。人が終えかけたところに
        // 頼みが当たったもの(`/exit` などで 0 で終わる)は、立て直さない
        if !RELAUNCH.swap(false, std::sync::atomic::Ordering::SeqCst) || code != 128 + libc::SIGTERM {
            RELAUNCHING.store(false, std::sync::atomic::Ordering::SeqCst);
            break code;
        }
        // 本体に聞くあいだのシグナルは止めておく(そのあいだに人が Ctrl+C を押したりペインを閉じたりしたら、立て直さない)
        old = block_signals();
        let got = rt.block_on(within(ADOPT_WAIT, async {
            let (res, _) = crate::client::request_as(sock, Some(id.clone()), Op::Relaunch).await?;
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", crate::visible(h));
            }
            res.args.context("本体の答えに引数が無い")
        }));
        if let Some(sig) = pending_signal() {
            RELAUNCHING.store(false, std::sync::atomic::Ordering::SeqCst);
            restore_signals(&old);
            break 128 + sig;
        }
        match got {
            Ok(a) => {
                eprintln!("garenne: {id} を同じ会話で立て直す");
                extra = a;
                args = kept.iter().map(Into::into).collect();
            }
            Err(e) => {
                RELAUNCHING.store(false, std::sync::atomic::Ordering::SeqCst);
                restore_signals(&old);
                eprintln!(
                    "garenne: {id} を立て直せない: {}(会話は残っている。上に出た `claude --resume` で続けられる)",
                    shown(&e)
                );
                break code;
            }
        }
    };
    let quit = crate::session::quit_by_hand(code, told_to_end());
    let released = rt.block_on(within(RELEASE_WAIT, async {
        crate::client::request_as(sock, Some(id.clone()), Op::Release { quit }).await.map(|_| ())
    }));
    if let Err(e) = released {
        eprintln!("garenne: 終わったことを本体に知らせられない({id}): {}", shown(&e));
        // 本体が止まっていても、持ち手からは自分の印を外す(同じペインで次のエージェントを届け出られるように)
        let _ = rt.block_on(within(CLEAR_WAIT, clear_token(&pty, &token)));
    }
    std::process::exit(code);
}

/// 登録を頼んだ答え
enum Adopted {
    /// 登録した:セッションの ID と、エージェントに足す引数
    Joined(String, Vec<String>),
    /// その会話は、`garenne resume` が、このセッションで始めているところ
    Opening(String),
}

async fn adopt(
    agent: Agent,
    pty: &str,
    token: &str,
    sock: &Path,
    data: &Path,
    resume: Option<String>,
) -> Result<Adopted> {
    let cwd = std::env::current_dir()?
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
    crate::client::ensure_server(sock, data).await?;
    let pty_sock = garenne_pty::socket_path()
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("持ち手のソケットの場所が UTF-8 でない"))?;
    // 相対の CODEX_HOME は、ここ(Codex が立つ作業フォルダ)から引いて比べる(本体は / で動くので)
    let codex_home = crate::session::codex_home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok())
        .map(|h| std::path::absolute(&h).map(|p| p.to_string_lossy().into_owned()).unwrap_or(h));
    let (res, _) = crate::client::request_as(
        sock,
        None,
        Op::Adopt {
            agent,
            pty: pty.into(),
            pty_sock,
            cwd,
            codex_home,
            token: token.into(),
            wrapper_pid: Some(std::process::id()),
            resume,
            relaunch: true,
        },
    )
    .await?;
    if let Some(id) = res.opening {
        return Ok(Adopted::Opening(id));
    }
    // 前の ID を引き継いだら、人に知らせる(役と、済んでいない知らせが続くことが分かるように)
    if res.resumed
        && let Some(id) = &res.session
    {
        let role = res.role.map(|r| format!("、役 {}", r.name())).unwrap_or_default();
        eprintln!("garenne: 前の {id} を引き継いだ{role}");
    }
    if let Some(h) = &res.hint {
        eprintln!("garenne: {}", crate::visible(h));
    }
    match (res.session, res.args) {
        (Some(id), Some(a)) => Ok(Adopted::Joined(id, a)),
        _ => bail!("本体の答えが足りない"),
    }
}

/// 本体や持ち手を待つ上限(答えないときに、人のシェルを止めたままにしないように)
const ADOPT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
const CLEAR_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

async fn within<T>(d: std::time::Duration, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(d, f).await.map_err(|_| anyhow::anyhow!("{} 秒待っても答えが無い", d.as_secs()))?
}

/// 持ち手のセッション `pty` から、自分の付けた印 `token` を外す
async fn clear_token(pty: &str, token: &str) -> Result<()> {
    garenne_pty::client::request(
        &garenne_pty::socket_path(),
        garenne_pty::proto::Op::SetToken { id: pty.into(), token: None, expect: Some(token.into()) },
    )
    .await?;
    Ok(())
}

/// 本物を子として立て、終わるのを待って終了コードを返す
#[allow(clippy::too_many_arguments)]
fn launch(
    real: &Path,
    extra: &[String],
    args: &[std::ffi::OsString],
    id: &str,
    token: &str,
    sock: &Path,
    data: &Path,
    exe: &Path,
    bin: &Path,
    resume: Option<&str>,
    old: libc::sigset_t,
) -> Result<i32> {
    let mut cmd = std::process::Command::new(real);
    cmd.args(extra).args(args);
    cmd.env(crate::SESSION_ENV, id)
        .env("GARENNE_STATUS_TOKEN", token)
        .env(AGENT_ENV, "1")
        .env("GARENNE_BIN", exe)
        .env("GARENNE_CORE_SOCK", sock)
        .env("GARENNE_DATA_DIR", data);
    // garenne が立てた会話の続きなら、同じ一時フォルダを使う。そうでなければ、ほかの会話のものを受け継いでいても渡さない
    // (エージェントが立てた画面のペインなど)
    match crate::claude_tmp::of(id, resume) {
        Some(dir) => _ = cmd.env(crate::claude_tmp::ENV, dir),
        None if std::env::var(crate::claude_tmp::ENV).is_ok_and(|v| crate::claude_tmp::ours(&v)) => {
            cmd.env_remove(crate::claude_tmp::ENV);
        }
        None => {}
    }
    // 声かけのとおり `garenne inbox` と打てば、この garenne が走るよう、PATH の先頭に置く
    let path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{}:{path}", bin.display()));
    cmd.envs(crate::windows::quiet_env(bin, std::env::var("NODE_OPTIONS").ok().as_deref()));
    // 端末からのシグナル(Ctrl+C など)は、同じプロセスグループの子が自分で受ける。ラッパーは、子が終わるのを
    // 見届けて本体に知らせるまで残る。ほかのプロセスがラッパーに送ったもの(`kill -HUP <ラッパー>`)は子に回す。
    // シグナルは届け出の前から止めてある(run)。子では元に戻す
    unsafe {
        let old_c = old;
        cmd.pre_exec(move || {
            libc::pthread_sigmask(libc::SIG_SETMASK, &old_c, std::ptr::null_mut());
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    if let Ok(c) = &spawned {
        let pid = c.id() as i32;
        CHILD.store(pid, std::sync::atomic::Ordering::SeqCst);
        // 止めているあいだ(子を立てる直前など)に届いたものは、子がまだ受けていないので、ここで子に送る。
        // ラッパーに溜まった分は、無視にしてから止めを解いて捨てる(子に2回届かないように)
        let pending: Vec<i32> = SIGS.into_iter().filter(|s| pending_signal_is(*s)).collect();
        // 止めを解く前に受け手を据える(解いた直後に来たものでラッパーだけが終わらないように)
        let install = |s: i32| unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = forward as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(s, &sa, std::ptr::null_mut());
        };
        unsafe {
            for s in SIGS {
                if pending.contains(&s) {
                    libc::signal(s, libc::SIG_IGN);
                } else {
                    install(s);
                }
            }
            restore_signals(&old);
            for s in &pending {
                install(*s);
            }
            for s in pending {
                told(s);
                libc::kill(pid, s);
            }
        }
    } else {
        restore_signals(&old);
    }
    let mut child = spawned.with_context(|| format!("{} を立てられない", real.display()))?;
    // 立てるまでのあいだに、もう一度立て直しを頼まれていたら、立てたものも止めて立て直す(子を立てたので、途中の
    // 印は下ろす。下ろしたあとの頼みは、子に SIGTERM を送る道で受ける)
    RELAUNCHING.store(false, std::sync::atomic::Ordering::SeqCst);
    if RELAUNCH.load(std::sync::atomic::Ordering::SeqCst) {
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
    }
    // 子が終わったのを、回収せずに待つ。回収する前に回し先を外す(回収したあとの PID は使い回されうるので)
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::waitid(libc::P_PID, child.id(), &mut info, libc::WEXITED | libc::WNOWAIT) };
        if r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            break;
        }
    }
    CHILD.store(0, std::sync::atomic::Ordering::SeqCst);
    let st = child.wait()?;
    use std::os::unix::process::ExitStatusExt;
    Ok(st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)))
}

/// ラッパーが本物に回すシグナル
const SIGS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTERM];

/// SIGS を止め、元の止め方を返す
fn block_signals() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in SIGS {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
        old
    }
}

/// 標準入力の端末が `expect`(持ち手のセッションの端末)と同じか。持ち手が名前を渡していなければ、確かめない
fn own_tty(expect: Option<&str>) -> bool {
    let Some(expect) = expect.filter(|e| !e.is_empty()) else { return true };
    let mut buf = [0 as libc::c_char; 256];
    if unsafe { libc::ttyname_r(libc::STDIN_FILENO, buf.as_mut_ptr(), buf.len()) } != 0 {
        return false;
    }
    let mine = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
    mine.to_str().is_ok_and(|m| m == expect)
}

/// 止めているあいだに届いた SIGS のどれか
fn pending_signal() -> Option<i32> {
    SIGS.into_iter().find(|s| pending_signal_is(*s))
}

fn pending_signal_is(sig: i32) -> bool {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigpending(&mut set);
        libc::sigismember(&set, sig) == 1
    }
}

fn restore_signals(old: &libc::sigset_t) {
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, old, std::ptr::null_mut());
    }
}

/// 送り手の PID(libc の siginfo_t は、Linux では関数、macOS では欄)
unsafe fn sender_pid(info: *const libc::siginfo_t) -> libc::pid_t {
    #[cfg(target_os = "linux")]
    unsafe {
        (*info).si_pid()
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        (*info).si_pid
    }
}

/// 本体に立て直しを頼まれた(本物が終わったら、本体から引数をもらって立て直す)
static RELAUNCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 立て直しの途中(前の本物が終わり、次の本物を立てるまで)。このあいだの頼みも受ける(立てたあとに止め直す)
static RELAUNCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// SIGUSR1(本体からの立て直しの頼み)を受ける仕掛けを据える
fn install_relaunch() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_relaunch as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGUSR1, &sa, std::ptr::null_mut());
    }
}

/// 立て直しの頼みを覚え、本物を止める(本物はターンの途中でないことを、本体が確かめてから頼む)
extern "C" fn on_relaunch(_: libc::c_int) {
    // 子がいないとき(人が終えたあと)は受けない(終えたものを立て直さないように)。立て直しの途中なら覚えておき、
    // 次の本物を立てたあとに止め直す
    let child = CHILD.load(std::sync::atomic::Ordering::SeqCst);
    if child > 0 {
        RELAUNCH.store(true, std::sync::atomic::Ordering::SeqCst);
        unsafe {
            libc::kill(child, libc::SIGTERM);
        }
    } else if RELAUNCHING.load(std::sync::atomic::Ordering::SeqCst) {
        RELAUNCH.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 立て直すときに引き継ぐ、人の引数(Claude Code の、モデル・effort・設定・権限のモード・足したフォルダ)。
/// 会話を選ぶもの(`--resume` など)・道具の縛り・最初のプロンプトは引き継がない(本体が立て直す引数で決める)
pub fn kept_args(args: &[String]) -> Vec<String> {
    const VALUE: [&str; 6] = ["--model", "--effort", "--settings", "--add-dir", "--permission-mode", "--mcp-config"];
    const FLAG: [&str; 2] = ["--dangerously-skip-permissions", "--verbose"];
    // 値を取るオプション(引き継がないもの)は、値ごと飛ばす(`--resume` は値を省けるので飛ばさない。値は位置引数として落ちる)
    const SKIP: [&str; 11] = [
        "--session-id",
        "--tools",
        "--allowedTools",
        "--allowed-tools",
        "--disallowedTools",
        "--disallowed-tools",
        "--plugin-dir",
        "--agents",
        "--append-system-prompt",
        "--system-prompt",
        "--fallback-model",
    ];
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            break;
        }
        let name = a.split_once('=').map_or(a.as_str(), |(n, _)| n);
        if VALUE.contains(&name) {
            out.push(a.clone());
            if !a.contains('=')
                && let Some(v) = it.next()
            {
                out.push(v.clone());
            }
        } else if FLAG.contains(&a.as_str()) {
            out.push(a.clone());
        } else if SKIP.contains(&a.as_str()) {
            it.next();
        }
        // ほかのオプションと位置引数(最初のプロンプト、--resume の値)は落とす
    }
    out
}

/// 起動し直すと外れる、人の付けたオプションの名前([`kept_args`] が引き継がないもの)。会話を選ぶものと最初のプロンプトは数えない
pub fn lost_args(args: &[String]) -> Vec<String> {
    const TALK: [&str; 6] = ["--resume", "-r", "--continue", "-c", "--session-id", "--fork-session"];
    let args: Vec<String> = args.iter().take_while(|a| *a != "--").cloned().collect();
    let kept = kept_args(&args);
    let name = |a: &str| a.split_once('=').map_or(a, |(n, _)| n).to_string();
    let named = args.iter().filter(|a| a.starts_with('-') && !kept.contains(a)).map(|a| name(a));
    let mut out: Vec<String> = named.filter(|n| !TALK.contains(&n.as_str())).collect();
    // 値を2つ以上並べられるものは、2つ目からが外れる
    for (i, a) in args.iter().enumerate().filter(|(_, a)| ["--add-dir", "--mcp-config"].contains(&a.as_str())) {
        if args.get(i + 2).is_some_and(|v| !v.is_empty() && !v.starts_with('-')) {
            out.push(a.clone());
        }
    }
    out
}

/// 立てた子の PID(シグナルを回す先)
static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// ラッパーに HUP か TERM が届いた
static TOLD_TO_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 終わるよう言われたか。止めているあいだに届いて、まだ受けていないものも見る(子を始めずに終わるとき)
fn told_to_end() -> bool {
    TOLD_TO_END.load(std::sync::atomic::Ordering::SeqCst)
        || pending_signal_is(libc::SIGHUP)
        || pending_signal_is(libc::SIGTERM)
}

/// ラッパーに届いた `sig` が、終わるよう言うものなら、覚えておく(シグナルの処理の中から呼ぶ)
fn told(sig: libc::c_int) {
    if sig == libc::SIGHUP || sig == libc::SIGTERM {
        TOLD_TO_END.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// ほかのプロセスが送ったシグナルを子に回す。端末が送ったもの(送り手の PID が 0)は、子も同じものを受けているので
/// 回さない(Ctrl+C が子に2回届かないように)。端末が無くなったときの HUP は回す(Linux は、ラッパーにだけ送ることがある)
extern "C" fn forward(sig: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    told(sig);
    let child = CHILD.load(std::sync::atomic::Ordering::SeqCst);
    let sender = if info.is_null() { 0 } else { unsafe { sender_pid(info) } };
    // 同じプロセスグループの送り手(シェルのジョブの制御。`kill -INT %1` など)は、グループごとに送っていて子も
    // 受けているので回さない
    // 親(シェル)の SIGINT・SIGQUIT も回さない(ジョブの制御 `kill -INT %1` はグループごとに送るので、子も受けている。
    // Claude Code は2回の SIGINT で終わるので、重ねない)。HUP・TERM は、親が PID を指して送ったもの(`kill $!`)も
    // 子に届くよう回す(グループごとに送られて2回届いても、終わるだけ)
    let interrupt = sig == libc::SIGINT || sig == libc::SIGQUIT;
    let same_group =
        sender > 0 && unsafe { libc::getpgid(sender) == libc::getpgrp() || (interrupt && sender == libc::getppid()) };
    if child > 0 && (sender != 0 || sig == libc::SIGHUP) && sender != child && !same_group {
        unsafe {
            libc::kill(child, sig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_target_from_args() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = |a: &[&str]| resume_target(Agent::Claude, &v(a));
        let x = |a: &[&str]| resume_target(Agent::Codex, &v(a));
        assert_eq!(c(&["--resume", "abc"]).as_deref(), Some("abc"));
        assert_eq!(c(&["--model", "opus", "-r", "abc"]).as_deref(), Some("abc"));
        assert_eq!(c(&["--resume=abc"]).as_deref(), Some("abc"));
        // 選ぶ画面を開くものは分からない
        assert_eq!(c(&["--resume"]), None);
        assert_eq!(c(&["--resume", "--model", "x"]), None);
        assert_eq!(c(&["--continue"]), None);
        assert_eq!(c(&["--", "--resume", "abc"]), None);
        assert_eq!(c(&["--resume", "abc", "--fork-session"]), None);
        assert_eq!(x(&["resume", "t-1"]).as_deref(), Some("t-1"));
        assert_eq!(x(&["-m", "gpt", "resume", "-c", "k=v", "t-1"]).as_deref(), Some("t-1"));
        assert_eq!(x(&["resume", "--last"]), None);
        assert_eq!(x(&["resume"]), None);
        assert_eq!(x(&["t-1"]), None);
        assert_eq!(x(&["-m", "resume"]), None);
    }

    #[test]
    fn kept_args_keep_model_and_drop_the_rest() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            kept_args(&v(&[
                "--model",
                "opus",
                "--resume",
                "abc",
                "--tools",
                "Bash",
                "--effort=high",
                "--dangerously-skip-permissions",
                "--add-dir",
                "/x",
                "--",
                "--model",
                "y"
            ])),
            v(&["--model", "opus", "--effort=high", "--dangerously-skip-permissions", "--add-dir", "/x"])
        );
        let lost = |a: &[&str]| lost_args(&v(a));
        assert_eq!(lost(&["--model", "opus", "--resume", "abc", "直して", "--", "--tools"]), Vec::<String>::new());
        assert_eq!(
            lost(&["--disallowedTools", "Bash", "--tools=Read", "--new-flag"]),
            ["--disallowedTools", "--tools", "--new-flag"]
        );
        // Linux では、読んだ引数の終わりに、空のものが1つ付く
        assert_eq!(lost(&["--add-dir", "/a", ""]), Vec::<String>::new());
        assert_eq!(lost(&["--add-dir", "/a", "/b", "--mcp-config", "x"]), ["--add-dir"]);
        // 最初のプロンプトや、知らないオプションは引き継がない
        assert_eq!(kept_args(&v(&["直して", "--print-x", "-c"])), Vec::<String>::new());
    }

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
        assert_eq!(find_real("claude", &path, std::slice::from_ref(&w)), Some(r.join("claude")));
        assert_eq!(find_real("claude", &path, &[]), Some(w.join("claude")));
        assert_eq!(find_real("codex", &path, std::slice::from_ref(&w)), None);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn setup_writes_wrappers() {
        let t = std::env::temp_dir().join(format!("garenne-wrap-setup-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        // Linux の Nix のビルドの中には /bin/echo が無いので、引数をそのまま出す台本を置く
        let fake = t.join("fake-garenne");
        std::fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$*\"\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let fake = fake.canonicalize().unwrap();
        let env = setup(&t, &fake).unwrap();
        let bin = t.join("wrap/bin");
        assert_eq!(env[WRAP_DIR_ENV], bin.to_str().unwrap());
        assert!(env["PATH"].starts_with(bin.to_str().unwrap()));
        let s = std::fs::read_to_string(bin.join("claude")).unwrap();
        assert!(s.contains(&format!("g='{}'", fake.display())) && s.contains("exec \"$g\" wrap claude \"$@\""), "{s}");
        assert!(t.join("wrap/zsh/.zshenv").is_file());
        // garenne 自身も、画面の garenne ごとのフォルダに置き、そのまま引数を渡す。PATH ではラッパーの次に来る
        let cli = t.join("wrap/cli").join(exe_key(fake.to_str().unwrap()));
        let out = std::process::Command::new(cli.join("garenne")).args(["a b", "c"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a b c\n");
        let path: Vec<&str> = env["PATH"].split(':').collect();
        assert_eq!(&path[..2], [bin.to_str().unwrap(), cli.to_str().unwrap()]);
        assert!(!bin.join("garenne").exists());
        assert_eq!(env[CLI_DIR_ENV], cli.to_str().unwrap());
        // 別の garenne の画面は、別のフォルダに置く
        assert_ne!(exe_key("/a/garenne"), exe_key("/b/garenne"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn nix_wrapped_programs_are_called_through_their_wrapper() {
        let t = std::env::temp_dir().join(format!("garenne-wrap-nix-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let inner = t.join(".garenne-wrapped");
        std::fs::write(&inner, "").unwrap();
        // 包んだ側が無ければ、そのまま
        assert_eq!(nix_wrapper(&inner), inner);
        std::fs::write(t.join("garenne"), "").unwrap();
        assert_eq!(nix_wrapper(&inner), t.join("garenne"));
        assert_eq!(nix_wrapper(&t.join("garenne")), t.join("garenne"));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
