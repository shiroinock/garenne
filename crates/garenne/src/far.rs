//! 重い検査を、別の Mac に送って流す(頼む側)。受ける側は [`crate::far_serve`]。
//!
//! 送るのは、いまの作業フォルダの中身(commit していない変更と新しいファイルも。.gitignore のものは除く)。git の tree にして、
//! SSH の上の git で渡すので、向こうは「どの中身を流したか」を番号で確かめられる。頼みには番号を付け、同じ番号は何度届いても
//! 1度だけ流す。出力は向こうに番号つきで残り、切れたら続きの番号から読む。流れたか分からないものを、通ったことにしない。

use crate::setup::{Feature, Step, made};
use crate::worktree::{git, git_command};
use anyhow::{Context, Result, bail};
use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// 口の版。合わなければ流さない
pub const VERSION: u32 = 2;

/// 向こうの口を呼ぶ言葉。向こうの鍵では、これと git の受け取りだけが通る
pub const WORD: &str = "garenne-far";

/// 黙っているあいだも、向こうがこの間ごとに1行送る
pub const BEAT: Duration = Duration::from_secs(5);

/// 1行も来なければ、切れたとみなすまで
const SILENT: Duration = Duration::from_secs(20);

/// 流し始めたあと、つなぎ直しをあきらめるまで
const GIVE_UP: Duration = Duration::from_secs(300);

/// 送るファイル1つの大きさの上限
const MAX_FILE: u64 = 50 << 20;

/// 流せなかった・流れたか分からないときの終了コード(`env`・`timeout` と同じ)
pub const FAILED: i32 = 125;

/// 向こうの作業場所に、流し終わっても残すもの(組み立ての途中のもの。ほかの .gitignore のものは、流す前に消す)
pub const KEEP: &[&str] = &["/target", "/app/.build", "/app/Frameworks"];

/// 中身を受け取れないほど空きが足りないと、受ける側が標準エラーに書く印。後ろにわけが続く(git の受け取りの中では、ほかに伝えようがない)
pub const FULL: &str = "garenne-far-full: ";

/// SSH の相手([`crate::places`] の、つなぎ方 `ssh`)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Host {
    /// SSH の相手(`ci@studio` など)
    pub host: String,
    /// SSH の鍵のファイル。無ければ SSH の設定にまかせる
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Host {
    /// ssh の指定。人に聞かず、つながらなければすぐあきらめ、手元の口は何も渡さない
    fn ssh(&self) -> Vec<String> {
        let mut v = vec![std::env::var("GARENNE_SSH").unwrap_or_else(|_| "ssh".into()), "-T".into()];
        let opts = [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ServerAliveInterval=5",
            "ServerAliveCountMax=3",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            // 人の設定で、前からあるつなぎ(別の鍵のもの)に相乗りしないように
            "ControlMaster=no",
            "ControlPath=none",
        ];
        v.extend(opts.iter().flat_map(|o| ["-o".to_string(), o.to_string()]));
        if let Some(k) = &self.key {
            v.extend(["-o".into(), "IdentitiesOnly=yes".into(), "-i".into(), k.clone()]);
        }
        v
    }
}

