//! 重い検査を、別の Mac に送って流す。別の Mac は、手元の別のフォルダに見立て、SSH は振りにする

use crate::harness::{Launcher, git_in, ok};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Far {
    dir: PathBuf,
}

impl Drop for Far {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Far {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("garenne-far-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["config/garenne", "home", "repo/sub"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let f = Far { dir };
        f.write(
            "config/garenne/places.toml",
            "[place.studio]\nconnect = \"ssh\"\nhost = \"ci@mini\"\ndata = \"private\"\n",
        );
        // 指定を読み飛ばし、相手の名前を捨てて、残りを向こうの口に渡す。`down` があればつながらず、`cut` に書いた秒で切れる
        f.write(
            "ssh",
            &format!(
                "#!/bin/sh\nd='{d}'\n[ -e \"$d/down\" ] && exit 255\n\
                 while [ $# -gt 0 ]; do case \"$1\" in -o|-i|-p) shift 2;; -*) shift;; *) break;; esac; done\n\
                 [ \"$1\" = ci@mini ] || exit 254\nshift\n\
                 echo \"$*\" >> \"$d/calls\"\n\
                 case \"$*\" in git-receive-pack*) [ -e \"$d/full\" ] && {{ echo 'Error: {full}空きが足りない' >&2; exit 1; }};; esac\n\
                 export SSH_ORIGINAL_COMMAND=\"$*\" HOME=\"$d/home\"\n\
                 if [ -e \"$d/cut\" ]; then ( sleep \"$(cat \"$d/cut\")\"; kill $$ ) >/dev/null 2>&1 </dev/null & fi\n\
                 exec '{g}' far serve $(cat \"$d/tidy\")\n",
                d = f.dir.display(),
                full = garenne::far::FULL,
                g = env!("CARGO_BIN_EXE_garenne")
            ),
        );
        // テストを動かす機械の空きには左右されないように
        f.write("tidy", "--room-gb 0");
        f.write("nix", &format!("#!/bin/sh\necho \"$*\" >> '{}/gc'\n", f.dir.display()));
        for x in ["ssh", "nix"] {
            std::fs::set_permissions(f.dir.join(x), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git_in(&f.repo(), &["init", "-q", "-b", "main"]);
        f.write("repo/.gitignore", "/target\n/junk\n");
        f.write("repo/a.txt", "one\n");
        f.write("repo/sub/b.txt", "b\n");
        git_in(&f.repo(), &["add", "-A"]);
        git_in(&f.repo(), &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "1"]);
        f
    }

    fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    fn write(&self, at: &str, text: &str) {
        std::fs::write(self.dir.join(at), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
        c.arg("far").args(args).current_dir(self.repo());
        c.env("XDG_CONFIG_HOME", self.dir.join("config")).env("GARENNE_SSH", self.dir.join("ssh"));
        c.env("GARENNE_FAR_GIVE_UP_MS", "3000");
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn spawn(&self, script: &str) -> Child {
        self.command(&["run", "studio", "--", "sh", "-c", script]).spawn().unwrap()
    }

    fn run(&self, script: &str) -> Output {
        self.spawn(script).wait_with_output().unwrap()
    }

    fn wait(&self, at: &str) {
        let end = Instant::now() + Duration::from_secs(30);
        while !self.dir.join(at).exists() {
            assert!(Instant::now() < end, "{at} ができない");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn jobs(&self) -> Vec<PathBuf> {
        let all = std::fs::read_dir(self.dir.join("home/garenne-far/jobs"));
        all.map(|d| d.map(|e| e.unwrap().path()).collect()).unwrap_or_default()
    }
}

fn text(o: &Output) -> (String, String) {
    (String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

#[test]
fn what_is_here_now_runs_there_and_looks_the_same() {
    let f = Far::new("same");
    ok(&f.command(&["check", "studio"]).output().unwrap());
    // commit していない変更・消したもの・新しいファイルも、そのまま届く
    f.write("repo/a.txt", "two\n");
    f.write("repo/new.txt", "new\n");
    std::fs::remove_file(f.repo().join("sub/b.txt")).unwrap();
    std::fs::create_dir_all(f.repo().join("junk")).unwrap();
    let before = git_in(&f.repo(), &["status", "--porcelain"]);
    let o = f.run("cat a.txt new.txt; ls sub junk 2>/dev/null; pwd; echo err >&2; mkdir -p target junk; touch target/t junk/j; exit 7");
    let (out, err) = text(&o);
    assert_eq!((o.status.code(), err.as_str()), (Some(7), "err\n"), "{out}");
    let place = std::fs::canonicalize(f.dir.join("home/garenne-far/slots/0")).unwrap();
    assert_eq!(out, format!("two\nnew\n{}\n", place.display()));
    // 手元には触らない
    assert_eq!(git_in(&f.repo(), &["status", "--porcelain"]), before);

    // 次に流すときは、組み立ての途中のもの(target)だけが残り、前の中身は混ざらない
    std::fs::remove_file(f.repo().join("new.txt")).unwrap();
    let o = f.run("cat a.txt; ls new.txt junk; ls target; git status --porcelain");
    assert_eq!(text(&o).0, "two\nt\n");
    // 下のフォルダから流すと、向こうでも同じところで流れる
    std::fs::create_dir_all(f.repo().join("sub")).unwrap();
    f.write("repo/sub/c.txt", "c\n");
    let o = f.command(&["run", "studio", "--", "ls"]).current_dir(f.repo().join("sub")).output().unwrap();
    assert_eq!(text(&o), ("c.txt\n".into(), String::new()));
    // 前に残したものを、いまの .gitignore が無視しなければ、残さない。壊れた作業場所は、作り直す
    f.write("repo/.gitignore", "/junk\n");
    f.write("home/garenne-far/slots/0/.git/index.lock", "");
    assert_eq!(text(&f.run("ls target; cat a.txt")).0, "two\n");
    // 流したものが、git の設定や印を変えても、書けないフォルダを残しても、次に流すものには及ばない
    let spoil = "git config core.autocrlf true; git config core.hooksPath .h; git update-index --skip-worktree a.txt; \
                 echo bad > a.txt; mkdir -p junk/d; touch junk/d/f; chmod 555 junk/d";
    ok(&f.run(spoil));
    assert_eq!(text(&f.run("cat a.txt; ls junk; git config core.hooksPath")).0, "two\n");
    // `git add` のすぐあとに変えたものも、見落とさない
    f.write("repo/a.txt", "abc\n");
    git_in(&f.repo(), &["add", "a.txt"]);
    f.write("repo/a.txt", "xyz\n");
    assert_eq!(text(&f.run("cat a.txt")).0, "xyz\n");
    // シグナルで落ちたことも、無いコマンドも、手元と同じに見える
    assert_eq!(f.run("kill -TERM $$").status.signal(), Some(libc::SIGTERM));
    let o = f.command(&["run", "studio", "--", "/nai/command"]).output().unwrap();
    assert_eq!(o.status.code(), Some(127));
}

#[test]
fn a_full_disk_there_is_cleaned_first_and_never_taken_as_passed() {
    let f = Far::new("disk");
    let (slot, gc) = (f.dir.join("home/garenne-far/slots/0"), f.dir.join("gc"));
    // 空きがあれば、作業場所は残り、Nix には触らない
    ok(&f.run("mkdir target; echo t > target/t; [ \"$CARGO_INCREMENTAL\" = 0 ]"));
    assert!(slot.join("target/t").exists() && !gc.exists());

    // 許されていなければ、足りなくても、上限を超えても、何も消さない
    let d = f.dir.display();
    let lots = format!("--room-gb {}", u64::MAX);
    f.write("tidy", &format!("{lots} --slot-gb 0"));
    let o = f.run(&format!("touch '{d}/ran'"));
    let err = text(&o).1;
    assert!(o.status.code() == Some(125) && err.contains("片付けは許されていない"), "{err}");
    f.write("tidy", "--room-gb 0 --slot-gb 0");
    ok(&f.run("true"));
    assert!(slot.join("target/t").exists() && !gc.exists() && !f.dir.join("ran").exists());
    // `nix` は、探さずに、書かれた場所のものだけを使う
    f.write("tidy", "--clean-nix nix");
    assert_ne!(f.run("true").status.code(), Some(0));
    f.write("tidy", "--room-gb 0");

    // 流しているものがあるあいだは、足りなくても何も消さない
    let had = f.jobs().len();
    let first = f.spawn(&format!("touch '{d}/began'; while [ ! -e '{d}/go' ]; do sleep 0.05; done; cat target/t"));
    f.wait("began");
    f.write("tidy", &format!("{lots} --clean-slots --clean-nix {d}/nix"));
    let second = f.spawn(&format!("touch '{d}/ran'"));
    let end = Instant::now() + Duration::from_secs(30);
    while f.jobs().len() < had + 2 {
        assert!(Instant::now() < end, "2つめが届かない");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(1));
    assert!(slot.join("target/t").exists() && !gc.exists());
    f.write("go", "");
    let o = first.wait_with_output().unwrap();
    assert_eq!((o.status.code(), text(&o).0.as_str()), (Some(0), "t\n"));

    // 終われば片付ける。それでも足りなければ、流さずに、わけを言って失敗にする
    let o = second.wait_with_output().unwrap();
    let err = text(&o).1;
    assert!(o.status.code() == Some(125) && err.contains("ディスクの空きが足りない"), "{err}");
    assert!(!f.dir.join("ran").exists() && !slot.exists());
    assert!(std::fs::read_to_string(&gc).unwrap().contains("store gc --max "));

    // 上限を超えた作業場所は、次に残さない。前後の空きは、残る
    f.write("tidy", "--room-gb 0 --slot-gb 0 --clean-slots");
    ok(&f.run("true"));
    let seen = text(&f.command(&["check", "studio"]).output().unwrap()).0;
    assert!(
        !slot.exists() && seen.contains("上限を超えたか、空きが足りないので消した") && seen.contains("disk.free = "),
        "{seen}"
    );

    // Nix の片付けが失敗したら、片付けたとは言わない
    f.write("nix", "#!/bin/sh\nexit 1\n");
    f.write("tidy", &format!("{lots} --clean-nix {d}/nix"));
    let err = text(&f.run("true")).1;
    assert!(err.contains("Nix の片付けは失敗した") && !err.contains("作業場所を片付けた"), "{err}");
    // 作業場所が、行き先の無いリンクに替わっていても、作り直して流す
    f.write("tidy", "--room-gb 0");
    std::os::unix::fs::symlink(f.dir.join("nai"), &slot).unwrap();
    ok(&f.run("true"));
    // 行き先があっても、先のものには触らずに、リンクだけを外す。片付けも止まらない
    let link = || {
        std::fs::remove_dir_all(&slot).unwrap();
        std::os::unix::fs::symlink(f.dir.join("home"), &slot).unwrap();
    };
    link();
    f.write("home/mine", "x");
    assert!(text(&f.run("pwd -P")).0.trim_end().ends_with("slots/0"));
    link();
    f.write("tidy", &format!("{lots} --clean-slots"));
    assert!(text(&f.run("true")).1.contains("作業場所を片付けた"));
    assert!(std::fs::symlink_metadata(&slot).is_err() && f.dir.join("home/mine").exists());
}

#[test]
fn cleaning_there_never_runs_beside_a_check() {
    let f = Far::new("beside");
    let d = f.dir.display();
    let lots = format!("--room-gb {}", u64::MAX);
    // 流す側(`far work`)だけを落とす。流していたものは残る
    let kill_work = |job: &str| {
        let pid = f.jobs().into_iter().find(|j| std::fs::read_to_string(j.join("start.json")).unwrap().contains(job));
        let pid = std::fs::read_to_string(pid.unwrap().join("pid")).unwrap();
        assert_eq!(unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) }, 0);
    };

    // 消してよいものが無ければ、ほかの検査を待たずに、すぐ断る
    let mut first =
        f.spawn(&format!("touch '{d}/began'; for i in $(seq 600); do [ -e '{d}/go' ] && break; sleep 0.05; done"));
    f.wait("began");
    f.write("tidy", &lots);
    assert_eq!(f.run("true").status.code(), Some(125));
    assert!(first.try_wait().unwrap().is_none(), "先の検査が終わるのを待った");
    f.write("go", "");
    ok(&first.wait_with_output().unwrap());

    // 流す側だけが落ちて残ったものは、Nix の片付けの前に落とす
    f.write("tidy", "--room-gb 0");
    let left = f.spawn(&format!("while :; do echo x >> '{d}/beat'; sleep 0.02; done"));
    f.wait("beat");
    kill_work("beat");
    assert_eq!(left.wait_with_output().unwrap().status.code(), Some(125));
    let nix = format!(
        "#!/bin/sh\na=$(wc -c < '{d}/beat'); sleep 0.5; [ \"$a\" = \"$(wc -c < '{d}/beat')\" ] || touch '{d}/beside'\ntouch '{d}/gc'\n"
    );
    f.write("nix", &nix);
    f.write("tidy", &format!("{lots} --clean-nix {d}/nix"));
    assert!(f.dir.join("home/garenne-far/slots/0.group").exists());
    assert_eq!(f.run("true").status.code(), Some(125));
    assert!(f.dir.join("gc").exists() && !f.dir.join("beside").exists());

    // 検査が別のプロセスグループに残したものは、終わるときに止める
    f.write("tidy", "--room-gb 0");
    std::fs::remove_file(f.dir.join("beat")).unwrap();
    let away = format!("set -m; (while :; do echo x >> '{d}/beat'; sleep 0.02; done) >/dev/null 2>&1 </dev/null &");
    ok(&f.run(&format!("{away} while [ ! -e '{d}/beat' ]; do sleep 0.02; done; sleep 1")));
    let size = || std::fs::metadata(f.dir.join("beat")).unwrap().len();
    let was = size();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(size(), was);

    // 止められないものが残っていれば、その作業場所は消さないし、Nix も片付けない。ほかの作業場所では流せる
    std::fs::remove_file(f.dir.join("gc")).unwrap();
    let slot = f.dir.join("home/garenne-far/slots/0");
    let refused = || {
        f.write("tidy", &format!("{lots} --clean-slots --clean-nix {d}/nix"));
        let err = text(&f.run("true")).1;
        assert!(err.contains("まだ使っている") && slot.exists() && !f.dir.join("gc").exists(), "{err}");
        // 使っていない作業場所は、消す
        assert!(!slot.with_file_name("1").exists());
        f.write("tidy", "--room-gb 0");
        assert!(text(&f.run("pwd")).0.trim_end().ends_with("slots/1"));
    };
    // 引き継いだロックを持っている
    let users = std::fs::File::open(slot.with_extension("users")).unwrap();
    assert_eq!(unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&users), libc::LOCK_EX | libc::LOCK_NB) }, 0);
    refused();
    drop(users);
    // ロックは閉じたが、中を作業フォルダにしている
    assert!(!slot.with_extension("group").exists(), "終わった検査の記録が残っている");
    let mut inside = Command::new("sleep").arg("600").current_dir(&slot).spawn().unwrap();
    refused();
    inside.kill().unwrap();
    inside.wait().unwrap();
    assert!(text(&f.run("pwd")).0.trim_end().ends_with("slots/0"));

    // 片付けている途中で流す側が落ちても、片付けが終わるまで、次の検査は始まらない
    f.write("tidy", &format!("{lots} --clean-nix {d}/nix"));
    f.write("nix", &format!("#!/bin/sh\ntouch '{d}/cleaning'\nwhile [ ! -e '{d}/cleaned' ]; do sleep 0.05; done\n"));
    let cut = f.spawn("echo cleaner");
    f.wait("cleaning");
    kill_work("cleaner");
    assert_eq!(cut.wait_with_output().unwrap().status.code(), Some(125));
    f.write("tidy", "--room-gb 0");
    let next = f.spawn(&format!("touch '{d}/next'"));
    std::thread::sleep(Duration::from_secs(1));
    assert!(!f.dir.join("next").exists());
    f.write("cleaned", "");
    ok(&next.wait_with_output().unwrap());

    // 片付けが始められなくても、空きが足りないことは伝わる
    f.write("tidy", &format!("{lots} --clean-nix {d}/nai"));
    let err = text(&f.run("true")).1;
    assert!(err.contains("空きが足りない") && err.contains("Nix の片付けは失敗した: "), "{err}");

    // 作業場所を消したあとに止められたら、Nix の片付けは始めない
    std::fs::remove_file(f.dir.join("cleaning")).unwrap();
    f.write("tidy", &format!("{lots} --clean-slots --clean-nix {d}/nix"));
    let slot = f.dir.join("home/garenne-far/slots/0");
    assert!(slot.exists());
    let c = f.spawn("true");
    let end = Instant::now() + Duration::from_secs(30);
    while slot.exists() {
        assert!(Instant::now() < end, "作業場所が消えない");
        std::thread::sleep(Duration::from_millis(5));
    }
    unsafe { libc::kill(c.id() as i32, libc::SIGINT) };
    assert_eq!(c.wait_with_output().unwrap().status.signal(), Some(libc::SIGINT));
    assert!(!f.dir.join("cleaning").exists());

    // 置き場が外へのリンクに替わっていれば、リンクの先は、消さないし、権限も変えない
    let (slots, out) = (f.dir.join("home/garenne-far/slots"), f.dir.join("out"));
    std::fs::create_dir_all(out.join("0")).unwrap();
    f.write("out/0/x", "x");
    std::fs::set_permissions(out.join("0/x"), std::fs::Permissions::from_mode(0o400)).unwrap();
    std::fs::rename(&slots, f.dir.join("old")).unwrap();
    std::os::unix::fs::symlink(&out, &slots).unwrap();
    f.write("out/1.group", "");
    for may in ["--clean-slots".into(), format!("--clean-nix {d}/nix")] {
        f.write("tidy", &format!("{lots} {may}"));
        assert_eq!(f.run("true").status.code(), Some(125));
    }
    assert!(out.join("1.group").exists() && !f.dir.join("cleaning").exists());
    assert_eq!(std::fs::metadata(out.join("0/x")).unwrap().permissions().mode() & 0o777, 0o400);
}

#[test]
fn a_cut_link_is_read_on_from_where_it_was() {
    let f = Far::new("cut");
    // 1秒ごとに切れても、抜けも重なりも無く、1度だけ流れる
    f.write("cut", "1");
    let count = f.dir.join("count");
    let o = f.run(&format!(
        "echo x >> '{}'; for i in 1 2 3 4 5 6 7 8 9; do echo $i; sleep 0.4; done; exit 3",
        count.display()
    ));
    let (out, err) = text(&o);
    assert_eq!((o.status.code(), out.as_str()), (Some(3), "1\n2\n3\n4\n5\n6\n7\n8\n9\n"), "{err}");
    assert_eq!(std::fs::read_to_string(count).unwrap(), "x\n");
    assert!(err.contains("つなぎが切れた"), "{err}");
    // 終わったあとに読み直しても、長い出力が最後まで届く
    let o = f.run("head -c 9000000 /dev/zero | tr '\\0' x; exit 4");
    assert_eq!((o.status.code(), o.stdout.len()), (Some(4), 9_000_000));
}

#[test]
fn what_is_not_known_is_never_taken_as_passed() {
    let f = Far::new("lost");
    // 流し始める前につながらない
    f.write("down", "");
    let o = f.run("exit 0");
    assert!(o.status.code() == Some(125) && text(&o).1.contains("流していない"), "{o:?}");
    std::fs::remove_file(f.dir.join("down")).unwrap();

    // 流しているあいだにつながらなくなり、戻らない
    let up = f.dir.join("up");
    let c = f.spawn(&format!("touch '{}'; sleep 5", up.display()));
    f.wait("up");
    f.write("down", "");
    // いまのつなぎも切る(読んでいる記録を無くすと、向こうの口が閉じる)
    for job in f.jobs() {
        std::fs::rename(&job, job.with_extension("gone")).unwrap();
    }
    let o = c.wait_with_output().unwrap();
    assert!(o.status.code() == Some(125) && text(&o).1.contains("分からない"), "{o:?}");
    std::fs::remove_file(f.dir.join("down")).unwrap();

    // 向こうで、流す側が落ちた
    std::fs::remove_file(&up).unwrap();
    let late = f.dir.join("late");
    let c = f.spawn(&format!("touch '{}'; sleep 4; touch '{}'", up.display(), late.display()));
    f.wait("up");
    let job = f.jobs().into_iter().find(|j| j.extension().is_none()).unwrap();
    let pid: i32 = std::fs::read_to_string(job.join("pid")).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let o = c.wait_with_output().unwrap();
    assert!(o.status.code() == Some(125) && text(&o).1.contains("居なくなった"), "{o:?}");
    // 残っていたものは、次に同じ場所で流す前に落とす
    ok(&f.run("sleep 5"));
    assert!(!late.exists());

    // 非公開のものを渡してよいと書いていない相手には、送らない
    f.write("config/garenne/places.toml", "[place.studio]\nconnect = \"ssh\"\nhost = \"ci@mini\"\n");
    let o = f.run("exit 0");
    assert!(o.status.code() == Some(125) && text(&o).1.contains("公開のもの"), "{o:?}");
    // 相手が決まっていなくても、流していないと分かる
    std::fs::remove_file(f.dir.join("config/garenne/places.toml")).unwrap();
    assert_eq!(f.run("exit 0").status.code(), Some(125));
}

#[test]
fn keys_and_huge_files_are_not_sent() {
    let f = Far::new("keys");
    let refused = |why: &str| {
        let o = f.run("exit 0");
        assert!(o.status.code() == Some(125) && text(&o).1.contains(why), "{o:?}");
        assert!(f.jobs().is_empty());
    };
    f.write("repo/.env", "A=1\n");
    refused(".env");
    std::fs::remove_file(f.repo().join(".env")).unwrap();
    f.write("repo/a.txt", &format!("one\nt = ops{}{}\n", "_", "e".repeat(60)));
    refused("a.txt");
    f.write("repo/a.txt", "one\n");
    git_in(&f.repo(), &["update-index", "--assume-unchanged", "a.txt"]);
    refused("assume-unchanged");
    git_in(&f.repo(), &["update-index", "--no-assume-unchanged", "a.txt"]);
    git_in(&f.repo(), &["init", "-q", "inner"]);
    git_in(
        &f.repo().join("inner"),
        &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "1", "--allow-empty"],
    );
    refused("サブモジュール");
    std::fs::remove_dir_all(f.repo().join("inner")).unwrap();
    let lfs = ["version https://git-lfs", "github", "com/spec/v1\n"].join(".");
    f.write("repo/lfs.bin", &lfs);
    refused("LFS");
    std::fs::remove_file(f.repo().join("lfs.bin")).unwrap();
    std::fs::File::create(f.repo().join("big.bin")).unwrap().set_len(51 << 20).unwrap();
    refused("big.bin");
}

#[test]
fn stopping_here_stops_it_there() {
    let f = Far::new("stop");
    let c = f.spawn(&format!(
        "trap 'echo bye; exit 9' INT; touch '{}'; while :; do sleep 0.1; done",
        f.dir.join("up").display()
    ));
    f.wait("up");
    unsafe { libc::kill(c.id() as i32, libc::SIGINT) };
    let o = c.wait_with_output().unwrap();
    assert_eq!((o.status.code(), text(&o).0.as_str()), (Some(9), "bye\n"), "{o:?}");
    // 受けたのと同じシグナルが届く
    let up = f.dir.join("up2");
    let c = f.spawn(&format!(
        "trap 'echo int; exit 1' INT; trap 'echo term; exit 2' TERM; touch '{}'; while :; do sleep 0.1; done",
        up.display()
    ));
    f.wait("up2");
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    assert_eq!(text(&c.wait_with_output().unwrap()).0, "term\n");
    // `nohup` で流したもの(SIGHUP を無視する)は、端末が閉じても続く
    let script = format!("touch '{}'; sleep 1; echo done", f.dir.join("up3").display());
    let far = f.command(&["run", "studio", "--", "sh", "-c", &script]);
    let mut c = Command::new("sh");
    c.args(["-c", "trap '' HUP; exec \"$0\" \"$@\""]).arg(far.get_program()).args(far.get_args());
    c.current_dir(f.repo()).envs(far.get_envs().filter_map(|(k, v)| Some((k, v?))));
    let c = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    f.wait("up3");
    unsafe { libc::kill(c.id() as i32, libc::SIGHUP) };
    assert_eq!(text(&c.wait_with_output().unwrap()).0, "done\n");
}

#[test]
fn the_door_takes_only_what_it_should() {
    let f = Far::new("door");
    let serve = |word: &str, ask: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
        c.args(["far", "serve", "--room-gb", "0"]).env("HOME", f.dir.join("home")).env("SSH_ORIGINAL_COMMAND", word);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut c = c.spawn().unwrap();
        let _ = std::io::Write::write_all(&mut c.stdin.take().unwrap(), ask.as_bytes());
        c.wait_with_output().unwrap()
    };
    for word in ["", "sh", "git-receive-pack '/etc'", "git-upload-pack 'garenne.git'", "garenne-far; sh"] {
        assert!(!serve(word, "").status.success(), "{word}");
    }
    let id = "0".repeat(40);
    let start = |job: &str, dir: &str| {
        let ask = serde_json::json!({"v": 2, "op": "start", "job": job, "commit": id, "tree": id, "dir": dir, "argv": ["true"], "keep": []});
        text(&serve("garenne-far", &format!("{ask}\n"))).0
    };
    for (job, dir) in [("../../../x", ""), ("aaaaaaaaaa", "../.."), ("aaaaaaaaaa", "/etc")] {
        assert!(start(job, dir).contains(r#""t":"no""#), "{job} {dir}");
    }
    let ask = serde_json::json!({"v": 99, "op": "hello"});
    assert!(text(&serve("garenne-far", &format!("{ask}\n"))).0.contains("版が違う"));
    // 同じ番号は1度だけ。中身が違えば断る
    assert!(start("bbbbbbbbbb", "").contains(r#""t":"ok""#) && start("bbbbbbbbbb", "").contains(r#""t":"ok""#));
    assert!(start("bbbbbbbbbb", "sub").contains("違う頼み"));
    // 止める知らせが先に届いたら、あとから頼みが届いても流さない
    let ask = serde_json::json!({"v": 2, "op": "stop", "job": "cccccccccc", "sig": libc::SIGTERM});
    assert!(text(&serve("garenne-far", &format!("{ask}\n"))).0.contains(r#""t":"ok""#));
    assert!(start("cccccccccc", "").contains(r#""t":"ok""#));
    let ask = serde_json::json!({"v": 2, "op": "read", "job": "cccccccccc", "from": 0});
    assert!(text(&serve("garenne-far", &format!("{ask}\n"))).0.contains(r#""signal":15"#));
    // 届いていない中身では、流さない
    let ask = serde_json::json!({"v": 2, "op": "read", "job": "bbbbbbbbbb", "from": 0});
    assert!(text(&serve("garenne-far", &format!("{ask}\n"))).0.contains(r#""t":"failed""#));
}

/// 列から流すと、要ることを満たす先を選んで送る。満たす先が使えなければ、ここへは回さずに待つ
#[test]
fn the_queue_sends_what_cannot_run_here() {
    let f = Far::new("queue");
    let places = "[place.here]\nconnect = \"local\"\nexcept = [\"build\"]\n\
                  [place.studio]\nconnect = \"ssh\"\nhost = \"ci@mini\"\ndata = \"private\"\n";
    let ssh = f.dir.join("ssh");
    // つながらないというわけは、送れなかったあと、相手に聞き直してから列に出る。その間を短くする
    let l = Launcher::with_env(&[("GARENNE_SSH", ssh.to_str().unwrap()), ("GARENNE_SITE_DOWN_POLL_MS", "2000")]);
    // 本体は、列を見るたびに設定を読む
    let config = l.core.dir.join("config");
    std::fs::create_dir_all(config.join("garenne")).unwrap();
    std::fs::write(config.join("garenne/places.toml"), places).unwrap();
    // 相手にもある道具だけを使うものを送る
    let cargo = l.core.dir.join("bin/cargo");
    std::fs::write(&cargo, "#!/bin/sh\necho 'cargo 1.92.0 (振り)'\n").unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |more: &[&str], script: &str| {
        let mut c = crate::queue::queue_command(&l, None, &[more, &["--", "sh", "-c", script]].concat());
        // 組み立ての環境の印があると、送らない
        for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("CARGO_") || k.starts_with("RUST")) {
            c.env_remove(k);
        }
        c.env_remove("NIX_CONFIG");
        c.current_dir(f.repo()).env("XDG_CONFIG_HOME", &config).env("GARENNE_SSH", &ssh);
        c.spawn().unwrap()
    };
    // 流せる先が無いと、いつまでも待つ。テストの書き間違いや不具合で、そうなったままにしない
    let within = |mut c: Child| {
        let end = Instant::now() + Duration::from_secs(60);
        while c.try_wait().unwrap().is_none() {
            if Instant::now() > end {
                c.kill().unwrap();
                panic!("終わらない: {:?}", text(&c.wait_with_output().unwrap()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        c.wait_with_output().unwrap()
    };
    let out = |c: Child| {
        let o = within(c);
        (o.status.code(), text(&o).0)
    };
    // 検査と分かるもの(cargo test)は送る。ほかは、ここで流す
    let slot = std::fs::canonicalize(&f.dir).unwrap().join("home/garenne-far/slots/0");
    let far = "false && cargo test; cat a.txt; pwd -P; exit 3";
    assert_eq!(out(run(&[], far)), (Some(3), format!("one\n{}\n", slot.display())));
    let here = std::fs::canonicalize(f.repo()).unwrap();
    assert_eq!(out(run(&[], "pwd -P")), (Some(0), format!("{}\n", here.display())));
    // はっきり指せば、ここで流せる
    assert_eq!(out(run(&["--at", "here"], "false && cargo test; pwd -P")), (Some(0), format!("{}\n", here.display())));

    // 中から呼んでも、ここではさせないことは送る
    let g = env!("CARGO_BIN_EXE_garenne");
    let script = l.core.dir.join("check.sh");
    std::fs::write(&script, format!("'{g}' queue run -- sh -c 'false && cargo test; pwd -P'\n")).unwrap();
    let nested = format!("sh '{}'", script.display());
    assert_eq!(out(run(&[], &nested)), (Some(0), format!("{}\n", slot.display())));

    let lines = || -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(l.core.data().join("queue.jsonl")).unwrap();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    };
    let ended = |what: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let done = lines().into_iter().find(|e| e["t"] == "ended" && e["cmd"].as_str().unwrap().contains(what));
            if let Some(d) = done {
                return d;
            }
            assert!(Instant::now() < end, "終わりが残らない");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // 向こうの空きが足りなければ、頼み直さない。はっきり指した先なら終わり、そうでなければほかの先で流す
    let had = f.jobs().len();
    f.write("tidy", &format!("--room-gb {}", u64::MAX));
    let o = within(run(&["--at", "studio"], "false && cargo test; echo full"));
    let err = text(&o).1;
    assert!(o.status.code() == Some(125) && err.contains("ディスクの空きが足りない"), "{err}");
    assert!(f.jobs().len() == had + 1, "{err}");
    // 使っていた枠が空くのを待つ(空くまでは、ほかの先が選ばれる)
    ended("echo full");
    let both = format!("order = [\"studio\", \"here\"]\n{}", places.replace("except = [\"build\"]\n", ""));
    std::fs::write(config.join("garenne/places.toml"), both).unwrap();
    assert_eq!(out(run(&[], "false && cargo test; pwd -P")), (Some(0), format!("{}\n", here.display())));
    assert_eq!(f.jobs().len(), had + 2);
    std::fs::write(config.join("garenne/places.toml"), places).unwrap();
    // 中身を受け取れないほど足りないときも、同じ
    f.write("full", "");
    let calls = || std::fs::read_to_string(f.dir.join("calls")).unwrap().matches("git-receive-pack").count();
    let was = calls();
    let o = within(run(&["--at", "studio"], "false && cargo test"));
    assert!(o.status.code() == Some(125) && text(&o).1.contains("空きが足りない"), "{}", text(&o).1);
    // 1度しか頼まない
    assert_eq!(calls(), was + 1);
    std::fs::remove_file(f.dir.join("full")).unwrap();
    f.write("tidy", "--room-gb 0");

    // どこで、どの中身を流したかが残る
    let done = ended("a.txt");
    let tree = git_in(&f.repo(), &["rev-parse", "HEAD^{tree}"]);
    assert!(
        done["at"]["at"] == "studio" && done["at"]["tree"] == tree.as_str() && done["at"]["ref"].is_string(),
        "{done}"
    );
    // 送った中身が、いまの commit と同じなので、その commit で流したと数える
    assert_eq!(done["head"], git_in(&f.repo(), &["rev-parse", "HEAD"]).as_str());

    // 送れない中身は、ここへも回さずに待つ(ここではさせないと決めてあるので)。わけは、列に出る
    let held = |why: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
            // 前に流したものが列から消えるのは、そのコマンドが返ったあとになることがある
            if q["waiting"][0]["hold"].as_str().is_some_and(|h| h.contains(why))
                && q["running"] == serde_json::json!([])
            {
                return;
            }
            assert!(Instant::now() < end, "{why} が出ないか、枠を使ったまま: {q}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    f.write("repo/.env", "A=1\n");
    let mut c = run(&[], "false && cargo test");
    held("送れなかった");
    c.kill().unwrap();
    c.wait().unwrap();
    std::fs::remove_file(f.repo().join(".env")).unwrap();
    // つながらないときも同じ
    f.write("down", "");
    let mut c = run(&[], "false && cargo test");
    held("つながらない");
    c.kill().unwrap();
    c.wait().unwrap();
}
