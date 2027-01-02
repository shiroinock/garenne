//! 別の Mac の用意をするスクリプト(scripts/far-mac.sh)。システムのコマンドは全部ダミーで、`FAR_MAC_ROOT` の下のものだけを使わせる

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// 1つのファイルを、コマンドごとの名前で置く。機械の状態は、ルートの下のファイルの有無で表す
const FAKE: &str = r#"#!/bin/sh
R='@R@'
name=${0##*/}
[ "$name" = sudo ] || [ "$name" = id ] || [ "$name" = uname ] || echo "$name $*" >> "$R/log"
case "$name" in
  sudo) while :; do case "$1" in -H) shift;; -u) shift 2;; *) break;; esac; done; exec "$@";;
  uname) echo Darwin;;
  id) [ $# = 1 ] && echo 501 && exit; [ -e "$R/user" ];;
  dseditgroup) [ ! -e "$R/unknown" ] || exit 64; [ -e "$R/admin" ] || exit 67;;
  dscl) case "$4" in UserShell) echo "UserShell: $(cat "$R/shell" 2>/dev/null || echo /bin/sh)";; RealName) echo "RealName: $(sed -n 2p "$R/user")";; *) echo "GeneratedUID: $(sed -n 1p "$R/user")";; esac;;
  launchctl) [ "$1" != print ] || { [ ! -e "$R/lost" ] || exit 1; [ -e "$R/remote" ] || exit 113; };;
  pgrep) [ -e "$R/busy" ];;
  pkill) rm "$R/busy";;
  pmset) case "$1" in
      -g) printf 'AC Power:\n sleep %s\n displaysleep 5\n' "$(cat "$R/sleep")"
        [ ! -s "$R/ups" ] || printf 'UPS Power:\n sleep %s\n' "$(cat "$R/ups")";;
      -a) echo "$3" > "$R/sleep"; [ ! -s "$R/ups" ] || echo "$3" > "$R/ups";;
      -c) echo "$3" > "$R/sleep";;
      -u) echo "$3" > "$R/ups";;
    esac;;
  xcode-select) [ "$1" = -p ] && { [ -e "$R/clt" ]; exit; }; touch "$R/clt";;
  sysadminctl) case "$1" in -addUser) [ ! -e "$R/refuse" ] || exit 1; printf 'made\n%s\n' "$4" > "$R/user"; [ ! -e "$R/stop" ] || { rm "$R/stop"; kill $PPID; exit 1; };; -deleteUser) rm -rf "$R/user" "$R/Users/check";; esac;;
  createhomedir) mkdir -p "$R/Users/check";;
  curl) echo installer > "$3";;
  shasum) echo "$(cat "$R/sha")  -";;
  sh) d="$R/nix/var/nix/profiles/default/bin"; mkdir -p "$d" "$R/etc/nix"; cp "$0" "$d/nix"; printf 'build-users-group = nixbld' > "$R/etc/nix/nix.conf";;
  nix) case "$*" in *"config show"*) grep -q '^extra-.*flakes' "$R/etc/nix/nix.conf" && echo "flakes nix-command"; exit 0;; esac
    case "$*" in --version) echo "nix (Nix) $(cat "$R/nixver")"; exit;; *"store info"*) [ ! -e "$R/broken" ]; exit;; esac
    [ ! -e "$R/offline" ] || exit 1
    d="$R/nix/store/garenne"; mkdir -p "$d/bin"; echo "$*" > "$d/manifest.json"
    # 本物と同じく、名前を付けなければ別のコマンドが入る
    case "$*" in *"/garenne#garenne") b=garenne;; *) b=garenne-spec-check;; esac; touch "$d/bin/$b"; chmod +x "$d/bin/$b"; p="$R/nix/var/nix/profiles/garenne"; rm -f "$p" "$p-1-link"
    ln -s "$R/nix/store/garenne" "$p-1-link"; ln -s garenne-1-link "$p";;
  sed) ! sed --version >/dev/null 2>&1 || [ "$1" != -i ] || { shift 2; set -- -i "$@"; }; exec sed "$@";;
  ssh-keygen) [ "$1" = -A ] && touch "$R/etc/ssh/ssh_host_ed25519_key.pub" || { ! grep -q "ssh-ed25519 AAAAAAAA" "$2" && echo "256 SHA256:host (ED25519)"; };;
  sshd) [ -e "$R/etc/ssh/ssh_host_ed25519_key.pub" ] || { echo "no hostkeys available" >&2; exit 1; }
    [ "$1" = -t ] && exit
    while IFS= read -r l; do case "$l" in Include*) cat "$R"/etc/ssh/sshd_config.d/*;; *) echo "$l";; esac; done < "$3" |
      awk '/^[A-Z]/{$1=tolower($1); print}' | awk '$1 ~ /^(allow|deny)/ || !seen[$1]++';;
  tee|cat|mv|mkdir|chmod|rm|test) exec "$name" "$@";;
esac
"#;

struct Mac(PathBuf);

impl Drop for Mac {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// 検査のユーザーが書き換えられない場所
const KEYS: &str = "etc/ssh/garenne-check.keys";

impl Mac {
    fn new(name: &str) -> Self {
        let m = Mac(std::env::temp_dir().join(format!("garenne-far-mac-{}-{name}", std::process::id())));
        let _ = std::fs::remove_dir_all(&m.0);
        let fake = FAKE.replace("@R@", m.0.to_str().unwrap());
        for at in [
            "usr/bin/sudo",
            "usr/bin/id",
            "usr/bin/uname",
            "usr/bin/dscl",
            "usr/bin/pgrep",
            "usr/bin/pkill",
            "usr/bin/pmset",
            "usr/bin/xcode-select",
            "usr/bin/curl",
            "usr/bin/shasum",
            "usr/bin/tee",
            "usr/bin/sed",
            "usr/bin/ssh-keygen",
            "usr/sbin/dseditgroup",
            "usr/sbin/sysadminctl",
            "usr/sbin/createhomedir",
            "usr/sbin/sshd",
            "bin/sh",
            "bin/cat",
            "bin/mkdir",
            "bin/chmod",
            "bin/rm",
            "bin/mv",
            "bin/test",
            "bin/df",
            "bin/launchctl",
        ] {
            m.write(at, &fake);
            std::fs::set_permissions(m.0.join(at), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for d in ["etc/ssh/sshd_config.d", "Users/me"] {
            std::fs::create_dir_all(m.0.join(d)).unwrap();
        }
        m.write("sleep", "10\n");
        m.write("ups", "5\n");
        m.write("etc/ssh/sshd_config", "# macOS\nInclude /etc/ssh/sshd_config.d/*\n");
        m.write("nixver", "2.35.6");
        m.write("sha", &m.pinned());
        m.write("Users/me/k.pub", &format!("{KEY} me@example.com\n"));
        m
    }

    fn script() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/far-mac.sh")
    }

    /// スクリプトに書いてある、インストーラーの SHA-256
    fn pinned(&self) -> String {
        let text = std::fs::read_to_string(Self::script()).unwrap();
        text.lines().find_map(|l| l.strip_prefix("nix_sha=")).unwrap().to_string()
    }

    fn write(&self, at: &str, text: &str) {
        std::fs::create_dir_all(self.0.join(at).parent().unwrap()).unwrap();
        std::fs::write(self.0.join(at), text).unwrap();
    }

    fn read(&self, at: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(at)).ok()
    }

    fn run(&self, args: &[&str], say: &str) -> Output {
        // 使う人と同じ bash(macOS は 3.2)と、日本語の環境で流す
        let mac = cfg!(target_os = "macos");
        let mut c = Command::new(if mac { "/bin/bash" } else { "bash" });
        c.env("LC_ALL", if mac { "ja_JP.UTF-8" } else { "C.UTF-8" });
        c.arg(Self::script()).args(args).current_dir(self.0.join("Users/me"));
        c.env("FAR_MAC_ROOT", &self.0).env("HOME", self.0.join("Users/me"));
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut c = c.spawn().unwrap();
        crate::harness::feed(&mut c, say);
        c.wait_with_output().unwrap()
    }

    /// 前に聞いてから呼ばれたもののうち、状態を変えるもの
    fn changes(&self) -> Vec<String> {
        let log = self.read("log").unwrap_or_default();
        let _ = std::fs::remove_file(self.0.join("log"));
        let reads = [
            "launchctl print",
            "dscl ",
            "pgrep ",
            "pmset -g",
            "xcode-select -p",
            "dseditgroup",
            "cat ",
            "test ",
            "ssh-keygen -l",
            "nix config show",
            "nix --version",
            "nix --extra-experimental-features nix-command store info",
            "sshd ",
            "df ",
            "createhomedir",
        ];
        log.lines().filter(|l| !reads.iter().any(|r| l.starts_with(r))).map(String::from).collect()
    }
}

fn said(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn the_other_mac_is_prepared_once_and_can_be_put_back() {
    let m = Mac::new("all");
    // y と答えなければ、何も変えない
    for say in ["n\n", ""] {
        let o = m.run(&["k.pub"], say);
        assert!(
            !o.status.success() && m.changes().is_empty() && !m.0.join("Users/me/garenne-far-setup").exists(),
            "{}",
            said(&o)
        );
    }

    let args = ["k.pub", "--clean-slots", "--clean-nix"];
    let o = m.run(&args, "y\ny\n");
    assert!(o.status.success(), "{}", said(&o));
    for part in ["SHA256:host", "「リモートログイン」を入にし"] {
        assert!(said(&o).contains(part), "{part}: {}", said(&o));
    }
    let r = m.0.display();
    let conf = m.read("etc/nix/nix.conf").unwrap();
    assert_eq!(conf, "build-users-group = nixbld\nextra-experimental-features = nix-command flakes # far-mac.sh\n");
    assert_eq!(m.read("sleep").unwrap(), "0\n");
    assert!(m.read("etc/ssh/sshd_config.d/000-garenne.conf").unwrap().contains("PasswordAuthentication no\n"));
    let door = format!(
        "restrict,from=\"100.64.0.0/10,fd7a:115c:a1e0::/48\",command=\"{r}/nix/var/nix/profiles/garenne/bin/garenne far serve --clean-slots \
         --clean-nix {r}/nix/var/nix/profiles/default/bin/nix\" {KEY} garenne-check\n"
    );
    assert_eq!(m.read(KEYS).unwrap(), door);
    assert!(!m.changes().is_empty());

    // もう1度でも、何も変わらない。控えた前の値も、変えたあとの値で上書きしない
    let o = m.run(&args, "y\n");
    assert!(o.status.success() && m.changes().is_empty(), "{}", said(&o));
    assert_eq!(m.read("Users/me/garenne-far-setup/sleep.before").unwrap(), "AC 10\nUPS 5\n");
    // 消してよいものを減らすと、その行だけが変わる
    assert!(m.run(&["k.pub"], "y\n").status.success());
    assert!(m.changes().iter().all(|l| l.contains("etc/ssh/garenne")) && !m.read(KEYS).unwrap().contains("--clean"));

    // 手で足した鍵は、上書きする前に残す
    let added = format!("{}ssh-ed25519 mine\n", m.read(KEYS).unwrap());
    m.write(KEYS, &added);
    assert!(m.run(&["k.pub"], "y\n").status.success());
    let kept = || {
        let all = std::fs::read_dir(m.0.join("Users/me/garenne-far-setup")).unwrap().map(|e| e.unwrap().path());
        let all: Vec<_> = all.filter(|p| p.to_str().unwrap().contains("/key.2")).collect();
        all
    };
    assert_eq!(kept().len(), 1);
    assert_eq!(std::fs::read_to_string(&kept()[0]).unwrap(), added);
    m.changes();

    // 用意したあとで人が変えた電源だけ、その値を覚え直す
    m.write("sleep", "30\n");
    assert!(m.run(&["k.pub"], "y\n").status.success());
    assert_eq!(m.read("Users/me/garenne-far-setup/sleep.before").unwrap(), "AC 30\nUPS 5\n");
    m.write("etc/ssh/sshd_config.d/000-garenne.conf", "# scripts/far-mac.sh, edited\n");
    m.changes();
    // リモートログインを切るまでは、設定を戻さない(パスワードで入れる間を作らない)
    m.write("remote", "");
    let o = m.run(&["--undo"], "y\nn\n");
    assert!(!o.status.success() && said(&o).contains("リモートログイン」を切ってから") && m.changes().is_empty());
    std::fs::remove_file(m.0.join("remote")).unwrap();
    // 戻す。ユーザーを消すかは、別に聞く。前からある同じ内容の行は、消さない
    let same = "extra-experimental-features = nix-command flakes\n";
    m.write("etc/nix/nix.conf", &format!("{same}{conf}"));
    assert!(!m.run(&["--undo"], "n\n").status.success() && m.changes().is_empty());
    let o = m.run(&["--undo"], "y\nn\n");
    assert!(o.status.success() && said(&o).contains("CommandLineTools"), "{}", said(&o));
    assert_eq!(m.read("sleep").unwrap(), "30\n");
    let all = std::fs::read_dir(m.0.join("Users/me/garenne-far-setup")).unwrap().map(|e| e.unwrap().path());
    let edited = all.filter(|p| p.to_str().unwrap().contains("/sshd.2")).map(|p| std::fs::read_to_string(p).unwrap());
    assert_eq!(edited.collect::<Vec<_>>(), ["# scripts/far-mac.sh, edited\n"]);
    assert_eq!(m.read("ups").unwrap(), "5\n");
    assert_eq!(m.read("etc/nix/nix.conf").unwrap(), format!("{same}build-users-group = nixbld\n"));
    assert!(!m.0.join("etc/ssh/sshd_config.d/000-garenne.conf").exists() && !m.0.join(KEYS).exists());
    assert!(m.0.join("Users/check").exists());
    // 人が変えてから、もう1度用意して戻すと、そのときの値に戻る
    m.write("sleep", "20\n");
    assert!(m.run(&args, "y\n").status.success());
    assert!(m.run(&["--undo"], "y\nn\n").status.success());
    assert_eq!(m.read("sleep").unwrap(), "20\n");
    // リモートログインが前から入っていれば、切ってもらうまで始めない
    m.write("remote", "");
    m.changes();
    let o = m.run(&args, "y\n");
    assert!(!o.status.success() && said(&o).contains("リモートログインが入っている") && m.changes().is_empty());
    std::fs::remove_file(m.0.join("remote")).unwrap();
    assert!(m.run(&args, "y\n").status.success());
    // 手で書き足したものは、残してから書き直す。つながっていない電源の前の値も、落とさない
    let conf = "etc/ssh/sshd_config.d/000-garenne.conf";
    m.write(conf, "# scripts/far-mac.sh\nAllowUsers check me\n");
    m.write("ups", "");
    m.write("sleep", "40\n");
    let o = m.run(&args, "y\n");
    assert!(o.status.success() && !m.read(conf).unwrap().contains(" me"), "{}", said(&o));
    assert_eq!(m.read("Users/me/garenne-far-setup/sleep.before").unwrap(), "AC 40\nUPS 5\n");
    // 名前の似た、人のプロファイルは消さない
    m.write("nix/var/nix/profiles/garenne-dev-1-link", "");
    // 検査が動いたままなら、止めてからユーザーを消す
    m.write("busy", "");
    assert!(m.run(&["--undo"], "y\ny\n").status.success() && !m.0.join("Users/check").exists());
    assert!(m.0.join("nix/var/nix/profiles/garenne-dev-1-link").exists() && !m.0.join("busy").exists());
    assert!(!m.0.join("nix/var/nix/profiles/garenne-1-link").is_symlink());
    m.write("ups", "5\n");

    // 用意したあとに消されて、同じ名前の別の人のユーザーができていたら、用意にも使わず、戻すときも触らない
    assert!(m.run(&args, "y\n").status.success());
    m.write("user", "someone\nA Person\n");
    m.changes();
    let o = m.run(&args, "y\n");
    assert!(!o.status.success() && said(&o).contains("このスクリプトが作ったものでない") && m.changes().is_empty());
    assert!(m.run(&["--undo"], "y\ny\n").status.success());
    assert!(m.0.join("user").exists() && m.0.join("Users/check").exists());
}

/// 途中で止まっても、やり直せるか、どうすればよいかを言う
#[test]
fn a_cut_preparation_of_the_other_mac_can_be_finished() {
    let m = Mac::new("cut");
    // ユーザーを作った直後に止まった
    m.write("stop", "");
    assert!(!m.run(&["k.pub"], "y\ny\n").status.success());
    assert!(m.0.join("user").exists() && m.read("Users/me/garenne-far-setup/user.id").is_none());
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(o.status.success(), "{}", said(&o));
    assert_eq!(m.read("Users/me/garenne-far-setup/user.id").unwrap(), "made\n");
    // 用意したあとでユーザーや garenne が消えていれば、入れ直す
    let garenne = m.0.join("nix/var/nix/profiles/garenne");
    for gone in ["nix/store/garenne", "Users/check"] {
        std::fs::remove_dir_all(m.0.join(gone)).unwrap();
        let _ = garenne.exists() || std::fs::remove_file(&garenne).is_ok();
        if gone == "Users/check" {
            std::fs::remove_file(m.0.join("user")).unwrap();
        }
        let o = m.run(&["k.pub"], "y\ny\n");
        assert!(o.status.success() && garenne.exists(), "{gone}: {}", said(&o));
    }
    // ユーザーを作った直後に止まっても、戻せる
    assert!(m.run(&["--undo"], "y\ny\n").status.success() && !m.0.join("user").exists() && !garenne.exists());
    m.write("stop", "");
    assert!(!m.run(&["k.pub"], "y\ny\n").status.success() && m.0.join("user").exists());
    assert!(m.run(&["--undo"], "y\ny\n").status.success() && !m.0.join("user").exists());
    assert!(m.run(&["k.pub"], "y\ny\n").status.success());

    // garenne を入れるのに失敗したあと、人が同じ場所に作ったものは、上書きも削除もしない
    assert!(m.run(&["--undo"], "y\ny\n").status.success());
    m.write("offline", "");
    assert!(!m.run(&["k.pub"], "y\ny\n").status.success() && !garenne.exists());
    std::fs::remove_file(m.0.join("offline")).unwrap();
    m.write("nix/var/nix/profiles/garenne/manifest.json", "mine");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("が、もうある"), "{}", said(&o));
    assert!(m.run(&["--undo"], "y\ny\n").status.success() && garenne.exists());
    std::fs::remove_dir_all(&garenne).unwrap();
    assert!(m.run(&["k.pub"], "y\ny\n").status.success());
    // 作ったすぐあとに止まって、記録が付いていなくても、自分のものと分かる
    let changed = m.read("Users/me/garenne-far-setup/changed").unwrap();
    let cut = changed.replace("garenne\n", "adding\n").replace("key\n", "").replace("sshd\n", "");
    m.write("Users/me/garenne-far-setup/changed", &cut);
    let o = m.run(&["k.pub"], "y\n");
    assert!(o.status.success(), "{}", said(&o));
    assert!(m.read("Users/me/garenne-far-setup/changed").unwrap().contains("sshd\n"));
    // 用意したあとで人が作り直したものは、使わず、戻すときも消さない
    let conf = "etc/ssh/sshd_config.d/000-garenne.conf";
    let all = [conf, KEYS, "nix/store/garenne/manifest.json"];
    for at in all {
        m.write(at, "mine\n");
    }
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("が、もうある"), "{}", said(&o));
    let o = m.run(&["--undo"], "y\nn\n");
    assert!(o.status.success() && said(&o).matches("消していない").count() == 3, "{}", said(&o));
    assert!(all.iter().all(|at| m.read(at).unwrap() == "mine\n") && garenne.exists());
    for at in [conf, KEYS, "nix/var/nix/profiles/garenne"] {
        std::fs::remove_file(m.0.join(at)).unwrap();
    }
    assert!(m.run(&["k.pub"], "y\n").status.success());
    // ユーザーを作れなかったあとに、人が作った同じ名前のユーザーは、自分のものにしない
    assert!(m.run(&["--undo"], "y\ny\n").status.success());
    m.write("refuse", "");
    assert!(!m.run(&["k.pub"], "y\n").status.success() && !m.0.join("user").exists());
    std::fs::remove_file(m.0.join("refuse")).unwrap();
    m.write("user", "someone\ngarenne check\n");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("このスクリプトが作ったものでない"), "{}", said(&o));
    std::fs::remove_file(m.0.join("user")).unwrap();
    // 最初の設定を書いたすぐあとに止まって、記録が1つも無くても、戻せる
    assert!(m.run(&["k.pub"], "y\n").status.success());
    assert!(m.run(&["--undo"], "y\nn\n").status.success());
    m.write("refuse", "");
    std::fs::remove_file(m.0.join("user")).unwrap();
    std::fs::remove_dir_all(m.0.join("Users/check")).unwrap();
    assert!(!m.run(&["k.pub"], "y\n").status.success());
    std::fs::remove_file(m.0.join("refuse")).unwrap();
    m.write("Users/me/garenne-far-setup/changed", "");
    assert!(m.run(&["--undo"], "y\n").status.success() && !m.0.join(conf).exists());
    // ユーザーだけが消えてホームが残っていれば、別の人の持ち物のまま使わない
    m.write("Users/check/left", "");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("が残っている"), "{}", said(&o));
    std::fs::remove_dir_all(m.0.join("Users/check")).unwrap();
    assert!(m.run(&["k.pub"], "y\n").status.success());

    // Nix のインストールが途中で止まった(始めた記録だけがある)
    let changed = m.read("Users/me/garenne-far-setup/changed").unwrap();
    m.write("Users/me/garenne-far-setup/changed", &format!("{changed}nix\n"));
    // 人が自分で入れ直して動いているなら、進む
    assert!(m.run(&["k.pub"], "y\n").status.success());
    m.write("broken", "");
    m.changes();
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("途中で止まっている") && m.changes().is_empty(), "{}", said(&o));
}

#[test]
fn the_other_mac_is_not_touched_when_something_is_off() {
    let m = Mac::new("off");
    m.write("Users/me/secret", "-----BEGIN OPENSSH PRIVATE KEY-----\n");
    m.write("Users/me/two.pub", &format!("{KEY}\n{KEY}\n"));
    m.write("Users/me/odd.pub", "ssh-ed25519 AAAA\",command=\"sh\n");
    m.write("Users/me/junk.pub", &format!("ssh-ed25519 {}\n", "A".repeat(68)));
    for bad in ["secret", "two.pub", "odd.pub", "junk.pub", "nai.pub", "--nai"] {
        let o = m.run(&[bad], "y\ny\n");
        assert!(!o.status.success() && m.changes().is_empty(), "{bad}: {}", said(&o));
    }
    // 前からいる人のユーザーは、使わない
    m.write("user", "someone\nA Person\n");
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("このスクリプトが作ったものでない") && m.changes().is_empty());
    std::fs::remove_file(m.0.join("user")).unwrap();
    // 条件付きの SSH の設定は、確かめられない
    m.write("etc/ssh/sshd_config.d/match", "  match address 10.0.0.0/8\n  PasswordAuthentication yes\n");
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("(Match)") && m.changes().is_empty());
    std::fs::remove_file(m.0.join("etc/ssh/sshd_config.d/match")).unwrap();
    m.write("etc/ssh/sshd_config", "# Include /x\nInclude /etc/ssh/corp/*.conf /etc/ssh/sshd_config.d/*\n");
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("(Include)") && m.changes().is_empty(), "{}", said(&o));
    m.write("etc/ssh/sshd_config", "# Include /x\nInclude /etc/ssh/sshd_config.d/*\n");
    // 人の作ったものは、書き換えない
    for at in [KEYS, "etc/ssh/sshd_config.d/000-garenne.conf", "nix/var/nix/profiles/garenne"] {
        m.write(at, "mine\n");
        let o = m.run(&["k.pub"], "y\ny\n");
        assert!(
            !o.status.success() && said(&o).contains("が、もうある") && m.changes().is_empty(),
            "{at}: {}",
            said(&o)
        );
        std::fs::remove_file(m.0.join(at)).unwrap();
    }
    // 先に読まれる設定が、パスワードを許していれば、書く前に分かる
    let main = "PasswordAuthentication yes\nInclude /etc/ssh/sshd_config.d/*\n";
    m.write("etc/ssh/sshd_config", main);
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("パスワードでも SSH で入れる"), "{}", said(&o));
    assert!(!m.0.join("etc/ssh/sshd_config.d/000-garenne.conf").exists() && !m.0.join("user").exists());
    assert!(said(&m.run(&["--undo"], "y\ny\n")).contains("戻すものの記録が無い"));
    m.write("etc/ssh/sshd_config", "# Include /x\nInclude /etc/ssh/sshd_config.d/*\n");
    let _ = std::fs::remove_dir_all(m.0.join("nix"));
    let _ = std::fs::remove_dir_all(m.0.join("Users/me/garenne-far-setup"));
    m.changes();
    // 先頭に空行があっても、制限と鍵が別の行にならない
    m.write("Users/me/k.pub", &format!("\n{KEY} me@example.com\n"));

    // ダウンロードしたインストーラーが違えば、実行しない
    m.write("sha", "0000");
    let o = m.run(&["k.pub"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("SHA-256 が違う"), "{}", said(&o));
    assert!(!m.changes().iter().any(|l| l.starts_with("sh ")));
    assert!(m.run(&["--undo"], "y\ny\n").status.success());
    // ほかのユーザーも SSH で入れる設定が残っていれば、やり直しても、済んだと言わない
    m.write("sha", &m.pinned());
    m.write("etc/ssh/sshd_config.d/other", "AllowUsers admin\n");
    for _ in 0..2 {
        let o = m.run(&["k.pub"], "y\ny\n");
        assert!(!o.status.success() && said(&o).contains("ほかにも、SSH で入れるユーザー"), "{}", said(&o));
        // ぶつかるなら、SSH の設定には触らず、ユーザーも作らない
        assert!(!m.0.join("user").exists());
        assert!(!m.0.join("etc/ssh/sshd_config.d/000-garenne.conf").exists());
    }
    m.changes();
    std::fs::remove_file(m.0.join("etc/ssh/sshd_config.d/other")).unwrap();
    // 検査のユーザーが入れなくなる設定や、鍵のほかでも入れる設定が残っていても、書く前に止まる
    for (other, why) in [
        ("AllowGroups admin\n", "AllowGroups"),
        ("AuthenticationMethods any\n", "鍵のほかでも"),
        ("ForceCommand internal-sftp\n", "鍵に書いたコマンドが動かない"),
    ] {
        let early = other;
        m.write("etc/ssh/sshd_config", &format!("{early}Include /etc/ssh/sshd_config.d/*\n"));
        let o = m.run(&["k.pub"], "y\ny\n");
        assert!(!o.status.success() && said(&o).contains(why), "{}", said(&o));
        assert!(!m.0.join("etc/ssh/sshd_config.d/000-garenne.conf").exists());
    }
    m.write("etc/ssh/sshd_config", "Include /etc/ssh/sshd_config.d/*\n");
    m.changes();
    assert!(m.run(&["k.pub"], "y\n").status.success());
    assert_eq!(m.read(KEYS).unwrap().lines().count(), 1);
    m.changes();
    m.write("nixver", "2.28.0");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("Nix が古い") && m.changes().is_empty());
    m.write("nixver", "2.35.6");
    // 管理者になっているユーザーは、使わない
    m.write("shell", "/bin/zsh\n");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("ログインシェルが /bin/sh でない"), "{}", said(&o));
    std::fs::remove_file(m.0.join("shell")).unwrap();
    std::fs::set_permissions(m.0.join("etc/nix/nix.conf"), std::fs::Permissions::from_mode(0o600)).unwrap();
    m.changes();
    let o = m.run(&["k.pub"], "y\n");
    assert!(
        !o.status.success() && said(&o).contains("nix.conf を、検査のユーザーが読めない") && m.changes().is_empty(),
        "{}",
        said(&o)
    );
    std::fs::set_permissions(m.0.join("etc/nix/nix.conf"), std::fs::Permissions::from_mode(0o644)).unwrap();
    // リモートログインの状態が分からなければ、切になっているとみなさない
    m.write("lost", "");
    let o = m.run(&["--undo"], "y\ny\n");
    assert!(!o.status.success() && said(&o).contains("調べられない") && m.changes().is_empty(), "{}", said(&o));
    std::fs::remove_file(m.0.join("lost")).unwrap();
    m.write("unknown", "");
    let o = m.run(&["k.pub"], "y\n");
    assert!(
        !o.status.success() && said(&o).contains("管理者かを調べられない") && m.changes().is_empty(),
        "{}",
        said(&o)
    );
    std::fs::remove_file(m.0.join("unknown")).unwrap();
    m.write("admin", "");
    let o = m.run(&["k.pub"], "y\n");
    assert!(!o.status.success() && said(&o).contains("管理者になっている") && m.changes().is_empty(), "{}", said(&o));
}