/// 人が作るものと、片付ける順(`setup.rs`)。呼べないようにしてから、向こうの Mac を元に戻す
pub fn setup() -> Feature {
    Feature {
        id: "far".into(),
        name: "別の Mac での検査".into(),
        files: vec!["places.toml".into()],
        data: vec![],
        by_hand: Some(
            "`places.toml` から、`connect = \"ssh\"` の `[place.…]` の節と、`order` の中のその名前を、手で消す(この Mac の設定も入っているので、ファイルは消さない)。"
                .into(),
        ),
        made: vec![
            made(
                "user",
                "検査専用の利用者",
                "向こうの Mac の「システム設定」→「ユーザとグループ」",
                "`scripts/far-mac.sh` で用意したなら、先に向こうの Mac で `~/garenne-far-setup/undo.sh` を流す(この一覧のうち、向こうの Mac のものは、手ですることとして出たもののほかは済む)。手で用意したなら、ログアウトさせてから、ホームフォルダごと消す(置き場の `~/garenne-far` も一緒に消える)。",
            ),
            made(
                "ssh-key",
                "この Mac の SSH の鍵",
                "設定に `key` で書いた場所(無ければ `~/.ssh`)",
                "検査のためだけに作ったものなら、鍵と `.pub`、`~/.ssh/known_hosts` の向こうの Mac の行を消す。ほかでも使っているなら、そのままでよい。",
            ),
            made(
                "login",
                "リモートログイン",
                "向こうの Mac の「システム設定」→「一般」→「共有」",
                "切る。ほかの人が使っているなら、許す相手から検査の利用者を外すだけにする。",
            ),
            made(
                "sshd",
                "SSH を鍵だけにする設定",
                "向こうの Mac の `/etc/ssh/sshd_config.d/000-garenne.conf` と `/etc/ssh/garenne-check.keys`",
                "`sudo rm` で両方消す(パスワードでも入れるように戻る)。鍵だけのままがよければ、設定のファイルは残し、`AllowUsers` と `AuthorizedKeysFile` の行だけを消す(残すと、ほかの人が SSH で入れない)。",
            ),
            made(
                "sleep",
                "眠らせない設定",
                "向こうの Mac の `pmset`",
                "`sudo pmset -c sleep <控えた値>` で、前の値に戻す(バッテリーのある Mac なら、`-b` でバッテリーのときの値も)。",
            ),
            made(
                "nix",
                "Nix と、`/etc/nix/nix.conf` に足した行",
                "向こうの Mac",
                "ほかで使わないなら、公式の手順で Nix を消す。使うなら、足した行と、`/nix/var/nix/profiles/garenne`(後ろに番号の付いたものも)だけを消す。",
            ),
            made("xcode", "Xcode と Metal の部品", "向こうの Mac", "ほかで使わないなら、アプリを消す。"),
            made(
                "tailscale",
                "Tailscale の決まりと、向こうの Mac の札",
                "Tailscale の管理画面の Access controls と Machines",
                "札を外し、控えておいた中身と見比べて、このために変えたところだけを戻す(そのあとに足した決まりは残す)。",
            ),
        ],
    }
}

