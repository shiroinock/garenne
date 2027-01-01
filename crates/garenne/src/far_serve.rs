//! 重い検査を、別の Mac から受けて流す(受ける側)。検査専用の利用者の `authorized_keys` に、この口だけを許す形で書く:
//!
//! ```text
//! restrict,command="<garenne> far serve" ssh-ed25519 …
//! ```
//!
//! 置き場(既定は `~/garenne-far`)には、受け取った中身のリポジトリ(`garenne.git`)・作業場所(`slots/<番号>`)・頼みごとの記録
//! (`jobs/<番号>`)がある。頼みごとの記録の `log` に、出力と終わりを、番号つきの行で残す。

use crate::discard::{self, Own};
use crate::far::{BEAT, Line, Op, Request, Start, VERSION, WORD};
use crate::worktree::git;
use anyhow::{Context, Result, bail};
use base64ct::{Base64, Encoding};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 同時に使う作業場所の数
const SLOTS: usize = 3;

/// 頼みごとの記録を残す長さ
const KEEP_JOBS: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// 止める知らせを送ってから、落とすまで
const STOP_WAIT: Duration = Duration::from_secs(5);

const LOOK: Duration = Duration::from_millis(50);

/// `garenne far serve`:SSH から頼まれたものだけを受ける
pub fn serve(root: &Path) -> Result<()> {
    // 道具を探すところを、流すコマンドと同じにする
    unsafe { std::env::set_var("PATH", path()) };
    let asked = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    std::fs::create_dir_all(root.join("jobs"))?;
    std::fs::create_dir_all(root.join("slots"))?;
    if asked == "git-receive-pack 'garenne.git'" {
        let repo = repo(root)?;
        return Err(Command::new("git").arg("receive-pack").arg(repo).env("PATH", path()).exec().into());
    }
    if asked != WORD {
        bail!("この口では受けない頼み");
    }
    let mut line = String::new();
    std::io::stdin().lock().take(1 << 20).read_line(&mut line)?;
    let answer = match serde_json::from_str::<Request>(&line) {
        Ok(r) if r.v != VERSION => Err(anyhow::anyhow!("口の版が違う(向こう {VERSION}、手元 {})", r.v)),
        Ok(r) => match r.op {
            Op::Hello => {
                return repo(root)
                    .and_then(|_| say(&Line::Here { facts: crate::places::facts_here() }))
                    .or_else(refuse);
            }
            Op::Start(s) => start(root, &s),
            Op::Stop { job, sig } => stop(root, &job, sig),
            Op::Read { job, from } => return job_dir(root, &job).and_then(|d| read(&d, from)).or_else(refuse),
        },
        Err(e) => Err(e).context("頼みが読めない"),
    };
    answer.and_then(|()| say(&Line::Ok)).or_else(refuse)
}

fn refuse(e: anyhow::Error) -> Result<()> {
    say(&Line::No { why: format!("{e:#}") })
}

fn say(l: &Line) -> Result<()> {
    let mut o = std::io::stdout().lock();
    o.write_all((serde_json::to_string(l)? + "\n").as_bytes())?;
    Ok(o.flush()?)
}

/// 受け取る先。無ければ作る
fn repo(root: &Path) -> Result<PathBuf> {
    let at = root.join("garenne.git");
    if !at.join("HEAD").exists() {
        let _one = lock(&root.join("repo.lock"), true)?;
        if !at.join("HEAD").exists() {
            git(root, &["init", "--quiet", "--bare", "garenne.git"])?;
        }
    }
    Ok(at)
}

/// SSH から来ると、Nix の場所が入っていない
fn path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let now = std::env::var("PATH").unwrap_or_default();
    format!("{home}/.nix-profile/bin:/nix/var/nix/profiles/default/bin:/run/current-system/sw/bin:{now}")
}

