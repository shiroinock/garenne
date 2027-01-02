//! garenne は、Claude Code や Codex のセッションを管理する常駐サーバーです。
//! CLI、Mac の画面、スマホから依頼を受け、チケットからタスクを開始します。
//! タスクごとに作業場所を用意し、検査やレビューから PR のマージまでを進めます。
//! 途中の決定や成果物を記録し、人への質問やセッション間の通知を届けます。
//!
//! # 目的から探す
//! - 一時フォルダを作って終了時に消す → `discard::Made::new`。場所は `Made::path`、残すなら `Made::keep`
//! - 自分で書いたファイルを消す → `discard::file`
//! - 管理下のフォルダを消す → `discard::own`。作業を含み得る場合は `discard::work`
//! - git を実行する → `worktree::git`。待ち時間に上限を設けるなら `worktree::git_within`
//! - gh で PR の状態を読む → `github::see`。ブランチから探すなら `github::prs_of`
//! - エージェントの CLI を起動する → `server::start::start`。引数は `session::argv`
//! - モデル名を解決する → `models::resolve`
//! - JSONL に1件追記する → `store::append_json`
//! - 末尾の不完全な行を切り詰めて記録を読む → `store::read_repaired`。変更せず読むなら `store::read_only`
//! - 通知の JSONL に追記する → `store::Store::notify`
//! - 未読の通知を既読にせず読む → `store::Store::peek_unread`
//! - 人に質問を出す → `server::questions::question_op`。記録は `question::Questions::add`
//! - サーバーからセッションに通知を送る → `server::deliver::core_notify`
//! - 設定ファイルを読む → `crate::read_setting`。プロファイルなら `profile::load`
//! - ワークフローを名前で読み込む → `workflow::load`
//! - 現在時刻をミリ秒で得る → `store::now_ms`
//! - 外部コマンドにタイムアウトを指定する → `worktree::run`
//!
//! # セッションと PTY
//! - `session` — セッションを記録し、起動引数と環境変数を用意する
//! - `wrap` — シェルから起動したエージェントをセッションとして登録する
//! - `status` — hook から PTY にエージェントの状態を送る
//! - `subagents` — セッション内で動くサブエージェントを追う
//! - `duties` — ロールに応じた最初の依頼文と再開時の説明を作る
//! - `process` — プロセスの起動時刻や生存を調べる
//! - `leftover` — 終了したセッションが残したプロセスを見つけて止める
//! - `windows` — アプリが人の画面を奪うのを防ぐ。ブラウザの設定は windows.rs を見る
//!
//! # チケットとタスク
//! - `ticket` — チケットの変更を記録し、現在の状態を読む
//! - `naming` — 短い名前のないチケットに Haiku で名前を付ける
//! - `task` — タスクを作成し、参加者や予定の PR、決定を記録する
//! - `access` — 呼び出し元がそのタスクに対して何を頼めるか判定する
//! - `cloud` — チケットをクラウドに出せるか判定し、依頼文を作る
//! - `routine` — 定刻にチケットを作る条件を設定する
//! - `room` — この Mac と利用枠の空きからタスクリードを増やせるか判断する
//!
//! # 人への質問と承認
//! - `ask` — タスクの記録から人の回答を待つ項目を拾う
//! - `ask_words` — 作業の状況と判断してほしいことを質問文にする
//! - `ask_stop` — 通常の返事で許可を求めていないか検出する
//! - `question` — 質問と回答を保存する。期限の判定は question.rs を見る
//! - `permission` — 操作の許可を求める質問の項目をそろえる
//! - `scope` — 人に聞く操作と任せる操作を区別する
//! - `terms` — 質問文に避けたい言葉がないか term-check で調べる
//! - `request` — 人にレビューを依頼するときの項目をそろえる
//! - `permit` — マージの許可がどの PR と変更に対するものか確かめる
//! - `recall` — 操作後にマージの許可を取り消すべきか判定する
//!
//! # ワークフローとレビュー
//! - `workflow` — ワークフローの定義を探し、読み込んで検査する
//! - `policy` — リポジトリと変更ファイルに適用する方針を引く
//! - `flow` — タスクの履歴から次に進める工程を決める
//! - `runner` — 工程のコマンドを起動し、終了を管理する
//! - `review` — 読み取り専用のレビューを依頼し、回答を解釈する
//! - `review_cmd` — コミット済みの変更を CLI から一度だけレビューさせる
//! - `verify` — 動作確認を依頼し、結果と証拠を受け取る
//! - `gate` — PR を進めるか、待つか、戻すか、人に聞くかを判定する
//! - `merge` — マージの設定を読み、小さな指摘を issue に残す文を作る
//!
//! # Git と GitHub
//! - `worktree` — タスクの作業場所を用意し、git で差分や履歴を調べる
//! - `git_gate` — エージェントによる Git の共用設定への書き込みを防ぐ
//! - `git_drift` — 工程の前後で共用設定や既定ブランチの位置を比べる
//! - `github` — gh で PR を作成し、状態やチェック結果を取得する
//! - `runs` — 定刻またはブランチへの push で動く GitHub Actions のうち、通知する回を選ぶ
//!
//! # エージェントと設定
//! - `adapter` — エージェントに合わせてモデルや会話再開の引数を選ぶ
//! - `auth` — 起動前に認証の種類を確かめる
//! - `codex` — Codex の実行ファイルを探し、hook を設定する
//! - `codex_gate` — 一度限りの codex 実行を人の履歴に残さない
//! - `environment` — セッションをこの Mac とクラウドのどちらで動かすか指定する
//! - `profile` — 仕事の重さとロールに合うエージェントとモデルを引く
//! - `models` — 系列名からモデル ID を引く。製品ごとの差は models.rs を見る
//! - `pick` — エージェントとモデルを選んだ理由を記録する
//! - `setup` — 人が用意する鍵や設定と、不要になったときの消し方を調べる
//! - `skills` — ロールに合う skill を選んでセッションに渡す
//! - `skill_pack` — skill を渡す形式を選ぶ。製品ごとの形式は skill_pack.rs を見る
//!
//! # ファイルの保存と削除
//! - `discard` — 一時フォルダを作り、終了時に消す。削除の可否の確認と削除はここだけ
//! - `claude_tmp` — Claude Code の一時フォルダの場所を決める
//! - `blob` — 成果物を保存し、内容の SHA-256 で引く
//! - `disk` — 作業で使うディスク容量と空きを調べる
//! - `target` — 作業場所ごとの Cargo のビルド結果を減らす
//! - `trial` — 動作確認用に作った場所を片付ける
//!
//! # 通知と記録
//! - `store` — セッション宛ての通知を保存し、未読を取得して既読にする
//! - `since` — 人が前回読んだ位置から後の出来事を集める
//! - `records` — 記録の形式を比較し、旧版で読めなくなる項目を探す
//! - `doctor` — 記録の破損や残ったプロセス、未使用の設定を探す
//! - `stats` — 記録から期間ごとの実績を集計する
//! - `waits` — タスクリードが何を待っていたか記録する
//! - `spent` — Claude の出力から動作確認の時間の内訳を読む
//!
//! # 負荷と実行先
//! - `queue` — 重い処理の同時実行数を制限し、順番を決める
//! - `command_needs` — コマンドの文から、実行先に要ることを決める
//! - `places` — 検査などの処理を実行する場所を選ぶ
//! - `far` — 別の Mac に検査を依頼する
//! - `far_serve` — 別の Mac から依頼された検査を実行する
//! - `load` — この Mac の負荷を測り、仕事ごとに記録する
//! - `usage` — Claude と Codex の利用量を公式 CLI に問い合わせる。製品ごとの取得方法は usage.rs を見る
//! - `pace` — 週の利用枠を使う速度と週末の使用率を見積もる
//! - `spare` — 定期作業に回せる利用枠が余りそうか判断する
//! - `split` — 利用枠の余りに応じて仕事を渡す候補を選ぶ
//!
//! # サーバーと CLI
//! - `server` — CLI や画面の依頼を受けて処理する。server の下は server.rs を見る
//! - `client` — サーバーに依頼し、停止中なら起動する
//! - `proto` — CLI とサーバーでやり取りする要求と応答の型を探す
//! - `mcp` — 標準入出力で MCP ツールを提供する
//!
//! # 画面とスマホ
//! - `screen` — 画面と交換するデータの型を探す。Swift への変換は screen.rs を見る
//! - `page` — 仕事の詳細画面に依頼、PR、決定、報告をまとめる
//! - `monitor` — 負荷の履歴と待ち行列をリソースモニターに表示する
//! - `skills_view` — skill のインストール状況を画面に一覧表示する
//! - `phone` — 登録端末やスマホからの回答を記録する
//! - `operate` — スマホからのターミナル操作を許可できるか確かめる
//! - `tailscale` — この Mac の tailnet アドレスを調べる
//! - `push` — 回答待ちの件数を APNs で iPhone に通知する