/// 用意の手順(`docs/setup/far.md` に書き出す)
pub const STEPS: &[Step] = &[
    Step {
        makes: &["user"],
        how: "向こうの Mac に、検査専用の、管理者でない利用者を用意する。手で作るなら、名前は `check` にし(下の設定の例と同じ名前)、ログインシェルは `/bin/sh` にする(標準の zsh は、受けるコマンドより先に、送ったコードが書き換えられる `~/.zshenv` を読む)。シークレットもログインの情報も置かない(送ったコードが、その利用者としてそのまま動くため)。

向こうの Mac でする用意は、[scripts/far-mac.sh](../../scripts/far-mac.sh) でまとめてする(利用者・SSH の設定・コマンドラインツールと Nix・眠らせない・garenne と鍵のファイル)。**スクリプトを使うなら、利用者を先に作らない。下の 2〜5 は、次に「手ですること」として挙げたものだけをする。** 先に SSH の鍵を作り、`.pub` のファイルとスクリプトを向こうの Mac に置いて、管理者の利用者で次を流す。変えるものの一覧を出して聞いてから進み、変える前の値と、戻すスクリプト(`undo.sh`)を `~/garenne-far-setup` に残す。

リモートログインが入っていれば、先に切っておく(済んでから入れる)。スクリプトのほかに、手ですることは次だけ:SSH の鍵を作る・リモートログインを入れる・終わりに出る指紋と照らし合わせて、向こうのホストの鍵を、この Mac の `~/.ssh/known_hosts` に足す(検査のときは聞かずに断るので、先に1度つないでおく)・`/etc/nix/nix.conf` に `min-free` と `max-free` があれば消す(終わりに出る)・要るなら Xcode を入れる(手順 3)・Tailscale・この Mac の `places.toml`。スクリプトの作る利用者の名前は `check` なので、`places.toml` の `host` は `check@<向こうの Mac の名前>` になる。

```sh
bash far-mac.sh garenne-check.pub                              # 空きが足りなくても、何も消さない
bash far-mac.sh garenne-check.pub --clean-slots --clean-nix    # 足りないときに、作業場所と Nix の使っていないものを消す。検査が終わったときに 20 GB を超えた作業場所は、空きがあっても消す
```",
    },
    Step {
        makes: &["login", "sshd"],
        how: "向こうの Mac で、リモートログインを入れ、検査の利用者だけに許す。`/etc/ssh/sshd_config.d/000-garenne.conf` に、パスワードでは入れない設定を書く。

```text
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowUsers check
AuthenticationMethods publickey
AuthorizedKeysFile /etc/ssh/garenne-check.keys
```",
    },
    Step {
        makes: &["xcode", "nix"],
        how: "向こうの Mac に Nix を入れ、`/etc/nix/nix.conf` で flakes を有効にする。空きが減ると自分で片付け始める設定(`min-free` と `max-free`)は入れない(検査の途中で動くと、ほかの検査が使っている `nix develop` の中のものが消えることがあるため)。

Xcode は、Mac の `swift build`・`swift test` と `scripts/ios.sh check` も送るときだけ入れる(iOS と Metal の部品も)。ディスクを多く使うので、Nix と cargo の検査だけを送るなら、入れなくてよい。cargo は向こうに入れないので、`nix develop -c cargo test` のように、Nix の開発環境の中で動かすものだけが送られる。入れなければ、コマンドラインツールだけを入れておく(git が要る)。`swift` と iOS の検査は、Xcode の無い Mac へは自動では送られず、この Mac で動く(iOS の検査には、この Mac に Xcode 26 以上が要る。`places.toml` で、この Mac でのビルドを止めていれば、どちらも始まらずに待つ)。入れたら `sudo xcode-select -s /Applications/Xcode.app` で、コマンドラインツールから切り替える(選んでいなければ、無いとみなす)。",
    },
    Step { makes: &["sleep"], how: "向こうの Mac を眠らせない。`pmset -g custom` で、電源ごとの**いまの値を控えてから**、`sudo pmset -a sleep 0` を流す。" },
    Step {
        makes: &["ssh-key"],
        how: "この Mac で、検査のためだけの SSH の鍵を作る。向こうの `/etc/ssh/garenne-check.keys` に、この口だけを許す形で書く(送ったコードは向こうの利用者として動くので、その利用者が書き換えられる `~/.ssh` には置かない)。シェルは開けず、転送もできない。garenne も、先に管理者で `sudo -H nix profile add --profile /nix/var/nix/profiles/garenne github:shiroinock/garenne#garenne` として入れておき、その場所(`/nix/var/nix/profiles/garenne/bin/garenne`)を書く。

```text
restrict,from=\"100.64.0.0/10,fd7a:115c:a1e0::/48\",command=\"<garenne の場所> far serve\" ssh-ed25519 …
```

ディスクの空きが 60 GB より少ないとき、このままなら何も消さず、検査を始めない。`far serve` のあとに次を足すと、自動で消す。\n\n- `--clean-slots`:garenne が作った作業場所。始めるときに空きが足りなければ、全部を消す。終わったときに 20 GB を超えているか、空きが足りなければ、その検査の作業場所を消す。\n- `--clean-nix /nix/var/nix/profiles/default/bin/nix`:Nix の、どこからも使われていないもの。空きが足りないときだけ。",
    },
    Step {
        makes: &["tailscale"],
        how: "Tailscale の決まりを、この Mac から向こうの Mac へはつなげて、向こうの Mac からほかの端末へはつなぎ始められない形にする(送ったコードが、向こうからほかの端末に入れないように)。**変える前の中身を全部控えてから**変え、向こうの Mac に札(tag)を付ける。",
    },
    Step {
        makes: &["places.toml"],
        how: "この Mac の `~/.config/garenne/places.toml` に、実行先を足す。

```toml
[place.studio]
connect = \"ssh\"
host = \"check@studio\"
key = \"<SSH の鍵のファイル>\"
data = \"private\" # 検査は、いつも非公開のものとして送る。書かないと、送る先に選ばれない
```",
    },
];

