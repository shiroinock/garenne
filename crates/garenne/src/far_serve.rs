//! 重い検査を、別の Mac から受けて流す(受ける側)。検査専用の利用者の `authorized_keys` に、この口だけを許す形で書く:
//!
//! ```text
//! restrict,command="<garenne> far serve" ssh-ed25519 …
//! ```
//!
//! 置き場(既定は `~/garenne-far`)には、受け取った中身のリポジトリ(`garenne.git`)・作業場所(`slots/<番号>`)・頼みごとの記録
//! (`jobs/<番号>`)がある。頼みごとの記録の `log` に、出力と終わりを、番号つきの行で残す。

use crate::discard::{self, Own};
use crate::far::{BEAT, FULL, Line, Op, Request, Start, VERSION, WORD};
use crate::process::Family;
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

/// 中身と頼みの記録を受け取るのに要る空き
const TO_RECEIVE: u64 = 1 << 30;

/// 消したあと、空きの数に出るのを待つ長さ
const SETTLE: Duration = Duration::from_secs(5);

const LOOK: Duration = Duration::from_millis(50);

/// ディスクの決まり。`authorized_keys` に書くコマンドの引数で受ける。消すものは、書いてあるものだけ(何も書かなければ、足りないと
/// 知らせるだけで、何も消さない)。消すのに使う Nix の場所も、ここでは決めずに受け取る(試すつもりで、本物を動かさないように)
#[derive(clap::Args, Clone, Debug)]
pub struct Tidy {
    /// 空きがこれより少なければ、検査を始めない。1回の検査で使い切らないように、余裕を見る
    #[arg(long, default_value_t = 60)]
    pub room_gb: u64,
    /// 作業場所1つの上限
    #[arg(long, default_value_t = 20)]
    pub slot_gb: u64,
    /// 空きが足りないときと、上限を超えたときに、作業場所を消してよい
    #[arg(long)]
    pub clean_slots: bool,
    /// 空きが足りないときに、この `nix`(絶対パス)で、どこからも使われていないものを消してよい
    #[arg(long, value_name = "nix の場所")]
    pub clean_nix: Option<PathBuf>,
}

impl Tidy {
    /// 大きさ `slot` の作業場所を、流し終わったあとに残すか。空き `free` が足りないまま終えると、一杯のディスクには次の中身を
    /// 受け取ることもできず、片付けを始められなくなる
    fn keeps(&self, slot: u64, free: u64) -> bool {
        !self.clean_slots || (slot <= bytes(self.slot_gb) && free >= bytes(self.room_gb))
    }

    fn may_clean(&self) -> bool {
        self.clean_slots || self.clean_nix.is_some()
    }

    /// 流す側に、同じ決まりを渡す
    fn args(&self) -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> =
            vec![format!("--room-gb={}", self.room_gb).into(), format!("--slot-gb={}", self.slot_gb).into()];
        v.extend(self.clean_slots.then(|| "--clean-slots".into()));
        if let Some(n) = &self.clean_nix {
            v.extend(["--clean-nix".into(), n.into()]);
        }
        v
    }
}

fn bytes(gb: u64) -> u64 {
    gb.saturating_mul(1 << 30)
}

/// `garenne far serve`:SSH から頼まれたものだけを受ける
pub fn serve(root: &Path, tidy: &Tidy) -> Result<()> {
    if tidy.clean_nix.as_ref().is_some_and(|n| !n.is_absolute()) {
        bail!("--clean-nix には、nix の絶対パスを書く");
    }
    // 道具を探すところを、流すコマンドと同じにする
    unsafe { std::env::set_var("PATH", path()) };
    let asked = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    std::fs::create_dir_all(root.join("jobs"))?;
    std::fs::create_dir_all(root.join("slots"))?;
    make_locks(root);
    if asked == "git-receive-pack 'garenne.git'" {
        let repo = repo(root)?;
        // 一杯のディスクでは、中身も頼みも書けず、流す側の片付け([`slot`])まで進めない
        if let Err(e) = make_room(root, tidy, TO_RECEIVE, &|| hung_up(0)) {
            eprintln!("garenne: 受け取る前の片付けができない: {e:#}");
        }
        let (now, need) = (free(root)?, TO_RECEIVE.min(bytes(tidy.room_gb)));
        if now < need {
            bail!("{FULL}{}", short(now, need, "中身を受け取れない"));
        }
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
                return repo(root).and_then(|_| say(&Line::Here { facts: facts(root) })).or_else(refuse);
            }
            Op::Start(s) => start(root, &s, tidy),
            Op::Stop { job, sig } => stop(root, &job, sig),
            Op::Read { job, from } => return job_dir(root, &job).and_then(|d| read(&d, from)).or_else(refuse),
        },
        Err(e) => Err(e).context("頼みが読めない"),
    };
    answer.and_then(|()| say(&Line::Ok)).or_else(refuse)
}