mod access;
pub mod adapter;
pub mod ask;
pub mod ask_stop;
pub mod ask_words;
pub mod auth;
pub mod blob;
mod claude_tmp;
pub mod client;
pub mod cloud;
pub mod codex;
pub mod codex_gate;
pub mod command_needs;
mod discard;
pub mod disk;
pub mod doctor;
pub mod duties;
pub mod environment;
pub mod far;
pub mod far_serve;
pub mod flow;
pub mod gate;
mod git_drift;
pub mod git_gate;
pub mod github;
mod leftover;
pub mod load;
pub mod mcp;
pub mod merge;
pub mod models;
pub mod monitor;
pub mod naming;
pub mod operate;
pub mod pace;
pub mod page;
pub mod permission;
pub mod permit;
pub mod phone;
pub mod pick;
pub mod places;
pub mod policy;
#[cfg(feature = "test-support")]
pub use process::test_support;
mod process;
pub mod profile;
pub mod proto;
pub mod push;
pub mod question;
pub mod queue;
pub mod recall;
pub mod records;
pub mod request;
pub mod review;
pub mod review_cmd;
pub mod room;
pub mod routine;
pub mod runner;
pub mod runs;
pub mod scope;
pub mod screen;
pub mod server;
pub mod session;
pub mod setup;
pub mod since;
mod skill_pack;
pub mod skills;
pub mod skills_view;
pub mod spare;
pub mod spent;
pub mod split;
pub mod stats;
pub mod status;
pub mod store;
pub mod subagents;
mod tailscale;
pub mod target;
pub mod task;
mod terms;
pub mod ticket;
pub mod trial;
pub mod usage;
pub mod verify;
pub mod waits;
pub mod windows;
pub mod workflow;
pub mod worktree;
pub mod wrap;