/// 設定に書いてある、相手と鍵のファイルの場所。鍵やトークンを書き間違えて入れていることもあるので、形を見る
pub fn places(text: &str) -> Vec<String> {
    let all = crate::places::over_ssh(text).unwrap_or_default();
    let host = |h: &String| h.len() <= 80 && !h.starts_with("ops_") && h.chars().all(|c| c.is_ascii_graphic());
    let of = |h: Host| [Some(h.host).filter(host), h.key.filter(|k| crate::setup::is_path(k))];
    all.into_iter().flat_map(of).flatten().collect()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// 使えるかを聞く
    Hello,
    /// 流す(もう届いていれば、何もしない)
    Start(Start),
    /// `from` 番目の行から、終わりまで読む
    Read { job: String, from: u64 },
    /// 止める(手元で受けたのと同じシグナル `sig` を送り、止まらなければ落とす)。頼みより先に届いたら、あとから届いても流さない
    Stop { job: String, sig: i32 },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Start {
    pub job: String,
    pub commit: String,
    pub tree: String,
    /// リポジトリの根から見た、流す場所
    pub dir: String,
    pub argv: Vec<String>,
    pub keep: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Request {
    pub v: u32,
    #[serde(flatten)]
    pub op: Op,
}

/// 向こうから来る1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Line {
    /// 頼みを受けた
    Ok,
    /// 使える。受ける側の事実(OS・道具の版など)
    Here { facts: crate::places::Facts },
    /// 断った
    No { why: String },
    /// 生きている
    Beat,
    /// 出力(`n` 番目の行。`fd` は 1 か 2、`d` は base64)
    Out { n: u64, fd: u8, d: String },
    /// 終わった。`code` か `signal`
    End { n: u64, code: Option<i32>, signal: Option<i32> },
    /// 流す前にだめだった(コマンドは動いていない)
    /// `full` は、向こうのディスクの空きが足りないとき(頼み直しても、片付けをくり返すだけになる)
    Failed {
        n: u64,
        why: String,
        #[serde(default)]
        full: bool,
    },
    /// 流していたものが、終わりを書かずに居なくなった(向こうの再起動など)
    Lost,
}

/// 送る中身
#[derive(Debug)]
pub struct Snapshot {
    pub commit: String,
    pub tree: String,
    /// リポジトリの根から見た、いまの場所
    pub dir: String,
}

/// いまの作業フォルダの中身を、手元の index にも HEAD にも触らずに、git の commit にする。鍵らしいものと大きすぎるものがあれば断る
pub fn snapshot(cwd: &Path) -> Result<Snapshot> {
    let top = git(cwd, &["rev-parse", "--show-toplevel"]).context("git のリポジトリの中でない")?;
    let top = Path::new(top.trim_end_matches('\n'));
    let dir = git(cwd, &["rev-parse", "--show-prefix"])?.trim_end_matches(['\n', '/']).to_string();
    let index = git(top, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    // 前の index の写しから始める(変わっていないファイルを読み直さないため)
    let copy = crate::discard::Made::new(&std::env::temp_dir(), "garenne-far")?;
    (|| {
        let mine = copy.path().join("index");
        let index = Path::new(index.trim_end_matches('\n'));
        match std::fs::copy(index, &mine) {
            // git は、index の時刻より前に変わったファイルを、読み直さずに「変わっていない」とみなす。写しの時刻が新しいと、
            // `git add` のすぐあとに変えたものを見落とすので、もとの時刻にそろえる
            Ok(_) => {
                let at = std::fs::metadata(index)?.modified()?;
                std::fs::File::options().write(true).open(&mine)?.set_modified(at)?;
            }
            // 最初の `git add` の前
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("git の index が読めない"),
        }
        let with = |args: &[&str]| -> Result<String> {
            let mut c = git_command(top, args);
            text(c.env("GIT_INDEX_FILE", &mine), args[0])
        };
        // 「変わっていないとみなす」印の付いたファイルは、変えていても git が気付かず、古い中身を送ってしまう
        let marks = with(&["ls-files", "-v", "-z"])?;
        if let Some(f) = marks.split('\0').find(|l| l.starts_with(|c: char| c.is_ascii_lowercase() || c == 'S')) {
            bail!(
                "assume-unchanged か skip-worktree の印が付いたファイルがあるので送らない: {}",
                crate::visible_line(&f[2..])
            );
        }
        with(&["add", "-A"])?;
        let tree = with(&["write-tree"])?.trim().to_string();
        look(top, &tree)?;
        // 同じ中身なら同じ番号になるように、名前と時刻を決め打ちにする(手元の名前とアドレスも、向こうに渡さない)
        let mut c = git_command(top, &["commit-tree", "--no-gpg-sign", "-m", "garenne", &tree]);
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "garenne").env(format!("GIT_{who}_EMAIL"), "garenne@localhost");
            c.env(format!("GIT_{who}_DATE"), "2000-01-01T00:00:00Z");
        }
        let commit = text(&mut c, "commit-tree")?.trim().to_string();
        Ok(Snapshot { commit, tree, dir })
    })()
}

pub(crate) fn text(c: &mut Command, what: &str) -> Result<String> {
    let o = c.stdin(Stdio::null()).output().with_context(|| format!("git {what} を動かせない"))?;
    if !o.status.success() {
        bail!("git {what} が失敗した: {}", crate::visible_line(String::from_utf8_lossy(&o.stderr).trim()));
    }
    String::from_utf8(o.stdout).with_context(|| format!("git {what} の出力が読めない"))
}