fn valid(job: &str) -> bool {
    (8..=40).contains(&job.len()) && job.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn job_dir(root: &Path, job: &str) -> Result<PathBuf> {
    let d = root.join("jobs").join(job);
    if !valid(job) || !d.join("start.json").exists() {
        bail!("その番号の頼みは無い");
    }
    Ok(d)
}

/// 止める印を置く(読みかけを見られないように、置き換えで書く)
fn stop(root: &Path, job: &str, sig: i32) -> Result<()> {
    if !valid(job) || !crate::far::SIGNALS.contains(&sig) {
        bail!("頼みの形が違う");
    }
    let dir = root.join("jobs").join(job);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("stop.new"), sig.to_string())?;
    Ok(discard::swap(&dir.join("stop.new"), &dir.join("stop"))?)
}

/// 止めるよう頼まれていれば、そのシグナル
fn stopped(dir: &Path) -> Option<i32> {
    std::fs::read_to_string(dir.join("stop")).ok()?.parse().ok()
}

/// ファイルに鍵をかける。`wait` でなければ、取れないときは無し
fn lock(at: &Path, wait: bool) -> Result<Option<File>> {
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(at)?;
    loop {
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | if wait { 0 } else { libc::LOCK_NB }) } == 0 {
            return Ok(Some(f));
        }
        match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::Interrupted => {}
            e if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            e => return Err(e.into()),
        }
    }
}

/// 頼みを受け、流す側を切り離して立てる。同じ番号がもう届いていれば、何もしない
fn start(root: &Path, s: &Start) -> Result<()> {
    let id = |s: &str| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid(&s.job) || !id(&s.commit) || !id(&s.tree) || s.argv.is_empty() {
        bail!("頼みの形が違う");
    }
    if s.dir.starts_with('/') || s.dir.split('/').any(|p| p == "..") {
        bail!("流す場所が、リポジトリの中でない");
    }
    // 同じ番号が並んで届いても、1つだけ立てる
    let _one = lock(&root.join("start.lock"), true)?;
    let dir = root.join("jobs").join(&s.job);
    if let Ok(old) = std::fs::read(dir.join("start.json")) {
        if serde_json::from_slice::<Start>(&old)? != *s {
            bail!("同じ番号で、違う頼みが届いた");
        }
        return Ok(());
    }
    forget_old(root);
    std::fs::create_dir_all(&dir)?;
    // 生きている印:流す側が持ち続け、居なくなると外れる
    let alive = lock(&dir.join("alive"), false)?.context("その番号は、もう流している")?;
    let mut c = Command::new(std::env::current_exe()?);
    c.args(["far", "work", "--root"]).arg(root).arg(&s.job);
    c.current_dir(root).stdin(Stdio::null()).stdout(Stdio::null());
    c.stderr(File::create(dir.join("work.err"))?);
    let fd = alive.as_raw_fd();
    unsafe {
        c.pre_exec(move || {
            // SSH のつなぎが切れても、一緒に止まらないように
            if libc::setsid() == -1 || libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c.env("GARENNE_FAR_ALIVE", fd.to_string());
    // 届いた印は、立てる前に書く(立てたあとに書けないと、頼み直されて2度流れる)。立てられなければ消す
    let at = dir.join("start.json");
    let new = dir.join("start.new");
    std::fs::write(&new, serde_json::to_vec(s)?)?;
    discard::swap(&new, &at)?;
    if let Err(e) = c.spawn() {
        let _ = discard::file(&at);
        return Err(e).context("流す側を立てられない");
    }
    Ok(())
}

/// 古い頼みの記録と、その中身を片付ける
fn forget_old(root: &Path) {
    let Ok(all) = std::fs::read_dir(root.join("jobs")) else { return };
    for d in all.flatten() {
        let old = d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > KEEP_JOBS));
        let name = d.file_name().to_string_lossy().into_owned();
        if old && valid(&name) && lock(&d.path().join("alive"), false).is_ok_and(|l| l.is_some()) {
            let _ = git(&root.join("garenne.git"), &["update-ref", "-d", &format!("refs/far/{name}")]);
            let _ = discard::own(root, &d.path(), Own::FarJob);
        }
    }
}

/// 記録を `from` 番目の行から送り、終わりまで追いかける
fn read(dir: &Path, from: u64) -> Result<()> {
    let mut at = 0;
    let mut n = 0;
    let mut beat = Instant::now();
    loop {
        // 居なくなったかは、読む前に見る(読んだあとに書かれた終わりを、見落とさないように)
        let gone = lock(&dir.join("alive"), false)?.is_some();
        let mut ended = false;
        let next = lines_from(&dir.join("log"), at, |l| {
            n += 1;
            // もう届いている行は、解析しない(長い記録では、続きに着く前につなぎがまた切れて、進まなくなる)
            if n > from {
                let l: Line = serde_json::from_slice(l).context("記録が読めない")?;
                say(&l)?;
                beat = Instant::now();
                ended = matches!(l, Line::End { .. } | Line::Failed { .. });
            }
            Ok(!ended)
        })?;
        if ended {
            return Ok(());
        }
        // 読んでいるあいだに増えた分を、先に読む
        if next > at {
            at = next;
            continue;
        }
        if gone {
            return say(&Line::Lost);
        }
        if beat.elapsed() > BEAT {
            say(&Line::Beat)?;
            beat = Instant::now();
        }
        std::thread::sleep(LOOK);
    }
}

/// `at` バイト目から、書き終わっている行を1つずつ `got` に渡す(false を返したら、そこでやめる)。返すのは、次に読む場所
fn lines_from(log: &Path, mut at: u64, mut got: impl FnMut(&[u8]) -> Result<bool>) -> Result<u64> {
    use std::io::{BufRead, Seek, SeekFrom};
    let mut f = match File::open(log) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(at),
        Err(e) => return Err(e.into()),
    };
    f.seek(SeekFrom::Start(at))?;
    let mut f = std::io::BufReader::with_capacity(1 << 20, f);
    let mut l = Vec::new();
    while f.read_until(b'\n', &mut l)? > 0 && l.ends_with(b"\n") {
        at += l.len() as u64;
        if l.len() > 1 && !got(&l)? {
            break;
        }
        l.clear();
    }
    Ok(at)
}

