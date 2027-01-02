//! プロセスを調べる。

/// プロセスが立った時刻の、そのままの値(macOS は UNIX のマイクロ秒、Linux は起動からの刻み)。同じ PID の同じ
/// プロセスかを、届け出のときの値と比べて確かめる(壁の時計に直さないので、スリープでずれない)。分からなければ None
#[cfg(target_os = "macos")]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (n == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// プロセスが立った時刻の、そのままの値(`/proc/<PID>/stat` の 22 番目の欄。起動からの刻み)
#[cfg(not(target_os = "macos"))]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    start_in(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

#[cfg(not(target_os = "macos"))]
fn start_in(stat: &str) -> Option<u64> {
    // 名前(括弧の中)に空白が入りうるので、最後の ')' のあとから数える
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// 自分のプロセスについての [`process_start`]。メモリを取らないので、fork したあと、exec するまでのあいだにも呼べる
pub(crate) fn my_start() -> Option<u64> {
    #[cfg(target_os = "macos")]
    return process_start(std::process::id());
    #[cfg(not(target_os = "macos"))]
    {
        let mut b = [0u8; 1024];
        let n = std::io::Read::read(&mut std::fs::File::open("/proc/self/stat").ok()?, &mut b).ok()?;
        start_in(std::str::from_utf8(&b[..n]).ok()?)
    }
}

/// プロセスグループ `group` に、回収を待つだけでない(まだ動いている)ものがいるか。Linux の `killpg` は、回収されていないものだけに
/// なっても成功するので、それだけでは分からない(コンテナなどで、親のいない子を回収するものがいないとき)
pub(crate) fn group_runs(group: u32) -> bool {
    if cfg!(target_os = "macos") {
        return unsafe { libc::killpg(group as i32, 0) } == 0;
    }
    let Ok(all) = std::fs::read_dir("/proc") else { return true };
    all.flatten().any(|d| {
        let Ok(stat) = std::fs::read_to_string(d.path().join("stat")) else { return false };
        let mut n = stat.rsplit(')').next().unwrap_or_default().split_whitespace();
        let (state, _parent, of) = (n.next(), n.next(), n.next());
        of == Some(group.to_string().as_str()) && !matches!(state, Some("Z" | "X"))
    })
}

/// 記録したプロセス(PID と立った時刻)が、もう動いていないか
pub(crate) fn proc_gone(pid: u32, start: u64) -> bool {
    if process_start(pid) != Some(start) {
        return true;
    }
    // 回収されていないだけなら、もう動いていない(コンテナなどで、親のいない子を回収するものがいないとき)
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
}

/// 子でないプロセスの終わり方を知るための見張り。終わる前に作っておき、いなくなったあとに `status` で聞く。
/// 分かるのは macOS だけ(Linux は、親にしか教えない)
pub(crate) struct ExitWatch(#[cfg(target_os = "macos")] std::os::fd::OwnedFd);

impl ExitWatch {
    #[cfg(target_os = "macos")]
    pub(crate) fn new(pid: u32, start: u64) -> Option<ExitWatch> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return None;
        }
        let kq = unsafe { OwnedFd::from_raw_fd(fd) };
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
        ev.ident = pid as usize;
        ev.filter = libc::EVFILT_PROC;
        ev.flags = libc::EV_ADD | libc::EV_ONESHOT;
        ev.fflags = libc::NOTE_EXIT | libc::NOTE_EXITSTATUS;
        let n = unsafe { libc::kevent(kq.as_raw_fd(), &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        // 同じ PID の別のプロセスを見張っていないか、付けたあとで確かめる
        (n == 0 && process_start(pid) == Some(start)).then_some(ExitWatch(kq))
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn new(_: u32, _: u64) -> Option<ExitWatch> {
        None
    }

    /// いなくなったプロセスの終わり方
    #[cfg(target_os = "macos")]
    pub(crate) fn status(&self) -> Option<std::process::ExitStatus> {
        use std::os::{fd::AsRawFd, unix::process::ExitStatusExt};
        let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
        let wait = libc::timespec { tv_sec: 0, tv_nsec: 100_000_000 };
        let n = unsafe { libc::kevent(self.0.as_raw_fd(), std::ptr::null(), 0, &mut ev, 1, &wait) };
        let known = n == 1 && ev.flags & libc::EV_ERROR == 0 && ev.fflags & libc::NOTE_EXITSTATUS != 0;
        known.then(|| std::process::ExitStatus::from_raw(ev.data as i32))
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn status(&self) -> Option<std::process::ExitStatus> {
        None
    }
}

/// プロセスグループ `pgid` に、動いているものが残っているか(回収を待つだけのものは数えない)
#[cfg(target_os = "macos")]
pub(crate) fn group_alive(pgid: u32) -> bool {
    // macOS は、回収を待つだけのものしかいなければ失敗を返す
    pgid > 1 && unsafe { libc::kill(-(pgid as i32), 0) } == 0
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn group_alive(pgid: u32) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("stat")).ok()).any(|s| {
        // 名前(括弧の中)のあとは、様子・親の PID・プロセスグループの順
        let mut rest = s.rsplit(')').next().unwrap_or("").split_whitespace();
        !matches!(rest.next(), Some("Z") | Some("X") | None) && rest.nth(1).and_then(|g| g.parse().ok()) == Some(pgid)
    })
}

/// プロセスの入っているグループ
pub(crate) fn group_of(pid: u32) -> Option<u32> {
    let p = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    u32::try_from(unsafe { libc::getpgid(p) }).ok()
}

/// 動いているプロセス(回収を待つだけのものは除く)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Running {
    pub pid: u32,
    pub parent: u32,
    pub start: u64,
    /// 端末につながっているか(人のシェルのペインの中も、エージェントのセッションの中もそうなる)
    pub tty: bool,
}

/// 今動いている、自分のユーザーのプロセス(500 個で 0.4 ミリ秒ほど)
#[cfg(target_os = "macos")]
pub(crate) fn running() -> Vec<Running> {
    const PROC_UID_ONLY: u32 = 4;
    const SZOMB: u32 = 5;
    let uid = unsafe { libc::geteuid() };
    let mut pids: Vec<libc::pid_t> = vec![0; 1024];
    loop {
        let size = std::mem::size_of_val(&pids[..]) as libc::c_int;
        let n = unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), size) };
        let n = usize::try_from(n).unwrap_or(0) / size_of::<libc::pid_t>();
        // 一杯なら、入り切らなかったものがあるかもしれない
        if n < pids.len() {
            pids.truncate(n);
            break;
        }
        pids.resize(pids.len() * 2, 0);
    }
    let info = |pid: libc::pid_t| {
        let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut i).cast(), size) };
        (n == size && i.pbi_status != SZOMB).then(|| Running {
            pid: i.pbi_pid,
            parent: i.pbi_ppid,
            start: i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec,
            // 無ければ NODEV(-1)
            tty: i.e_tdev != u32::MAX,
        })
    };
    pids.into_iter().filter(|p| *p > 0).filter_map(info).collect()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn running() -> Vec<Running> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    let info = |e: std::fs::DirEntry| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        // 名前(括弧の中)のあとは、様子・親の PID …。立った時刻は、そこから数えて 20 番目
        let rest: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
        let dead = matches!(rest.first(), Some(&"Z") | Some(&"X") | None);
        let tty = rest.get(4).is_some_and(|t| *t != "0");
        (!dead).then_some(Running { pid, parent: rest.get(1)?.parse().ok()?, start: rest.get(19)?.parse().ok()?, tty })
    };
    dir.filter_map(|e| info(e.ok()?)).collect()
}