/// HEAD から変わったファイルに、送ってはいけないものが無いかを見る
fn look(top: &Path, tree: &str) -> Result<()> {
    // サブモジュールは、番号しか送れず、向こうで中身が抜ける
    let all = text(&mut git_command(top, &["ls-tree", "-r", "-z", tree]), "ls-tree")?;
    if all.split('\0').any(|l| l.starts_with("160000 ")) {
        bail!("サブモジュールのあるリポジトリは、まだ送れない");
    }
    // Git LFS のファイルは、git には目印しか入らず、向こうで中身が抜ける(見つからなければ 1 で終わる)
    let lfs = ["^version https://git-lfs", "github", "com/spec/v1$"].join("[.]");
    if git_command(top, &["grep", "-q", "-e", &lfs, tree]).stdin(Stdio::null()).output()?.status.success() {
        bail!("Git LFS のファイルのあるリポジトリは、まだ送れない");
    }
    let base = git(top, &["rev-parse", "--verify", "--quiet", "HEAD^{tree}"]).map(|t| t.trim().to_string());
    // 最初の commit の前なら、全部を見る
    let raw = match &base {
        Ok(b) => text(
            &mut git_command(top, &["diff-tree", "-r", "-z", "--no-renames", "--diff-filter=d", b, tree]),
            "diff-tree",
        )?,
        Err(_) => text(&mut git_command(top, &["ls-tree", "-r", "-z", tree]), "ls-tree")?,
    };
    let mut files: Vec<(String, String)> = Vec::new();
    if base.is_ok() {
        // `:前のモード 後のモード 前の番号 後の番号 状態\0名前\0`
        let mut parts = raw.split('\0');
        while let (Some(head), Some(name)) = (parts.next(), parts.next()) {
            files.extend(head.split(' ').nth(3).map(|id| (id.to_string(), name.to_string())));
        }
    } else {
        // `モード 種類 番号\t名前\0`
        for line in raw.split('\0').filter(|l| !l.is_empty()) {
            let (head, name) = line.split_once('\t').context("git ls-tree の出力が読めない")?;
            files.extend(head.split(' ').nth(2).map(|id| (id.to_string(), name.to_string())));
        }
    }
    for (id, name) in &files {
        let shown = crate::visible_line(name);
        if secret_name(name) {
            bail!("鍵やシークレットのファイルに見えるので送らない: {shown}");
        }
        let size = git(top, &["cat-file", "-s", id])?;
        let size: u64 = size.trim().parse().context("git cat-file の出力が読めない")?;
        if size > MAX_FILE {
            bail!("大きすぎるので送らない({} MB): {shown}", size >> 20);
        }
        let o = git_command(top, &["cat-file", "blob", id]).stdin(Stdio::null()).output()?;
        if !o.status.success() {
            bail!("中身が読めないので送らない: {shown}");
        }
        if has_secret(&o.stdout) {
            bail!("中に、鍵やトークンに見えるものがあるので送らない: {shown}");
        }
    }
    Ok(())
}

fn secret_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let sample = [".tpl", ".example", ".sample", ".template"].iter().any(|e| name.ends_with(e));
    let env = name.ends_with(".env") || name.starts_with(".env.");
    let key = [".p8", ".p12", ".pfx", ".pem", ".key", ".keychain", ".keychain-db", ".mobileprovision"];
    let known = ["id_rsa", "id_ed25519", "id_ecdsa", ".netrc", ".npmrc", "credentials.json"];
    (env && !sample) || key.iter().any(|e| name.ends_with(e)) || known.contains(&name.as_str())
}

/// 鍵の頭の行か、よくあるトークンの形があるか
pub(crate) fn has_secret(b: &[u8]) -> bool {
    let is = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-';
    // 頭の文字と、そのあとに続く文字の数
    let heads: [(&[u8], usize); 9] = [
        (b"ops_", 40),
        (b"ghp_", 30),
        (b"gho_", 30),
        (b"ghs_", 30),
        (b"github_pat_", 30),
        (b"sk-ant-", 30),
        (b"tskey-", 16),
        (b"AKIA", 16),
        (b"AGE-SECRET-KEY-", 30),
    ];
    let token = heads.iter().any(|(head, more)| {
        find_all(b, head).any(|i| {
            let before = i.checked_sub(1).is_some_and(|p| is(&b[p]));
            !before && b[i + head.len()..].iter().take_while(|c| is(c)).count() >= *more
        })
    });
    token
        || find_all(b, b"-----BEGIN ").any(|i| {
            let line = &b[i + 11..(i + 60).min(b.len())];
            let line = line.split(|c| *c == b'\n').next().unwrap_or_default();
            [&b"PRIVATE KEY-----"[..], b"PRIVATE KEY BLOCK-----"].iter().any(|end| find_all(line, end).next().is_some())
        })
}