/// 記録に、番号を付けて足す
struct Log(File, u64);

impl Log {
    fn add(&mut self, of: impl FnOnce(u64) -> Line) -> Result<()> {
        let line = serde_json::to_string(&of(self.1))? + "\n";
        self.0.write_all(line.as_bytes())?;
        self.1 += 1;
        Ok(())
    }
}

/// `garenne far work`:1つの頼みを流す([`start`] だけが立てる)
pub fn work(root: &Path, job: &str) -> Result<()> {
    // 生きている印を、流すコマンドには渡さない(残ったプロセスが持ち続けると、居なくなったと分からない)
    let fd: i32 = std::env::var("GARENNE_FAR_ALIVE").ok().and_then(|v| v.parse().ok()).context("じかには使わない")?;
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(std::io::Error::last_os_error()).context("生きている印が無い");
    }
    let dir = job_dir(root, job)?;
    let s: Start = serde_json::from_slice(&std::fs::read(dir.join("start.json"))?)?;
    std::fs::write(dir.join("pid"), std::process::id().to_string())?;
    let log = OpenOptions::new().create_new(true).append(true).open(dir.join("log"))?;
    let log = Arc::new(Mutex::new(Log(log, 0)));
    let done = slot(root, &dir).and_then(|slot| match slot {
        Some((_held, at)) => {
            clear_left(&at.with_extension("group"));
            place(root, &at, &s)?;
            launch(&at, &dir, &s, &log).map(Some)
        }
        // 場所を待っているあいだに止められた
        None => Ok(None),
    });
    let mut log = log.lock().unwrap();
    match done {
        Ok(Some(st)) => log.add(|n| Line::End { n, code: st.code(), signal: st.signal() }),
        Ok(None) => log.add(|n| Line::End { n, code: None, signal: Some(stopped(&dir).unwrap_or(libc::SIGINT)) }),
        Err(e) => log.add(|n| Line::Failed { n, why: format!("{e:#}") }),
    }
}