use std::path::PathBuf;

/// 呼び手のセッションの ID を渡す環境変数(本体がセッションを起動するときに入れる)
pub const SESSION_ENV: &str = "GARENNE_SESSION_ID";

fn absolute_env(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn with_cwd(p: PathBuf) -> PathBuf {
    if p.is_relative() { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) } else { p }
}

fn fallback_root() -> PathBuf {
    PathBuf::from(format!("/tmp/garenne-{}", unsafe { libc::getuid() }))
}

/// 本体のソケット。`GARENNE_CORE_SOCK` で変えられる。既定は `$XDG_RUNTIME_DIR/garenne/core.sock`、
/// 無ければ `$XDG_STATE_HOME/garenne/core.sock`(`~/.local/state/garenne/core.sock`)
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_CORE_SOCK") {
        return with_cwd(PathBuf::from(p));
    }
    absolute_env("XDG_RUNTIME_DIR")
        .or_else(|| absolute_env("XDG_STATE_HOME"))
        .or_else(|| absolute_env("HOME").map(|h| h.join(".local/state")))
        .unwrap_or_else(fallback_root)
        .join("garenne/core.sock")
}

/// 画面用の口のソケット。`GARENNE_SCREEN_SOCK` で変えられる。既定は本体のソケット `core` の隣で、名前の
/// `.sock` の前に `-screen` を足したもの(`core.sock` なら `core-screen.sock`)
pub fn screen_socket_path(core: &std::path::Path) -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_SCREEN_SOCK") {
        return with_cwd(PathBuf::from(p));
    }
    let name = core.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "core.sock".into());
    let stem = name.strip_suffix(".sock").unwrap_or(&name);
    core.with_file_name(format!("{stem}-screen.sock"))
}

/// 本体のデータの置き場。`GARENNE_DATA_DIR` で変えられる。既定は `$XDG_DATA_HOME/garenne`
/// (`~/.local/share/garenne`)
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("GARENNE_DATA_DIR") {
        return with_cwd(PathBuf::from(p));
    }
    absolute_env("XDG_DATA_HOME")
        .or_else(|| absolute_env("HOME").map(|h| h.join(".local/share")))
        .unwrap_or_else(|| fallback_root().join("data"))
        .join("garenne")
}