fn find_all<'a>(b: &'a [u8], what: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    b.windows(what.len()).enumerate().filter(move |(_, w)| *w == what).map(|(i, _)| i)
}

/// どう終わったか
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// 流し始める前にだめだった(手元で流し直してよい)
    NotStarted(String),
    /// 向こうのディスクの空きが足りないので、流し始めていない(続けて頼み直さない)
    Full(String),
    /// 送ってはいけない中身なので、送っていない
    Refused(String),
    /// つながらないので、流し始めていない
    Offline(String),
    Code(i32),
    Signal(i32),
    /// 流れたか、どう終わったかが分からない(通ったことにしない)
    Unknown(String),
}

fn shorter(var: &str, usual: Duration) -> Duration {
    std::env::var(var).ok().and_then(|v| v.parse().ok()).map_or(usual, Duration::from_millis)
}

/// 口を1回呼ぶ。来た行を `got` に渡し、`got` が真を返したら終える。向こうが閉じるか、黙っていたら偽
fn call(h: &Host, op: Op, silent: Duration, mut got: impl FnMut(Line) -> bool) -> Result<bool> {
    let ssh = h.ssh();
    let mut child = Command::new(&ssh[0])
        .args(&ssh[1..])
        .args([h.host.as_str(), WORD])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // 手元の Ctrl-C で、止める知らせを運ぶ ssh まで落ちないように
        .process_group(0)
        .spawn()
        .context("ssh を動かせない")?;
    let ask = serde_json::to_string(&Request { v: VERSION, op })? + "\n";
    // 向こうがすぐ断って閉じていれば書けないが、わけは読むほうで分かる
    let _ = child.stdin.take().unwrap().write_all(ask.as_bytes());
    let out = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        for line in out.lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut done = false;
    while let Ok(line) = rx.recv_timeout(silent) {
        // 向こうのシェルが出す挨拶などは、読み飛ばす
        let Ok(line) = serde_json::from_str::<Line>(&line) else { continue };
        if got(line) {
            done = true;
            break;
        }
    }
    drop(rx);
    let _ = child.kill();
    let _ = child.wait();
    Ok(done)
}

/// 答えが1行で済む頼み。つながらなければ無し
fn ask(h: &Host, op: Op, silent: Duration) -> Result<Option<Line>> {
    let mut answer = None;
    call(h, op, silent, |l| {
        if l != Line::Beat {
            answer = Some(l);
        }
        answer.is_some()
    })?;
    Ok(answer)
}

/// 相手が使えるかを確かめ、相手の事実を聞く
pub fn hello(h: &Host) -> Result<crate::places::Facts> {
    match ask(h, Op::Hello, SILENT)? {
        Some(Line::Here { facts }) => Ok(facts),
        Some(Line::No { why }) => bail!("向こうが断った: {}", crate::visible_line(&why)),
        _ => bail!("つながらない"),
    }
}

/// 中身を向こうのリポジトリへ送る
fn push(h: &Host, cwd: &Path, commit: &str, job: &str) -> Result<()> {
    // `core.sshCommand` はシェルの文として読まれる
    let ssh = h.ssh().iter().map(|w| crate::queue::command_line(std::slice::from_ref(w))).collect::<Vec<_>>().join(" ");
    let to = format!("{}:garenne.git", h.host);
    let spec = format!("{commit}:refs/far/{job}");
    // 人が置いた hook は動かさない(ふつうの push ではないので)
    let args = ["-c", "core.hooksPath=/dev/null", "push", "--quiet", "--no-verify", "--no-signed", &to, &spec];
    let mut c = git_command(cwd, &args);
    c.env("GIT_SSH_COMMAND", ssh).env("GIT_SSH_VARIANT", "ssh").env_remove("GIT_SSH");
    text(&mut c, "push").map(drop)
}

/// 向こうに伝えるシグナル
pub(crate) const SIGNALS: [i32; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];

/// 手元で受けたシグナル(向こうに伝えるため)
static CAUGHT: AtomicI32 = AtomicI32::new(0);
/// 受けた回数
static TIMES: AtomicI32 = AtomicI32::new(0);

extern "C" fn catch(sig: libc::c_int) {
    CAUGHT.store(sig, Ordering::SeqCst);
    TIMES.fetch_add(1, Ordering::SeqCst);
}

/// 新しい頼みの番号
pub fn new_job() -> Result<String> {
    let mut b = [0u8; 12];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut b)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