/// 空いている作業場所を待つ
fn slot(root: &Path, dir: &Path) -> Result<Option<(File, PathBuf)>> {
    loop {
        if stopped(dir).is_some() {
            return Ok(None);
        }
        for i in 0..SLOTS {
            let at = root.join("slots").join(i.to_string());
            if let Some(f) = lock(&at.with_extension("lock"), false)? {
                return Ok(Some((f, at)));
            }
        }
        std::thread::sleep(LOOK * 4);
    }
}

/// 作業場所を、送られてきた中身とちょうど同じにする(`keep` だけは、前に流したときのものを残す)
fn place(root: &Path, at: &Path, s: &Start) -> Result<()> {
    let repo = repo(root)?;
    if git(&repo, &["rev-parse", "--verify", &format!("{}^{{tree}}", s.commit)])?.trim() != s.tree {
        bail!("届いた中身の番号が、頼みと違う");
    }
    // 途中で止まった git の鍵や、前に流したものが変えた印などが残っていると、直らない。そのときは、作業場所ごと作り直す
    fill(root, &repo, at, s).or_else(|_| {
        // 書けないフォルダが残っていても、消せるように
        let _ = Command::new("chmod").args(["-R", "u+rwX"]).arg(at).output();
        discard::own(root, at, Own::FarSlot).context("前の作業場所を消せない")?;
        fill(root, &repo, at, s)
    })
}

/// 作業場所の中の git。前に流したものが変えた、利用者全体の設定には左右されない
fn slot_git(at: &Path, args: &[&str]) -> Result<String> {
    let mut c = crate::worktree::git_command(at, args);
    c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    crate::far::text(&mut c, args[0])
}

fn fill(root: &Path, repo: &Path, at: &Path, s: &Start) -> Result<()> {
    // 作業場所ごとに、別のリポジトリにする(流したものが git の設定を変えても、ほかの場所に及ばないように)。中身は、受け取った
    // リポジトリのものを読む
    let (dot, kept) = (at.join(".git"), at.with_extension("config"));
    if !dot.join("HEAD").exists() || !kept.exists() {
        if at.exists() {
            discard::own(root, at, Own::FarSlot)?;
        }
        std::fs::create_dir_all(at)?;
        slot_git(at, &["init", "--quiet", "--template="])?;
        std::fs::copy(dot.join("config"), &kept)?;
    }
    // 流したものが変えたかもしれない設定を、はじめのものに戻す
    std::fs::copy(&kept, dot.join("config"))?;
    std::fs::create_dir_all(dot.join("objects/info"))?;
    let objects = repo.join("objects");
    let objects = objects.to_str().context("置き場の名前が読めない")?;
    std::fs::write(dot.join("objects/info/alternates"), format!("{objects}\n"))?;
    for left in ["hooks", "info"] {
        if dot.join(left).exists() {
            discard::own(root, &dot.join(left), Own::FarSlotGit)?;
        }
    }
    // 「変わっていないとみなす」印が残っていると、中身が違っても同じに見える
    if slot_git(at, &["ls-files", "-v"])?.lines().any(|l| l.starts_with(|c: char| c.is_ascii_lowercase() || c == 'S')) {
        bail!("作業場所の index に、印が残っている");
    }
    slot_git(at, &["reset", "--quiet", "--hard", &s.commit])?;
    let mut clean = vec!["clean", "-ffdxq"];
    clean.extend(s.keep.iter().flat_map(|k| ["-e", k.as_str()]));
    slot_git(at, &clean)?;
    let status = || slot_git(at, &["status", "--porcelain", "--untracked-files=all"]);
    let mut left = status()?;
    // 残したものを、送られてきた .gitignore がもう無視していない。残さずに、まっさらにする
    if !left.is_empty() {
        slot_git(at, &["clean", "-ffdxq"])?;
        left = status()?;
    }
    if slot_git(at, &["rev-parse", "HEAD"])?.trim() != s.commit || !left.is_empty() {
        bail!("作業場所を、届いた中身と同じにできない: {}", left.lines().next().unwrap_or_default());
    }
    Ok(())
}