/// 受ける側の事実に、ディスクの空きと、前に流したときの前後を足す(突き合わせには使わず、`garenne far check` で人が見る)
fn facts(root: &Path) -> crate::places::Facts {
    let mut f = crate::places::facts_here();
    if let Some(n) = crate::disk::free(root) {
        f.insert("disk.free".into(), gb(n));
    }
    let past = std::fs::read_to_string(root.join("disk.jsonl")).unwrap_or_default();
    if let Some(u) = past.lines().last().and_then(|l| serde_json::from_str::<Used>(l).ok()) {
        let kept = if u.kept { "残した" } else { "上限を超えたか、空きが足りないので消した" };
        let text = format!("空き {} → {}、作業場所 {}({kept})", gb(u.before), gb(u.after), gb(u.slot));
        f.insert("disk.last".into(), text);
    }
    f
}

fn gb(n: u64) -> String {
    format!("{:.1} GB", n as f64 / (1u64 << 30) as f64)
}

/// 1つの頼みの前後の、ディスクの記録(`disk.jsonl` の1行)
#[derive(serde::Serialize, serde::Deserialize)]
struct Used {
    at_ms: u64,
    job: String,
    /// 流す前と、片付けまで終えたあとの空き
    before: u64,
    after: u64,
    /// 流し終わったときの、作業場所の大きさ
    slot: u64,
    kept: bool,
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
fn start(root: &Path, s: &Start, tidy: &Tidy) -> Result<()> {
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
    c.args(["far", "work", "--root"]).arg(root).args(tidy.args()).arg(&s.job);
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
pub fn work(root: &Path, job: &str, tidy: &Tidy) -> Result<()> {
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
    let mut used = None;
    let done = slot(root, &dir, tidy).and_then(|slot| match slot {
        Some(Slot { held, users, at, before }) => {
            let (_, _, at, _) = used.insert((held, Some(users), at, before));
            place(root, at, &s)?;
            launch(at, &dir, &s, &log).map(Some)
        }
        // 場所を待っているあいだに止められた
        None => Ok(None),
    });
    // 終わりを伝える前に片付けて、作業場所を放す。あとにすると、すぐ次に届いた頼みが、前にビルドしたものの無い別の場所で流れる。
    // 片付けや記録ができなくても、流したものの結果は変えない
    if let Some((_held, users, at, before)) = used {
        // ここで外れるのは、自分の分だけ。残ったものがまだ使っていれば、外れない
        drop(users);
        if let Err(e) = trim(root, &at, job, before, tidy) {
            eprintln!("garenne: 流したあとの片付けができない: {e:#}");
        }
    }
    let mut log = log.lock().unwrap();
    match done {
        Ok(Some(st)) => log.add(|n| Line::End { n, code: st.code(), signal: st.signal() }),
        Ok(None) => log.add(|n| Line::End { n, code: None, signal: Some(stopped(&dir).unwrap_or(libc::SIGINT)) }),
        Err(e) => log.add(|n| Line::Failed { n, why: format!("{e:#}"), full: e.is::<Full>() }),
    }
}

/// 流し終わった作業場所が上限を超えているか、空きが足りなければ消し(消してよいときだけ)、前後の空きを記録する
fn trim(root: &Path, at: &Path, job: &str, before: u64, tidy: &Tidy) -> Result<()> {
    let slot = crate::disk::size_of(at);
    let kept = tidy.keeps(slot, free(root)?);
    if !kept {
        // 流していたものの子が残って、まだ使っていれば、消さない
        let _free = clear_left(at)?;
        drop_slot(root, at)?;
    }
    let after = free(root)?;
    let line = Used { at_ms: crate::store::now_ms(), job: job.into(), before, after, slot, kept };
    let mut f = OpenOptions::new().create(true).append(true).open(root.join("disk.jsonl"))?;
    Ok(f.write_all((serde_json::to_string(&line)? + "\n").as_bytes())?)
}

fn drop_slot(root: &Path, at: &Path) -> Result<()> {
    // 行き先の無いリンクに替えられていても、リンクを外す(`exists` は、リンクの先を見る)
    if std::fs::symlink_metadata(at).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(());
    }
    discard::own(root, at, Own::FarSlot).context("前の作業場所を消せない")
}

fn short(now: u64, need: u64, done: &str) -> String {
    format!("向こうのディスクの空きが足りない({}。{} 要る。{done})", gb(now), gb(need))
}

/// ディスクの空きが足りない
#[derive(Debug)]
struct Full(String);

impl std::fmt::Display for Full {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Full {}

/// 取れた作業場所
struct Slot {
    /// 流す側だけが持つロック。外れたら、次のものが取ってよい
    held: File,
    /// 使っているもの全部(流す側と、そこから立てた git・検査と、その子)が持つロック。1つでも残っていれば外れない
    users: File,
    at: PathBuf,
    /// いまのディスクの空き
    before: u64,
}

/// 空いている作業場所を待つ
///
/// 空きが足りなければ、ほかに流しているものが無くなるのを待ってから片付ける(使っている最中の作業場所や Nix のものを消さない
/// ように)。片付けるのは、消してよいものだけ。それでも足りないか、消してよいものが無ければ、始めずに失敗にする
fn slot(root: &Path, dir: &Path, tidy: &Tidy) -> Result<Option<Slot>> {
    let need = bytes(tidy.room_gb);
    only_folder(root)?;
    // 待つのは1つずつ。作業場所を持ったまま待つものが並ぶと、互いに終わりを待って進まない
    let mut turn = None;
    loop {
        if stopped(dir).is_some() {
            return Ok(None);
        }
        // 消してよいものが無ければ、ほかの頼みの片付けも待たない
        let now = free(root)?;
        if !tidy.may_clean() && now < need {
            return Err(Full(short(now, need, "片付けは許されていない")).into());
        }
        if turn.is_none() {
            turn = lock(&root.join("turn.lock"), false)?;
        }
        if let Some(turn) = &turn {
            let held = free_slots(root)?;
            let mut now = free(root)?;
            if now < need && tidy.may_clean() && held.len() == SLOTS {
                let done = clean(root, &held, turn, tidy, &|| stopped(dir).is_some());
                if stopped(dir).is_some() {
                    return Ok(None);
                }
                now = free(root)?;
                if now < need {
                    return Err(Full(short(now, need, &done.join("。"))).into());
                }
            }
            if now >= need {
                // 前に流したものが終わらない場所は、飛ばす
                let mut stuck = None;
                let all = held.len() == SLOTS;
                for (f, at) in held {
                    match clear_left(&at) {
                        Ok(users) => {
                            // 待っているあいだに、止められたか、空きが減ったかもしれない
                            let now = free(root)?;
                            if stopped(dir).is_some() || now < need {
                                stuck = None;
                                break;
                            }
                            // ここから立てるものに、引き継がせる
                            if unsafe { libc::fcntl(users.as_raw_fd(), libc::F_SETFD, 0) } == -1 {
                                return Err(std::io::Error::last_os_error()).context("作業場所のロックを引き継げない");
                            }
                            return Ok(Some(Slot { held: f, users, at, before: now }));
                        }
                        Err(e) => stuck = Some(e),
                    }
                }
                if let Some(e) = stuck.filter(|_| all) {
                    return Err(e);
                }
            }
        }
        std::thread::sleep(LOOK * 4);
    }
}

fn free(root: &Path) -> Result<u64> {
    crate::disk::free(root).context("ディスクの空きが分からない")
}

/// 片付けに要るロックのファイルを、空きのあるうちに作っておく(ディスクが一杯になると、新しいファイルを作れない)
fn make_locks(root: &Path) {
    let all = (0..SLOTS).flat_map(|i| ["lock", "users"].map(|e| root.join(format!("slots/{i}.{e}"))));
    for at in all.chain([root.join("turn.lock")]).filter(|p| !p.exists()) {
        let _ = OpenOptions::new().create(true).append(true).open(at);
    }
}

/// 流す側が持っていない作業場所の、ロックと場所
fn free_slots(root: &Path) -> Result<Vec<(File, PathBuf)>> {
    let mut held = Vec::new();
    for i in 0..SLOTS {
        let at = root.join("slots").join(i.to_string());
        if let Some(f) = lock(&at.with_extension("lock"), false)? {
            held.push((f, at));
        }
    }
    Ok(held)
}

/// 空きが `floor` より少なければ、消してよいものを片付ける。流しているものや、ほかの片付けがあれば、その終わりで空くかもしれないので、
/// 待ってからにする
fn make_room(root: &Path, tidy: &Tidy, floor: u64, halt: &dyn Fn() -> bool) -> Result<()> {
    let enough = || anyhow::Ok(free(root)? >= floor.min(bytes(tidy.room_gb)));
    only_folder(root)?;
    while tidy.may_clean() && !enough()? && !halt() {
        if let Some(turn) = lock(&root.join("turn.lock"), false)? {
            let held = free_slots(root)?;
            // 待っているあいだに、ほかが空けたかもしれない
            if held.len() == SLOTS && !enough()? {
                eprintln!("garenne: {}", clean(root, &held, &turn, tidy, halt).join("。"));
                break;
            }
        }
        std::thread::sleep(LOOK * 4);
    }
    Ok(())
}

/// リンクに替わっていると、外のフォルダのものを、作業場所とその記録とみなしてしまう
fn only_folder(root: &Path) -> Result<()> {
    if !std::fs::symlink_metadata(root.join("slots"))?.is_dir() {
        bail!("作業場所を置く slots が、フォルダでない");
    }
    Ok(())
}

/// 標準入力などの相手が居なくなったか(macOS は、`events` に書かないと知らせない)
fn hung_up(fd: i32) -> bool {
    let mut p = libc::pollfd { fd, events: libc::POLLHUP, revents: 0 };
    unsafe { libc::poll(&raw mut p, 1, 0) > 0 && p.revents & (libc::POLLHUP | libc::POLLERR) != 0 }
}

/// 消してよいものだけを、空きが足りるまで片付ける。全部の作業場所のロック `held` と、順番待ちのロック `turn` を持って呼ぶ。返すのは、
/// したこと(失敗したわけも)。`halt` が真になったら、残りを始めない
fn clean(root: &Path, held: &[(File, PathBuf)], turn: &File, tidy: &Tidy, halt: &dyn Fn() -> bool) -> Vec<String> {
    let need = bytes(tidy.room_gb);
    // 消しても、空きの数に出るまで少しかかることがある(APFS)
    let settled = || {
        let until = Instant::now() + SETTLE;
        loop {
            let n = free(root)?;
            if n >= need || Instant::now() > until || halt() {
                return anyhow::Ok(n);
            }
            std::thread::sleep(LOOK * 4);
        }
    };
    let mut done = Vec::new();
    // 何かを消す前に、流す側だけが落ちて残ったものが、使っていないことを確かめる。だめな場所があっても、ほかは片付ける
    let mut empty = Vec::new();
    for (_, at) in held {
        match clear_left(at) {
            Ok(users) => empty.push((users, at)),
            Err(e) => done.push(format!("{e:#}")),
        }
    }
    if tidy.clean_slots && !empty.is_empty() && !halt() {
        for (_, at) in empty.iter().take_while(|_| !halt()) {
            if let Err(e) = drop_slot(root, at) {
                done.push(format!("{e:#}"));
            }
        }
        done.push("作業場所を片付けた".to_string());
    }
    // Nix のものは、どの作業場所の検査が使っているか分からないので、全部が空いているときだけ
    if let Some(nix) = tidy.clean_nix.as_ref().filter(|_| empty.len() == held.len()) {
        // 次のたびに片付けなくてよいように、多めに空ける
        let gc = |now: u64| nix_gc(nix, turn, (need - now).saturating_add(need), halt).map(Some);
        match settled().and_then(|now| if now < need && !halt() { gc(now) } else { Ok(None) }) {
            Ok(None) => {}
            Ok(Some(true)) => done.push("Nix を片付けた".to_string()),
            Ok(Some(false)) => done.push("Nix の片付けは失敗した".to_string()),
            Err(e) => done.push(format!("Nix の片付けは失敗した: {e:#}")),
        }
    }
    let _ = settled();
    done
}

/// Nix の、どこからも使われていないものを `max` バイトまで消す。順番待ちのロック `turn` を子にも持たせ、流す側だけが落ちても、
/// 片付けが終わるまで次の検査を始めさせない。返すのは、成功したか(わけは、標準エラーから `work.err` に残る)
fn nix_gc(nix: &Path, turn: &File, max: u64, halt: &dyn Fn() -> bool) -> Result<bool> {
    let mut c = Command::new(nix);
    c.args(["--extra-experimental-features", "nix-command", "store", "gc", "--max", &max.to_string()]);
    c.env("PATH", path()).stdin(turn.try_clone()?).stdout(Stdio::null());
    let mut child = c.spawn().context("Nix の片付けを始められない")?;
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok(st.success());
        }
        if halt() {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(LOOK);
    }
}

/// 作業場所を、送られてきた中身とちょうど同じにする(`keep` だけは、前に流したときのものを残す)
fn place(root: &Path, at: &Path, s: &Start) -> Result<()> {
    let repo = repo(root)?;
    if git(&repo, &["rev-parse", "--verify", &format!("{}^{{tree}}", s.commit)])?.trim() != s.tree {
        bail!("届いた中身の番号が、頼みと違う");
    }
    // 途中で止まった git の鍵や、前に流したものが変えた印などが残っていると、直らない。そのときは、作業場所ごと作り直す
    // リンクに替えられていれば、先のものに触らないように、先に外す
    if std::fs::symlink_metadata(at).is_ok_and(|m| m.is_symlink()) {
        drop_slot(root, at)?;
    }
    fill(root, &repo, at, s).or_else(|_| {
        drop_slot(root, at)?;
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

/// 作業場所 `at` を、もうだれも使っていないことを確かめ、使っているもののロックを返す。流す側だけが落ちて、前に流したものが残って
/// いれば、落とす(同じ場所に、あとから書かれないように)。別の組に移ったもののように、落とせないものが残っていれば、失敗にする
fn clear_left(at: &Path) -> Result<File> {
    let (mark, users) = (at.with_extension("group"), at.with_extension("users"));
    // 記録は、ふつうに終われば消えている。残っているのは、流す側が落ちたか、止め切れなかったとき
    stop_marked(&mark, &users)?;
    let until = Instant::now() + STOP_WAIT;
    loop {
        // ロックを閉じてから離れたものは、作業フォルダや引数で見つける。リンクに替えられていれば、その先は作業場所ではない
        let folder = std::fs::symlink_metadata(at).is_ok_and(|m| m.is_dir());
        if let Some(f) = lock(&users, false)?
            && !(folder && crate::process::Now::look()?.uses(at))
        {
            if mark.exists() {
                discard::file(&mark)?;
            }
            return Ok(f);
        }
        if Instant::now() > until {
            bail!(
                "前に流したものが残っていて、作業場所 {} をまだ使っている(使っているプロセスを止めれば、また使える)",
                at.display()
            );
        }
        std::thread::sleep(LOOK * 4);
    }
}

/// 記録にある検査と、そこから離れて別の組に移ったものを止める
fn stop_marked(mark: &Path, users: &Path) -> Result<()> {
    let text = match std::fs::read_to_string(mark) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).context("前に流したものの記録が読めない"),
    };
    let mut n = text.split(' ');
    let mut number = || n.next().and_then(|v| v.parse::<u64>().ok());
    if let (Some(group), Some(start)) = (number(), number()) {
        // 先頭がもう居ないグループは、番号を使い回した別のものかもしれない。残ったものが作業場所を使っているときだけ、止める
        let busy = lock(users, false)?.is_none();
        let left = crate::runner::stop_left(Some((group as u32, start)), &[], n.next(), busy);
        if !left.is_empty() {
            let pids: Vec<String> = left.iter().map(|(pid, _)| pid.to_string()).collect();
            bail!("前に流したものが、止めても終わらない(PID {})", pids.join("・"));
        }
    }
    Ok(())
}

fn launch(at: &Path, dir: &Path, s: &Start, log: &Arc<Mutex<Log>>) -> Result<std::process::ExitStatus> {
    let cwd = std::fs::canonicalize(at.join(&s.dir)).context("流す場所が、送られてきた中身に無い")?;
    let mut c = Command::new(&s.argv[0]);
    c.args(&s.argv[1..]).current_dir(&cwd).env("PATH", path()).env("PWD", &cwd);
    // 差分ビルドの用意は、`target` の半分より多くを使い、流すたびに増える。検査では、ライブラリのビルドだけを使い回す
    c.env("CARGO_INCREMENTAL", "0");
    for k in ["SSH_ORIGINAL_COMMAND", "SSH_CLIENT", "SSH_CONNECTION", "SSH_AUTH_SOCK", "GARENNE_FAR_ALIVE"] {
        c.env_remove(k);
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    // 流すものが自分で、動き始める前に番号を残す。こちらが立てたあとに書くと、その間にこちらが落ちたとき、残ったものを
    // 見つけられない([`clear_left`])。書けなければ、流さない
    let mark = File::create(at.with_extension("group")).context("流すものの番号を残せない")?;
    let (sign, mut note, me) = (crate::process::new_mark()?, mark.try_clone()?, std::process::id() as i32);
    c.env(crate::process::MARK_ENV, &sign);
    let signed = sign.clone();
    // ほかのスレッドがあるうちに fork するので、ここではメモリを取らない
    let note = move || {
        let gone = || std::io::Error::from_raw_os_error(libc::ESRCH);
        let mut b = [0u8; 128];
        let mut left = &mut b[..];
        write!(left, "{} {} {signed}", std::process::id(), crate::process::my_start().ok_or_else(gone)?)?;
        let n = 128 - left.len();
        note.write_all(&b[..n])?;
        // 書く前にこちらが落ちていれば、もう次のものが場所を使っているかもしれない
        if unsafe { libc::getppid() } == me { Ok(()) } else { Err(gone()) }
    };
    unsafe { c.pre_exec(note) };
    let mut child = match c.spawn() {
        Ok(c) => c,
        // 番号を書けずに終わった。コマンドは動いていない
        Err(e) if mark.metadata()?.len() == 0 => return Err(e).context("流すものの番号を残せない"),
        // 手元で流したときと同じ終了コードにする
        Err(e) => {
            let why = format!("garenne: {} を流せない: {e}\n", crate::visible_line(&s.argv[0]));
            log.lock().unwrap().add(|n| Line::Out { n, fd: 2, d: Base64::encode_string(why.as_bytes()) })?;
            let _ = discard::file(&at.with_extension("group"));
            let code = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            return Ok(std::process::ExitStatus::from_raw(code << 8));
        }
    };
    let group = child.id() as i32;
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
    let mut family = Family::new(crate::process::process_start(child.id()).map(|s| (child.id(), s)), Some(&sign));
    let mut looked = Instant::now();
    let mut asked: Option<Instant> = None;
    let status = loop {
        // 親から離れたものも、あとで止められるように覚えておく
        if looked.elapsed() > LOOK * 5 {
            family.look();
            looked = Instant::now();
        }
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
    family.look_all();
    unsafe { libc::killpg(group, libc::SIGKILL) };
    // 止め切れたら、記録を消す(あとで番号を使い回した、別のものを止めないように)
    if family.stop(Duration::from_secs(2)).is_empty() {
        let _ = discard::file(&at.with_extension("group"));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_kept_unless_it_may_go_and_has_to() {
        let t = |clean_slots| Tidy { room_gb: 60, slot_gb: 20, clean_slots, clean_nix: None };
        assert!(t(true).keeps(bytes(20), bytes(60)));
        assert!(!t(true).keeps(bytes(21), bytes(60)) && !t(true).keeps(0, bytes(59)));
        assert!(t(false).keeps(bytes(21), 0));
    }

    #[test]
    fn the_other_side_going_away_is_noticed() {
        let (here, there) = std::os::unix::net::UnixStream::pair().unwrap();
        let (read, write) = std::io::pipe().unwrap();
        assert!(!hung_up(here.as_raw_fd()) && !hung_up(read.as_raw_fd()));
        drop((there, write));
        // 並んで動く別のテストの子が、exec するまでの一瞬、引き継いでいることがある
        let end = Instant::now() + Duration::from_secs(60);
        while !hung_up(here.as_raw_fd()) || !hung_up(read.as_raw_fd()) {
            assert!(Instant::now() < end, "気付かない");
        }
    }

    #[test]
    fn a_full_disk_is_cleaned_before_receiving_only_when_nothing_runs() {
        let root = std::env::temp_dir().join(format!("garenne-far-room-{}", std::process::id()));
        let slot = root.join("slots/0");
        std::fs::create_dir_all(slot.join("target")).unwrap();
        let t = |clean_slots, room_gb| Tidy { room_gb, slot_gb: 20, clean_slots, clean_nix: None };
        let run = |t: Tidy, floor| make_room(&root, &t, floor, &|| false).unwrap();
        // 許されていない・足りている
        run(t(false, u64::MAX), u64::MAX);
        run(t(true, u64::MAX), 0);
        assert!(slot.exists());
        // 流しているものがあれば、終わるのを待つ。頼んだ相手が居なくなれば、やめる
        let held = lock(&root.join("slots/1.lock"), false).unwrap();
        let since = Instant::now();
        make_room(&root, &t(true, u64::MAX), u64::MAX, &|| since.elapsed() > Duration::from_millis(500)).unwrap();
        assert!(slot.exists() && held.is_some());
        drop(held);
        run(t(true, u64::MAX), u64::MAX);
        assert!(!slot.exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