/// プロセスを立てたときの、引数と環境
type ArgsEnv = (Vec<Vec<u8>>, Vec<Vec<u8>>);

/// プロセスを立てたときの引数と環境。読めなければ None(macOS の `/bin` などの標準のものは、環境が読めない)
#[cfg(target_os = "macos")]
fn args_env(pid: u32) -> Option<ArgsEnv> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    let none = std::ptr::null_mut();
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, none, &mut size, none, 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, none, 0) } != 0 {
        return None;
    }
    buf.truncate(size);
    // 引数の数・実行ファイルの場所・詰めもの・引数・環境の順
    let (argc, rest) = buf.split_first_chunk::<4>()?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc)).unwrap_or(0);
    let end = rest.iter().position(|b| *b == 0)?;
    let args = rest[end..].iter().position(|b| *b != 0)?;
    let mut all = rest[end + args..].split(|b| *b == 0).map(<[u8]>::to_vec);
    Some((all.by_ref().take(argc).collect(), all.collect()))
}

#[cfg(not(target_os = "macos"))]
fn args_env(pid: u32) -> Option<ArgsEnv> {
    let read = |name: &str| {
        let all = std::fs::read(format!("/proc/{pid}/{name}")).ok()?;
        Some(all.split(|b| *b == 0).map(<[u8]>::to_vec).collect())
    };
    Some((read("cmdline")?, read("environ")?))
}