/// 送って流し、出力をそのまま標準出力と標準エラーに出す
pub fn run(h: &Host, cwd: &Path, argv: &[String], sent: impl FnOnce(&Start)) -> Outcome {
    let made = snapshot(cwd).and_then(|s| Ok((s, new_job()?)));
    let (s, job) = match made {
        Ok(m) => m,
        Err(e) => return Outcome::Refused(format!("{e:#}")),
    };
    if let Err(e) = push(h, cwd, &s.commit, &job) {
        // 送ってよいかは、もう確かめてある。通信のせいかもしれないので、出し直せるものとする
        let why = format!("{e:#}");
        // 受け取る側が、空きが足りなくて断った
        return match why.split_once(FULL) {
            Some((_, full)) => {
                Outcome::Full(crate::visible_line(full.split("\\n").flat_map(str::lines).next().unwrap_or_default()))
            }
            None => Outcome::Offline(format!("中身を送れない: {why}")),
        };
    }
    let keep = KEEP.iter().map(|k| k.to_string()).collect();
    let start = Start { job, commit: s.commit, tree: s.tree, dir: s.dir, argv: argv.to_vec(), keep };
    sent(&start);
    let before = SIGNALS.map(|sig| unsafe {
        let old = libc::signal(sig, catch as *const () as libc::sighandler_t);
        // `nohup` などで無視することになっているものは、そのまま無視する
        if old == libc::SIG_IGN {
            libc::signal(sig, libc::SIG_IGN);
        }
        old
    });
    let end = follow(h, start);
    // 流れなかったなら、呼び手は続ける。止め方を戻し、もう止められていれば、そのシグナルで終わったことにする
    for (sig, old) in SIGNALS.into_iter().zip(before) {
        unsafe { libc::signal(sig, old) };
    }
    match end {
        Outcome::NotStarted(_) | Outcome::Full(_) if TIMES.swap(0, Ordering::SeqCst) > 0 => {
            Outcome::Signal(CAUGHT.load(Ordering::SeqCst))
        }
        end => end,
    }
}

/// 流し始め、終わりまで読む。切れたら、つなぎ直して続きを読む
fn follow(h: &Host, start: Start) -> Outcome {
    let give_up = shorter("GARENNE_FAR_GIVE_UP_MS", GIVE_UP);
    let silent = shorter("GARENNE_FAR_SILENT_MS", SILENT);
    let job = start.job.clone();
    // 頼みが届いたか。届いたか分からないうちは、同じ番号で頼み直す(向こうは1度しか流さない)
    let mut began = false;
    let mut next = 0;
    let mut heard = Instant::now();
    let mut told = false;
    let over = Arc::new(AtomicBool::new(false));
    let stopper = stop_when_caught(h.clone(), job.clone(), over.clone());
    let end = loop {
        if !began {
            match ask(h, Op::Start(start.clone()), silent) {
                Ok(Some(Line::Ok)) => (began, heard) = (true, Instant::now()),
                // 断られたなら、流れていない
                Ok(Some(Line::No { why })) => {
                    break Outcome::NotStarted(format!("向こうが断った: {}", crate::visible_line(&why)));
                }
                _ => {}
            }
        }
        if began {
            let mut end = None;
            let read = call(h, Op::Read { job: job.clone(), from: next }, silent, |l| {
                heard = Instant::now();
                match l {
                    Line::Out { n, fd, d } if n == next => {
                        next += 1;
                        if let Ok(b) = Base64::decode_vec(&d) {
                            show(fd, &b);
                        }
                    }
                    Line::End { n, code, signal } if n == next => {
                        end = Some(match (code, signal) {
                            (Some(c), _) => Outcome::Code(c),
                            (None, Some(s)) => Outcome::Signal(s),
                            _ => Outcome::Unknown("終わり方が分からない".into()),
                        });
                    }
                    Line::Failed { n, why, full } if n == next => {
                        let why = crate::visible_line(&why);
                        end = Some(if full { Outcome::Full(why) } else { Outcome::NotStarted(why) });
                    }
                    Line::Lost => end = Some(Outcome::Unknown("向こうで、流していたものが途中で居なくなった".into())),
                    Line::No { why } => {
                        end = Some(Outcome::Unknown(format!("向こうが断った: {}", crate::visible_line(&why))))
                    }
                    // 番号が飛んでいたら、つなぎ直して読み直す
                    Line::Out { .. } | Line::End { .. } | Line::Failed { .. } => return true,
                    Line::Ok | Line::Beat | Line::Here { .. } => {}
                }
                end.is_some()
            });
            if let Some(end) = end {
                break end;
            }
            if let Err(e) = read {
                break Outcome::Unknown(format!("{e:#}"));
            }
        }
        // つながらないまま止められたら、長くは待たない(2度押されたら、すぐ)
        let times = TIMES.load(Ordering::SeqCst);
        if times > 1 || (times == 1 && heard.elapsed() > Duration::from_secs(10).min(give_up)) {
            // 終わる前に、もう1度だけ伝えてみる
            let stop = Op::Stop { job: job.clone(), sig: CAUGHT.load(Ordering::SeqCst) };
            if let Ok(Some(Line::Ok)) = ask(h, stop, Duration::from_secs(5)) {
                break Outcome::Unknown("向こうに止めるよう頼んだ。終わりは見届けていない".into());
            }
            break Outcome::Unknown("止めたが、つながらないので、向こうで止まったかは分からない".into());
        }
        if heard.elapsed() > give_up {
            break Outcome::Unknown("つなぎ直せないので、どう終わったか分からない".into());
        }
        if !told {
            told = true;
            eprintln!("garenne: 別の Mac とのつなぎが切れた。つなぎ直す");
        }
        std::thread::sleep(Duration::from_millis(500).min(give_up / 4));
    };
    over.store(true, Ordering::SeqCst);
    let _ = stopper.join();
    end
}