/// 流す側だけが落ちて、前に流したものが残っていれば、落とす(同じ場所に、あとから書かれないように)
fn clear_left(mark: &Path) {
    let Ok(text) = std::fs::read_to_string(mark) else { return };
    let mut n = text.split(' ').filter_map(|v| v.parse::<u64>().ok());
    if let (Some(group), Some(start)) = (n.next(), n.next()) {
        // その番号のプロセスが別のものに替わっていれば、前の組はもう無い(組が残っているあいだ、番号は使い回されない)
        let other = crate::process::process_start(group as u32).is_some_and(|s| s != start);
        if group > 1 && !other {
            unsafe { libc::killpg(group as i32, libc::SIGKILL) };
        }
    }
    let _ = discard::file(mark);
}

fn launch(at: &Path, dir: &Path, s: &Start, log: &Arc<Mutex<Log>>) -> Result<std::process::ExitStatus> {
    let cwd = std::fs::canonicalize(at.join(&s.dir)).context("流す場所が、送られてきた中身に無い")?;
    let mut c = Command::new(&s.argv[0]);
    c.args(&s.argv[1..]).current_dir(&cwd).env("PATH", path()).env("PWD", &cwd);
    for k in ["SSH_ORIGINAL_COMMAND", "SSH_CLIENT", "SSH_CONNECTION", "SSH_AUTH_SOCK", "GARENNE_FAR_ALIVE"] {
        c.env_remove(k);
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = match c.spawn() {
        Ok(c) => c,
        // 手元で流したときと同じ終了コードにする
        Err(e) => {
            let why = format!("garenne: {} を流せない: {e}\n", crate::visible_line(&s.argv[0]));
            log.lock().unwrap().add(|n| Line::Out { n, fd: 2, d: Base64::encode_string(why.as_bytes()) })?;
            let code = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            return Ok(std::process::ExitStatus::from_raw(code << 8));
        }
    };
    let group = child.id() as i32;
    let mark = at.with_extension("group");
    let _ = std::fs::write(&mark, format!("{group} {}", crate::process::process_start(child.id()).unwrap_or(0)));
    let pump = |fd: u8, mut from: Box<dyn Read + Send>| {
        let log = log.clone();
        std::thread::spawn(move || {
            let mut b = [0u8; 16 << 10];
            while let Ok(k @ 1..) = from.read(&mut b) {
                if log.lock().unwrap().add(|n| Line::Out { n, fd, d: Base64::encode_string(&b[..k]) }).is_err() {
                    break;
                }
            }
        })
    };
    let pumps = [pump(1, Box::new(child.stdout.take().unwrap())), pump(2, Box::new(child.stderr.take().unwrap()))];
    let mut asked: Option<Instant> = None;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        match asked {
            None => {
                if let Some(sig) = stopped(dir) {
                    asked = Some(Instant::now());
                    unsafe { libc::killpg(group, sig) };
                }
            }
            Some(t) if t.elapsed() > STOP_WAIT => _ = unsafe { libc::killpg(group, libc::SIGKILL) },
            _ => {}
        }
        std::thread::sleep(LOOK);
    };
    // 残ったものを片付ける(次に同じ場所で流すものに混ざらないように)。出力は、少し待って読み切る
    let until = Instant::now() + Duration::from_secs(2);
    while pumps.iter().any(|p| !p.is_finished()) && Instant::now() < until {
        std::thread::sleep(LOOK);
    }
    unsafe { libc::killpg(group, libc::SIGKILL) };
    let until = Instant::now() + Duration::from_secs(2);
    while pumps.iter().any(|p| !p.is_finished()) && Instant::now() < until {
        std::thread::sleep(LOOK);
    }
    Ok(status)
}

/// 受ける側の置き場
pub fn default_root() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("HOME").context("HOME が無い")?).join("garenne-far"))
}