/// プロセスを立てたときの引数(頭のプログラムの名前も含む)。読めなければ None
pub(crate) fn argv(pid: u32) -> Option<Vec<String>> {
    Some(args_env(pid)?.0.iter().map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

/// プロセスを立てたときの環境に `var`(`名前=値`)があるか。引数に同じ文があるだけのものは、数えない
fn has_env(pid: u32, var: &str) -> bool {
    args_env(pid).is_some_and(|(_, env)| env.iter().any(|e| e == var.as_bytes()))
}

/// プロセスを立てたときの環境に、空でない `name` があるか
pub(crate) fn has_env_name(pid: u32, name: &str) -> bool {
    let set =
        |e: &Vec<u8>| e.strip_prefix(name.as_bytes()).and_then(|e| e.strip_prefix(b"=")).is_some_and(|v| !v.is_empty());
    args_env(pid).is_some_and(|(_, env)| env.iter().any(set))
}

/// 結合テストの片付け(tests/core/teardown.rs)に、プロセスの一覧を渡す
#[cfg(feature = "test-support")]
pub mod test_support {
    pub struct Proc {
        pub pid: u32,
        pub parent: u32,
        /// 立った時刻(番号を使い回した別のものと見分けるため)
        pub start: u64,
        pub argv: Vec<String>,
        pub cwd: Option<std::path::PathBuf>,
        env: super::Seen,
    }

    impl Proc {
        /// 立てたときの環境変数(macOS の標準のものは読めない)
        pub fn env(&self, name: &str) -> Option<std::path::PathBuf> {
            self.env.env(name)
        }
    }

    /// 今動いている、自分のユーザーのプロセス(自分と、引数の読めないものは除く)
    pub fn processes() -> Vec<Proc> {
        let one = |r: super::Running| {
            let p = super::see(r)?;
            let (argv, cwd) = (p.argv.clone(), p.cwd.clone());
            Some(Proc { pid: r.pid, parent: r.parent, start: r.start, argv, cwd, env: p })
        };
        super::running().into_iter().filter(|r| r.pid != std::process::id()).filter_map(one).collect()
    }

    /// `pid` が、`start` に立ったもののままなら、シグナルを送る
    pub fn signal(pid: u32, start: u64, signal: i32) {
        if super::process_start(pid) == Some(start) {
            unsafe { libc::kill(pid as i32, signal) };
        }
    }
}

/// 今動いている、自分のユーザーのプロセスと、立てたときの引数・環境(読めないものは除く)
pub(crate) struct Seen {
    pub pid: u32,
    /// 立ってからの長さ
    pub age_ms: u64,
    pub argv: Vec<String>,
    /// 作業フォルダ(読めなければ無し)
    pub cwd: Option<std::path::PathBuf>,
    env: Vec<Vec<u8>>,
}

impl Seen {
    pub fn env(&self, name: &str) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        let v = self.env.iter().find_map(|e| e.strip_prefix(name.as_bytes())?.strip_prefix(b"="))?;
        (!v.is_empty()).then(|| std::ffi::OsStr::from_bytes(v).into())
    }

    /// 環境が読めたか(macOS の標準のものは、引数だけが読める)
    pub fn has_env(&self) -> bool {
        self.env.iter().any(|e| e.contains(&b'='))
    }

    /// 場所を書いた変数。相対なら、そのプロセスの作業フォルダから引く(分からなければ None)
    pub fn path(&self, name: &str) -> Option<std::path::PathBuf> {
        let p = self.env(name)?;
        if p.is_absolute() { Some(p) } else { Some(self.cwd.as_ref()?.join(p)) }
    }
}

impl Seen {
    /// 引数 `arg` が場所なら、その本当の場所(`--manifest-path=…` のような形も。相対なら、作業フォルダから引く)
    pub fn place(&self, arg: &str) -> Option<std::path::PathBuf> {
        let arg = arg.split_once('=').filter(|_| arg.starts_with('-')).map_or(arg, |(_, v)| v);
        let at = std::path::Path::new(arg);
        let at = if at.is_absolute() { at.to_path_buf() } else { self.cwd.as_ref()?.join(at) };
        arg.contains('/').then(|| std::fs::canonicalize(at).ok()).flatten()
    }
}

pub(crate) fn seen() -> Vec<Seen> {
    running().into_iter().filter_map(see).collect()
}

/// 1つを見る。読めなければ None
pub(crate) fn see(r: Running) -> Option<Seen> {
    let (argv, env) = args_env(r.pid)?;
    let argv = argv.iter().map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    Some(Seen { pid: r.pid, age_ms: age_ms(r.start), argv, cwd: cwd(r.pid), env })
}

/// 動いているプロセスの、引数を並べたものと、作業フォルダ(環境を見せないものも含む)
pub(crate) fn traces() -> Vec<String> {
    let one = |r: Running| {
        let args = argv(r.pid).map(|a| a.join(" "));
        [args, cwd(r.pid).map(|d| format!("{}/", d.display()))]
    };
    running().into_iter().flat_map(one).flatten().collect()
}

/// いま動いているものと、それぞれが使っている場所。消す前に「使っているか」を見るところは、どれもこれで見る
pub(crate) struct Now {
    /// コマンドの行と、作業フォルダ(環境を見せないものも含む)
    text: String,
    /// 引数の読めたもの
    pub all: Vec<Seen>,
    /// 実行ファイルの本当の場所(引数や環境が読めないものも含む)
    exes: Vec<std::path::PathBuf>,
}

impl Now {
    pub fn look() -> anyhow::Result<Now> {
        let text = traces().join("\n");
        // 自分がいるはずなので、空なら読めていない
        anyhow::ensure!(!text.is_empty(), "動いているものを調べられない");
        let exes = running().iter().filter_map(|r| crate::client::process_exe(r.pid)).collect();
        Ok(Now { text, all: seen(), exes })
    }

    /// `dir` の中を使っているものがあるか:中のものを指すコマンド・中を作業フォルダにしたもの・中の実行ファイルを動かしているもの
    /// (別の名前のリンク越しでも)・中へ組み立てる cargo。`dir` そのものを引数にしただけのもの(片付けを頼むコマンドなど)は、
    /// 数えない
    pub fn uses(&self, dir: &std::path::Path) -> bool {
        let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
        let named = [dir, &real].iter().any(|p| self.text.contains(&format!("{}/", p.display())));
        named
            || self.exes.iter().any(|e| e.starts_with(&real))
            || self.all.iter().any(|p| {
                let to = |n: &&str| {
                    p.path(n).and_then(|d| std::fs::canonicalize(d).ok()).is_some_and(|d| d.starts_with(&real))
                };
                ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"].iter().any(to)
                    || p.argv.iter().filter_map(|a| p.place(a)).any(|a| a != real && a.starts_with(&real))
            })
    }
}

/// プロセスの作業フォルダ
#[cfg(target_os = "macos")]
fn cwd(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let got =
        unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
    // 場所は、全部が 0 で埋まった `MAXPATHLEN` の長さの欄に入る(libc の型は、それを 32 ずつに割っている)
    let path: Vec<u8> = info.pvi_cdir.vip_path.iter().flatten().map(|c| *c as u8).take_while(|c| *c != 0).collect();
    (got == size && !path.is_empty()).then(|| std::ffi::OsStr::from_bytes(&path).into())
}

#[cfg(not(target_os = "macos"))]
fn cwd(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// 立った時刻のそのままの値から、立ってからの長さを出す
#[cfg(target_os = "macos")]
pub(crate) fn age_ms(start: u64) -> u64 {
    crate::store::now_ms().saturating_sub(start / 1000)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn age_ms(start: u64) -> u64 {
    let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let up: f64 = up.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    ((up * 1000.0) as u64).saturating_sub(start * 1000 / tick)
}

/// macOS が、アプリとその子孫をまとめる番号(coalition)。子は親のものを継ぎ、親がいなくなっても変わらない。`open` で
/// 立てたアプリは launchd が立てるので、別の番号になる。分からなければ None
#[cfg(target_os = "macos")]
pub(crate) fn coalition(pid: u32) -> Option<u64> {
    // libc に無い。XNU の bsd/sys/proc_info.h の PROC_PIDCOALITIONINFO と struct proc_pidcoalitioninfo
    const PROC_PIDCOALITIONINFO: libc::c_int = 20;
    let mut info = [0u64; 5];
    let size = size_of_val(&info) as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(pid as libc::c_int, PROC_PIDCOALITIONINFO, 0, info.as_mut_ptr().cast(), size) };
    (n == size && info[0] != 0).then_some(info[0])
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn coalition(_: u32) -> Option<u64> {
    Some(0)
}

/// 段の印を渡す環境変数
pub(crate) const MARK_ENV: &str = "GARENNE_STEP_MARK";

/// 流すコマンド1つごとの、当てられない印。値の後ろに、立てた側の coalition を付ける(`open` は環境をアプリに渡すので、
/// 段が開いた人のブラウザなどにも印が付く。それを止めないように)。coalition が分からなければ、印では何も止めない
pub(crate) fn new_mark() -> anyhow::Result<String> {
    let of = coalition(std::process::id()).map(|c| c.to_string()).unwrap_or_default();
    Ok(format!("{}-{of}", crate::session::random_base36(12)?))
}

/// 段のコマンドと、その子孫。別のプロセスグループに移ったものも、親が先に終わったものも覚えておき、まとめて止める。
///
/// 数えるのは、覚えたものの子(PID と立った時刻で見分ける)と、印の付いたもの。見る間もなく親を離れて、環境も読めない
/// もの(macOS の標準のもの)は見つけられない
pub(crate) struct Family {
    /// PID と立った時刻
    seen: std::collections::HashMap<u32, u64>,
    /// 終わるよう頼んだ(SIGTERM を送った)もの
    asked: std::collections::HashSet<(u32, u64)>,
    mark: Option<String>,
    /// `whole` の頭の親(頭が終わったあとも、同じ親の隣のものを見分けるため)
    beside: Option<u32>,
}

impl Family {
    /// `root` は、頭の PID と、立てたときに見た立った時刻(あとから引き直すと、番号を使い回した別のものを頭とみなす)
    pub fn new(root: Option<(u32, u64)>, mark: Option<&str>) -> Family {
        Family { seen: root.into_iter().collect(), asked: Default::default(), mark: mark.map(Into::into), beside: None }
    }

    /// 人が止めるコマンド `root` と、一緒に止めるもの。子孫と、コマンドがグループの頭なら、同じグループで親と離れて残ったもの。
    /// グループのほかのもの(シェルのパイプでつないだ `tee` など)は、`root` のものではないので含めない
    pub fn whole(root: (u32, u64)) -> Family {
        let mut f = Family::new(Some(root), None);
        f.look_whole(root.0);
        f
    }

    /// 同じく、いまの分を覚え直す
    pub fn look_whole(&mut self, root: u32) {
        let all = running();
        // 離れたものの親は、1 か、Linux では `systemd --user` など。`root` と同じ親のもの(パイプの隣)と、グループの中に親がいるものは違う
        self.beside = self.beside.or_else(|| Some(all.iter().find(|p| p.pid == root)?.parent));
        let beside = self.beside;
        // 親が分からなければ、1 のものだけにする(隣のものを巻き込まないように)
        let alone =
            |parent: u32| parent == 1 || (beside.is_some_and(|b| b != parent) && group_of(parent) != Some(root));
        let left = |p: &&Running| p.pid != root && group_of(p.pid) == Some(root) && alone(p.parent);
        self.seen.extend(all.iter().filter(left).map(|p| (p.pid, p.start)));
        self.add(&all);
    }

    pub fn has(&self, pid: u32) -> bool {
        self.seen.contains_key(&pid)
    }

    /// 前に止め切れなかったものを足す(もういなければ、次に見たときに忘れる)
    pub fn also(&mut self, left: &[(u32, u64)]) {
        self.seen.extend(left.iter().copied());
    }

    /// 今の子孫を覚える
    pub fn look(&mut self) {
        self.add(&running());
    }

    /// 印の付いたものと、その子孫も覚える(環境を引くので、`look` より重い。止める前に使う)
    pub fn look_all(&mut self) {
        self.look_marked();
    }

    fn look_marked(&mut self) -> Vec<Running> {
        let all = running();
        self.add(&all);
        self.add_marked(&all);
        self.add(&all);
        all
    }

    /// 覚えたものを、親が先になるように並べる。子から先に止めると、シェルは自分への合図が届く前に次のコマンドへ進み、途中で
    /// 止めたのに、成功で終わることがある(`sleep 600; :` など)
    fn parents_first(&self, all: &[Running]) -> Vec<(u32, u64)> {
        let parent: std::collections::HashMap<u32, u32> = all.iter().map(|p| (p.pid, p.parent)).collect();
        let depth = |pid: u32| {
            let up = std::iter::successors(Some(pid), |p| parent.get(p).copied().filter(|p| self.seen.contains_key(p)));
            up.take(self.seen.len()).count()
        };
        let mut v: Vec<(u32, u64)> = self.seen.iter().map(|(p, s)| (*p, *s)).collect();
        v.sort_by_key(|(pid, start)| (depth(*pid), *start, *pid));
        v
    }

    fn add(&mut self, all: &[Running]) {
        // 終わったものは忘れる(番号を使い回した別のものの子を、数えないように)
        let now: std::collections::HashMap<u32, u64> = all.iter().map(|p| (p.pid, p.start)).collect();
        self.seen.retain(|pid, start| now.get(pid) == Some(start));
        let me = std::process::id();
        loop {
            let new: Vec<_> = all
                .iter()
                .filter(|p| p.pid != me && !self.seen.contains_key(&p.pid))
                .filter(|p| self.seen.get(&p.parent).is_some_and(|start| *start <= p.start))
                .map(|p| (p.pid, p.start))
                .collect();
            if new.is_empty() {
                return;
            }
            self.seen.extend(new);
        }
    }

    /// 印の付いたものを覚える
    fn add_marked(&mut self, all: &[Running]) {
        let Some(mark) = &self.mark else { return };
        let Some(of) = mark.rsplit_once('-').and_then(|(_, c)| c.parse().ok()) else { return };
        let var = format!("{MARK_ENV}={mark}");
        let me = std::process::id();
        let marked = |p: &&Running| p.pid != me && coalition(p.pid) == Some(of) && has_env(p.pid, &var);
        self.seen.extend(all.iter().filter(marked).map(|p| (p.pid, p.start)));
    }

    /// 覚えたものに、終わるよう1度だけ頼む
    pub fn ask(&mut self) {
        for (pid, start) in self.parents_first(&running()) {
            if pid > 1 && process_start(pid) == Some(start) && self.asked.insert((pid, start)) {
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            }
        }
    }

    /// 子孫(いま増えたものも)が、まだ残っているか
    pub fn left(&mut self) -> bool {
        self.look();
        !self.seen.is_empty()
    }

    /// 残っているものを全部止める。止めるあいだに増えたものも止め、`wait` のうちに止め切れなかったものの PID と立った時刻を返す
    /// (いなくなれば空)。
    /// 半分の時間までは、自分で後始末をして終わるのを待つ(git が裏で流す掃除などが、ロックのファイルを残さないように)
    pub fn stop(&mut self, wait: std::time::Duration) -> Vec<(u32, u64)> {
        let begin = std::time::Instant::now();
        loop {
            let all = self.look_marked();
            if self.seen.is_empty() {
                return Vec::new();
            }
            let force = begin.elapsed() >= wait / 2;
            for (pid, start) in self.parents_first(&all) {
                // 一覧を見てから番号が使い回されていないかを、直前にも確かめる
                let ours = pid > 1 && process_start(pid) == Some(start);
                if ours && (self.asked.insert((pid, start)) || force) {
                    unsafe { libc::kill(pid as i32, if force { libc::SIGKILL } else { libc::SIGTERM }) };
                }
            }
            if begin.elapsed() >= wait {
                let mut left: Vec<(u32, u64)> = self.seen.iter().map(|(p, s)| (*p, *s)).collect();
                left.sort_unstable();
                return left;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::process::{Child, Command};
    use std::time::Duration;

    /// 実行ファイルを写す。自分で写すと、並んで立った別のテストの子が、書き込み用に開いたものを受け継いでいるあいだ、起こせない
    /// (Text file busy)ので、別のプロセスに写させる
    pub fn copy_exe(from: &std::path::Path, to: &std::path::Path) {
        assert!(std::process::Command::new("cp").arg(from).arg(to).status().unwrap().success());
    }

    /// 試しに動かしておくもの。手を放すと、止めて回収する(途中で試験が落ちても残らない)
    pub(crate) struct Kid(std::process::Child);

    impl Drop for Kid {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Kid {
        fn new(c: &mut std::process::Command) -> Kid {
            use std::process::Stdio;
            c.env_remove("CARGO_TARGET_DIR").current_dir("/").stdin(Stdio::piped()).stdout(Stdio::null());
            let kid = Kid(c.spawn().unwrap());
            // Linux では、立てた直後の引数が、空か、別のものに見えることがある(混んだ機械で、10 回に1回ほど)。渡したものが見えるまで待つ
            let last = c.get_args().last().unwrap().to_str().unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(60);
            while !argv(kid.0.id()).is_some_and(|a| a.iter().any(|a| a == last)) {
                assert!(std::time::Instant::now() < until, "引数が見えない");
                std::thread::sleep(Duration::from_millis(1));
            }
            kid
        }

        /// この試験の実行ファイル(の写しか、リンク)`exe` を、親が手を放すまで待たせる。`PATH` から名前だけで立てたときのように、
        /// 引数には場所を出さない
        pub fn waiting(exe: &std::path::Path, env: &[(&str, &std::path::Path)]) -> Kid {
            use std::os::unix::process::CommandExt;
            let args = ["--exact", "claude_tmp::tests::waits_for_the_parent", "--ignored"];
            Kid::new(std::process::Command::new(exe).arg0("tool").args(args).envs(env.iter().copied()))
        }

        /// `name` という名前で、引数 `arg` を付けて立てたように見えるもの
        pub fn named(name: &str, arg: &str) -> Kid {
            use std::os::unix::process::CommandExt;
            // シェルの中で sleep を起動すると、手を放したときに、シェルだけが止まって sleep が残る。標準入力を、シェルだけで待つ
            Kid::new(std::process::Command::new("sh").arg0(name).args(["-c", "read _; :", "x", arg]))
        }
    }

    fn sleep(mark: Option<&str>) -> Child {
        let mut c = Command::new("sleep");
        c.arg("60").env_remove(MARK_ENV);
        c.envs(mark.map(|m| (MARK_ENV, m))).spawn().unwrap()
    }

    /// 途中で止めたものが、成功で終わらない(子が先に死ぬと、シェルは自分への合図の前に次へ進み、0 で終わってしまう)
    #[test]
    fn a_stopped_shell_does_not_end_in_success() {
        for _ in 0..20 {
            let mut c = Command::new("sh").args(["-c", "(sleep 60; :); :"]).spawn().unwrap();
            let start = process_start(c.id()).unwrap();
            let mut f = Family::new(Some((c.id(), start)), None);
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while f.seen.len() < 3 {
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
                f.look();
            }
            // 見届けないと、終わったものが残って見える
            let wait = std::thread::spawn(move || c.wait().unwrap());
            assert!(f.stop(Duration::from_secs(5)).is_empty());
            assert!(!wait.join().unwrap().success());
        }
    }

    /// 本体を立てたものを止めても、本体が立てたほかのものは含めない
    #[test]
    fn what_the_core_started_is_not_under_who_started_the_core() {
        let me = std::process::id();
        let p = |pid, parent| Running { pid, parent, start: 1, tty: false };
        let mut f = Family::new(Some((7, 1)), None);
        f.add(&[p(7, 1), p(6, 7), p(me, 7), p(8, me), p(9, 8)]);
        assert!(f.has(7) && f.has(6) && !f.has(me) && !f.has(8) && !f.has(9));
    }

    /// 5 秒のうちに終わるか
    fn killed(c: &mut Child) -> bool {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < until {
            if c.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn only_descendants_seen_with_the_same_start_are_counted() {
        let p = |pid, parent, start| Running { pid, parent, start, tty: false };
        let mut f = Family::new(Some((10, 100)), None);
        f.add(&[p(10, 1, 100), p(12, 11, 102), p(11, 10, 101), p(20, 1, 50)]);
        assert_eq!(f.seen, [(10, 100), (11, 101), (12, 102)].into());
        // 親が終わっても、覚えた子は忘れない。使い回された番号(11)と、その子は数えない
        f.add(&[p(12, 1, 102), p(11, 1, 200), p(13, 11, 201), p(14, 12, 202)]);
        assert_eq!(f.seen, [(12, 102), (14, 202)].into());
    }

    #[test]
    fn parents_are_asked_to_end_before_their_children() {
        // 番号も、立った時刻も、親子の順の当てにならない(番号は使い回され、時刻は同じ刻みになる)
        let p = |pid, parent| Running { pid, parent, start: 100, tty: false };
        let all = [p(50, 1), p(9, 50), p(40, 9), p(3, 40), p(20, 50), p(7, 1)];
        let mut f = Family::new(Some((50, 100)), None);
        f.add(&all);
        // 親が先に終わって離れたもの
        f.also(&[(7, 100)]);
        let order: Vec<u32> = f.parents_first(&all).into_iter().map(|(pid, _)| pid).collect();
        assert_eq!(order, [7, 50, 9, 20, 40, 3]);
    }

    #[test]
    fn only_the_same_mark_from_the_same_place_is_stopped() {
        let mark = new_mark().unwrap();
        let (value, of) = mark.rsplit_once('-').unwrap();
        // 別の段の印・印の無いもの・引数に同じ文があるだけのもの・`open` で立てたアプリのように、出どころの違うもの
        let elsewhere = format!("{value}-{}", of.parse::<u64>().unwrap() + 1);
        let script = format!("sleep 60; : {MARK_ENV}={mark}");
        let mut others = [
            sleep(Some(&new_mark().unwrap())),
            sleep(None),
            Command::new("sh").args(["-c", &script, &format!("{MARK_ENV}={mark}")]).spawn().unwrap(),
            sleep(Some(&elsewhere)),
        ];
        let mut ours = sleep(Some(&mark));
        std::thread::sleep(Duration::from_millis(200));
        for m in [&mark, &elsewhere] {
            assert!(Family::new(None, Some(m)).stop(Duration::from_secs(5)).is_empty());
        }
        assert!(killed(&mut ours));
        let left: Vec<bool> = others.iter_mut().map(|c| c.try_wait().unwrap().is_none()).collect();
        for c in &mut others {
            // `sh` の子も残さない
            Family::new(process_start(c.id()).map(|s| (c.id(), s)), None).stop(Duration::from_secs(5));
            let _ = c.wait();
        }
        assert_eq!(left, [true; 4]);
    }

    #[test]
    fn they_are_asked_to_end_before_being_killed() {
        let mark = new_mark().unwrap();
        let f = std::env::temp_dir().join(format!("garenne-family-{}", std::process::id()));
        let of = |script: &str| {
            let mut c = Command::new("sh").args(["-c", script, "sh"]).arg(&f).env(MARK_ENV, &mark).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let root = (c.id(), process_start(c.id()).unwrap());
            assert!(Family::new(Some(root), None).stop(Duration::from_secs(2)).is_empty());
            c.wait().unwrap()
        };
        // 後始末をして終わる。聞かないものは止める
        let s = of("trap 'echo bye > \"$1\"; exit 0' TERM; while :; do sleep 0.05; done");
        assert_eq!((s.code(), std::fs::read_to_string(&f).unwrap().as_str()), (Some(0), "bye\n"));
        let s = of("trap '' TERM; while :; do sleep 0.05; done");
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&s), Some(libc::SIGKILL));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn process_start_is_stable_for_the_same_process() {
        let me = process_start(std::process::id()).expect("自分の立った時刻が分からない");
        assert_eq!((process_start(std::process::id()), my_start()), (Some(me), Some(me)));
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        let other = process_start(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(other.is_some_and(|o| o >= me), "{other:?} {me}");
    }
}