/// 人が書く設定の置き場。`$XDG_CONFIG_HOME/garenne`(`~/.config/garenne`)。どちらの変数も無ければ None
/// (だれでも書ける /tmp の下には落とさない。設定には、流すコマンドも書けるので)
pub fn config_dir() -> Option<PathBuf> {
    absolute_env("XDG_CONFIG_HOME")
        .or_else(|| absolute_env("HOME").map(|h| h.join(".config")))
        .map(|d| d.join("garenne"))
}

/// 呼んだ人の環境 `env` での、人が書く設定の置き場(`config_dir` と同じ決め方)。どちらの変数も `env` に無ければ、自分の環境で決める
pub fn config_dir_of(env: &std::collections::BTreeMap<String, String>) -> Option<PathBuf> {
    let dir = |k: &str| env.get(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let theirs = dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|h| h.join(".config")));
    theirs.map(|d| d.join("garenne")).or_else(config_dir)
}

/// 人が書く設定のファイルを読む。無ければ None。途中のフォルダも含めて、リンクはあるのに先が無いときは断る
/// (書いたはずの設定が、黙って消えないように)
pub(crate) fn read_setting(p: &std::path::Path) -> anyhow::Result<Option<String>> {
    let is_link = |p: &std::path::Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    match std::fs::read_to_string(p) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !p.ancestors().any(|a| is_link(a) && !a.exists()) => {
            Ok(None)
        }
        Err(e) => Err(anyhow::anyhow!("読めない(リンクなら、その先を確かめる): {e}")),
    }
}

/// 人を表す送り手の印。セッションの ID には使えない
pub const HUMAN: &str = "human";

/// 本体がタスクのことで送る知らせの送り手の印(: を含むので、セッションの ID にも人の印にもならない)
pub const TASK_SENDER: &str = "garenne:task";

/// セッションの ID に使える形。ファイルの名前にするので、小文字の英字・数字と . _ - だけ(大文字と小文字を
/// 区別しないボリュームで、別の ID が同じファイルにならないように)。. で始めない。人の印 human は使えない
pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s != HUMAN
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

pub use garenne_pty::{visible, visible_line};

/// コマンドの出力を、端末に出せる形にする。色や太字の指定(`ESC [ … m`)は抜き、行の終わりの CR も落とし、ほかの制御文字は
/// 見える形にする
pub fn visible_output(out: &[u8]) -> String {
    let text = String::from_utf8_lossy(out).replace("\r\n", "\n");
    let mut plain = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\u{1b}[") {
        plain.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let n = tail.bytes().take_while(|b| b.is_ascii_digit() || matches!(b, b';' | b':')).count();
        if tail[n..].starts_with('m') {
            rest = &tail[n + 1..];
        } else {
            plain.push_str("\u{1b}[");
            rest = tail;
        }
    }
    visible(&(plain + rest))
}

/// 使い終われば消える、自分だけが読めるファイル
pub(crate) struct PrivateFile(PathBuf);

impl PrivateFile {
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = crate::discard::file(&self.0);
    }
}

pub(crate) fn private_file(text: &str) -> anyhow::Result<PrivateFile> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let p = std::env::temp_dir().join(format!("garenne-{}", process::new_mark()?));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
    let file = PrivateFile(p);
    f.write_all(text.as_bytes())?;
    Ok(file)
}

/// この garenne の版(コミットの日とコミット)。Nix の組み立てが、実行ファイルの隣の `share/garenne/version` に書く。
/// cargo で組み立てたものには無い
pub fn version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        let read = || -> Option<String> {
            let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
            let text = std::fs::read_to_string(exe.parent()?.parent()?.join("share/garenne/version")).ok()?;
            Some(text.trim().to_string()).filter(|t| !t.is_empty())
        };
        read().unwrap_or_else(|| "版の記録なし(cargo で組み立てたもの)".into())
    })
}