/// 手元で Ctrl-C などを受けたら、向こうに止めるよう頼む
fn stop_when_caught(h: Host, job: String, over: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !over.load(Ordering::SeqCst) {
            let sig = CAUGHT.load(Ordering::SeqCst);
            if sig != 0 && matches!(ask(&h, Op::Stop { job: job.clone(), sig }, SILENT), Ok(Some(Line::Ok))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })
}

fn show(fd: u8, b: &[u8]) {
    // 読む側が閉じていても、終わりまで見届ける
    let _ = if fd == 2 {
        std::io::stderr().write_all(b)
    } else {
        let mut o = std::io::stdout();
        o.write_all(b).and_then(|()| o.flush())
    };
}

/// 終わり方を、手元で流したときと同じ形で返す(戻らない)
pub fn finish(o: Outcome) -> ! {
    let code = match o {
        Outcome::Code(c) => c,
        Outcome::Signal(s) => {
            unsafe {
                libc::signal(s, libc::SIG_DFL);
                libc::raise(s);
            }
            128 + s
        }
        Outcome::NotStarted(why) | Outcome::Full(why) | Outcome::Refused(why) | Outcome::Offline(why) => {
            eprintln!("garenne: 別の Mac で流していない: {why}");
            FAILED
        }
        Outcome::Unknown(why) => {
            eprintln!("garenne: 別の Mac で流した結果が分からない(通ったことにはしない): {why}");
            FAILED
        }
    };
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_places_are_remembered() {
        let of = |host: &str, key: &str| {
            places(&format!("[place.studio]\nconnect = \"ssh\"\nhost = \"{host}\"\nkey = \"\"\"{key}\"\"\"\n"))
        };
        assert_eq!(of("ci@studio", "~/.ssh/studio"), ["ci@studio", "~/.ssh/studio"]);
        // 鍵の中身やトークンを貼り間違えても、控えない
        assert_eq!(of("ci@studio", &format!("-----{} OPENSSH PRIVATE KEY-----\nhimitsu", "BEGIN")), ["ci@studio"]);
        assert_eq!(of("ops_himitsu", "/k\nhimitsu"), Vec::<String>::new());
    }

    #[test]
    fn secrets_are_told_by_name_and_by_what_is_inside() {
        for n in [".env", "prod.env", "a/.env.local", "AuthKey_X.p8", "x/id_ed25519", "k.PEM"] {
            assert!(secret_name(n), "{n}");
        }
        for n in ["app.env.tpl", ".env.example", "src/keys.rs", "environment"] {
            assert!(!secret_name(n), "{n}");
        }
        // このファイル自身が引っかからないように、つないで作る
        let long = "a".repeat(50);
        for s in [
            format!("x=ops{}{long}", "_"),
            format!("-----BEGIN {} KEY-----\nabc", "OPENSSH PRIVATE"),
            format!("-----BEGIN {} KEY BLOCK-----\nabc", "PGP PRIVATE"),
            format!("ghp{}{long}", "_"),
        ] {
            assert!(has_secret(s.as_bytes()), "{s}");
        }
        for s in
            ["drops_and_more_words_that_are_long_enough_to_look_like_one", "ops_short", "-----BEGIN PUBLIC KEY-----"]
        {
            assert!(!has_secret(s.as_bytes()), "{s}");
        }
        assert!(!has_secret(include_bytes!("far.rs")));
    }
}