/// `$XDG_STATE_HOME`、無ければ `~/.local/state`(どちらも絶対パスのときだけ)
pub(crate) fn state_home() -> Option<PathBuf> {
    let abs = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    abs("XDG_STATE_HOME").or_else(|| abs("HOME").map(|h| h.join(".local/state")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_module_is_in_the_map() {
        use std::collections::BTreeSet;
        use std::fs;

        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![src.clone()];
        let mut errors = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let source = fs::read_to_string(&path).unwrap();
                let file = path.strip_prefix(&src).unwrap().display();
                let mut names = BTreeSet::new();
                for line in source.lines().take_while(|line| line.starts_with("//!")) {
                    if let Some((name, _)) = line.strip_prefix("//! - `").and_then(|s| s.split_once("` — "))
                        && !names.insert(name)
                    {
                        errors.push(format!("{file}: 一覧で重複: {name}"));
                    }
                }
                // CLI の main.rs にはライブラリの一覧がない。
                if path == src.join("main.rs") && names.is_empty() {
                    continue;
                }
                for line in source.lines() {
                    let code = line.split("//").next().unwrap().trim_end();
                    let Some(declaration) = code.strip_suffix(';') else {
                        continue;
                    };
                    let mut words = declaration.split_whitespace().rev();
                    if let (Some(name), Some("mod")) = (words.next(), words.next())
                        && !names.remove(name)
                    {
                        errors.push(format!("{file}: 一覧にない: {name}"));
                    }
                }
                for name in names {
                    errors.push(format!("{file}: 宣言がない: {name}"));
                }
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    /// ファイルとフォルダの名前は、中身を表すものにする。「だれが使うか」や「寄せ集め」の名前だと、別々の責務が集まる
    #[test]
    fn module_names_say_what_is_inside() {
        const VAGUE: [&str; 10] =
            ["common", "util", "utils", "misc", "helper", "helpers", "shared", "support", "general", "stuff"];
        let vague = |name: &str| name.split(['_', '-', '.']).any(|word| VAGUE.contains(&word));
        assert!(
            vague("cmd_common")
                && vague("utils")
                && vague("arg-helpers.cjs")
                && !vague("text_arg")
                && !vague("commonplace")
        );

        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut dirs = Vec::new();
        for c in ["garenne", "garenne-pty", "garenne-vt"] {
            dirs.extend(["src", "tests"].map(|d| crates.join(c).join(d)));
        }
        let mut found = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if vague(path.file_name().unwrap().to_str().unwrap()) {
                    found.push(path.display().to_string());
                }
                if path.is_dir() {
                    dirs.push(path);
                }
            }
        }
        let found = found.join("\n");
        assert!(found.is_empty(), "中身を表す名前にするか、持ち主のモジュールに移す:\n{found}");
    }

    #[test]
    fn output_keeps_words_but_not_terminal_controls() {
        let out = b"\x1b[1;31merror\x1b[0m: a\r\n\x1b[2Jb\x07\xff\x1b[38:5:1mc\x1b[";
        assert_eq!(super::visible_output(out), "error: a\n\\u{1b}[2Jb\\u{7}\u{fffd}c\\u{1b}[");
        assert_eq!(super::visible_line("a\nok\tb\u{1b}"), "a\\nok\\tb\\u{1b}");
    }

    /// `server` は、ほかの部品をまとめて使ういちばん上の層。部品のほうから使うと、全部が1つの循環になる。両方で使うものは、
    /// `proto` などの下の部品に置く
    #[test]
    fn parts_do_not_use_the_server() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut seen = 0;
        for f in std::fs::read_dir(src).unwrap().map(|f| f.unwrap().path()) {
            let name = f.file_name().unwrap().to_str().unwrap().to_string();
            // この試験のある lib.rs と、本体を立てる main.rs は除く
            if !f.is_file() || ["server.rs", "lib.rs", "main.rs"].contains(&&*name) {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            // `server`・`server::X`・`server as x`(`server_x` は別のもの)
            let server = |t: &str| {
                t.trim_start()
                    .strip_prefix("server")
                    .is_some_and(|t| !t.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
            };
            let used = text.split("crate::").skip(1).any(|t| match t.strip_prefix('{') {
                Some(group) => group.split(';').next().unwrap().split([',', '{', '}']).any(server),
                None => server(t),
            });
            assert!(!used, "{name} が server を使っている");
            seen += 1;
        }
        assert!(seen > 40, "{seen}");
    }
}
