//! エージェントの呼ぶ `git` の包み。garenne が枠を作ったリポジトリの、共用の設定への書き込みを断る。
//!
//! worktree はみな、元のチェックアウトの `.git/config` を共用する。試しの台本が `git -C "$slot" remote set-url …` を、変数が空の
//! まま流すと、いまいる worktree に効き、人とほかのタスクの送り先まで変わる(2026-12-30 に1度起きた)。頼み方に任せず、`PATH` の
//! 先頭の包み([`crate::windows::write_gates`])で断る。人のシェルのペインには置かない。
//!
//! 断るのは書き込みだけ。読むこと・push・fetch・worktree ごとの設定・人の全体の設定・枠を持たないリポジトリ(試しのもの)は、そのまま
//! 通す。取り違えを防ぐもので、わざとの抜け道は塞がない(指定を略した `--fil` などは読まない)。包みを通らない書き込み(ファイルを直に書く、場所を直に指した git)は、ここでは止まらない。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 断るときの終わり方。包みは、これのほかなら本物を流す(包みを知らない前の版の garenne でも、git が止まらないように)
pub(crate) const REFUSED: i32 = 97;

/// 値を次の語に取る、`git` そのものの指定
const GIT_WITH_VALUE: &[&str] =
    &["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--super-prefix", "--config-env", "--attr-source"];

/// 値を次の語に取る、`git config` の指定
const CONFIG_WITH_VALUE: &[&str] = &["--file", "--blob", "--type", "--default", "--comment", "--value", "--url"];

/// `git config` の、書き込む指定(前の書き方)。git は、頭だけでも受ける
const CONFIG_WRITES: &[&str] =
    &["--add", "--replace-all", "--unset", "--unset-all", "--rename-section", "--remove-section", "--edit"];

/// `git config` の、書き込む語(新しい書き方)
const CONFIG_WRITE_WORDS: &[&str] = &["set", "unset", "rename-section", "remove-section", "edit"];

/// `git config` の、読むだけの語
const CONFIG_READ_WORDS: &[&str] = &["get", "list"];

/// `git remote` の、設定に書き込む語
const REMOTE_WRITES: &[&str] = &["add", "remove", "rm", "rename", "set-url", "set-branches"];

/// 設定への書き込み
#[derive(Debug, PartialEq, Eq)]
struct Write {
    /// 何を書こうとしたか(断る文に載せる)
    what: String,
    /// 書く先のファイルを指したもの(無ければ、リポジトリの共用の設定)
    file: Option<OsString>,
    /// `git config` か(環境変数 `GIT_CONFIG` で書く先が変わるのは、これだけ)
    config: bool,
    /// 1つの名前に1つの値を入れるだけなら、その名前と値
    same: Option<(String, String)>,
}

/// 共用でも、書いてよいもの:ブランチごとの追跡と、git-lfs・gh が自分で書く印
pub(crate) fn harmless(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    // `branch.autoSetupMerge` などは、リポジトリの全部のブランチに効く
    k.strip_prefix("branch.").is_some_and(|b| b.contains('.'))
        || k == "lfs.repositoryformatversion"
        || k.starts_with("lfs.") && (k.ends_with(".locksverify") || k.ends_with(".access"))
        || k.starts_with("remote.") && k.ends_with(".gh-resolved")
}

/// `git` そのものの指定と、その後ろ(サブコマンドから)に分ける
fn split(args: &[OsString]) -> (&[OsString], &[OsString]) {
    let mut at = 0;
    while let Some(a) = args.get(at).map(|a| a.to_string_lossy()) {
        if !a.starts_with('-') {
            break;
        }
        at += if GIT_WITH_VALUE.contains(&a.as_ref()) { 2 } else { 1 };
    }
    args.split_at(at.min(args.len()))
}

/// 共用の設定に書き込みうるものなら、その中身
fn writes(rest: &[OsString]) -> Option<Write> {
    let words: Vec<String> = rest.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let (cmd, words) = words.split_first()?;
    match cmd.as_str() {
        "remote" => {
            let word = words.iter().find(|w| !w.starts_with('-'))?;
            let name = words.iter().skip_while(|w| *w != word).skip(1).find(|w| !w.starts_with('-'));
            let what = format!("remote {word} {}", name.map_or("", |n| n));
            let same = match words {
                [w, name, url] if w == "set-url" && !name.starts_with('-') => {
                    Some((format!("remote.{name}.url"), url.clone()))
                }
                _ => None,
            };
            REMOTE_WRITES.contains(&word.as_str()).then(|| Write {
                what: what.trim_end().into(),
                file: None,
                config: false,
                same,
            })
        }
        "config" => config(words, &rest[1..]),
        _ => None,
    }
}

fn config(words: &[String], raw: &[OsString]) -> Option<Write> {
    let (mut plain, mut file, mut write) = (Vec::new(), None, false);
    // 足す・全部替えるなどの指定が無いか
    let mut bare = true;
    let mut at = 0;
    while let Some(w) = words.get(at) {
        at += 1;
        if !w.starts_with('-') || w == "-" {
            plain.push(w.as_str());
            // 新しい書き方の語(`set` など)のあとには、まだ指定が続く。名前が出たら、git は後ろを全部、値として読む
            // (`git config user.name x --global` は、共用の設定に書く)
            if plain.len() == 1 && (CONFIG_WRITE_WORDS.contains(&w.as_str()) || CONFIG_READ_WORDS.contains(&w.as_str()))
            {
                continue;
            }
            plain.extend(words[at..].iter().map(String::as_str));
            break;
        }
        if w == "--" {
            plain.extend(words[at..].iter().map(String::as_str));
            break;
        }
        const PLAIN: &[&str] =
            &["--local", "--type", "-t", "--bool", "--int", "--bool-or-int", "--path", "--replace-all", "--file", "-f"];
        bare &= PLAIN.contains(&w.as_str()) || w.starts_with("--type=") || w.starts_with("--file=");
        // 短い指定は、まとめて書ける(`-zf x`・`-fx`)
        if !w.starts_with("--") {
            let mut rest = &w[1..];
            while let Some(c) = rest.chars().next() {
                rest = &rest[c.len_utf8()..];
                match c {
                    'l' => return None,
                    'e' => write = true,
                    'f' | 't' => {
                        let value = if rest.is_empty() { raw.get(at).cloned() } else { Some(rest.into()) };
                        at += usize::from(rest.is_empty());
                        file = if c == 'f' { value } else { file };
                        break;
                    }
                    _ => {}
                }
            }
            continue;
        }
        match w.as_str() {
            // 人の全体の設定と、worktree ごとの設定は、共用のリポジトリのものでない
            "--global" | "--system" | "--worktree" => return None,
            "--file" => file = raw.get(at).cloned(),
            _ => {
                if let Some(f) = w.strip_prefix("--file=") {
                    file = Some(f.into());
                } else if w.len() > 3 && CONFIG_WRITES.iter().any(|o| o.starts_with(w.as_str())) {
                    write = true;
                } else if w.starts_with("--get") || w == "--list" {
                    return None;
                }
            }
        }
        if CONFIG_WITH_VALUE.contains(&w.as_str()) {
            at += 1;
        }
    }
    let key = match plain.as_slice() {
        [word, ..] if CONFIG_READ_WORDS.contains(word) => return None,
        [word, rest @ ..] if CONFIG_WRITE_WORDS.contains(word) => rest.first().copied().unwrap_or(""),
        [key, ..] if write => key,
        // 名前だけなら読む。値もあれば書く
        [key, _, ..] => key,
        [] if write => "",
        _ => return None,
    };
    // 節ごと消すとき(`branch.x`)。名前を替えるほうは、ほかの節(`remote.x`)にも替えられるので、通さない
    let gone = words.iter().any(|w| w == "--remove-section" || w == "remove-section");
    let renamed = words.iter().any(|w| w.starts_with("--ren") || w == "rename-section");
    let ours = gone && key.starts_with("branch.") || !renamed && harmless(key);
    let same = match plain.as_slice() {
        ["set", k, v] | [k, v] if bare && !CONFIG_WRITE_WORDS.contains(k) => Some((k.to_string(), v.to_string())),
        _ => None,
    };
    (!ours).then(|| Write { what: format!("config {key}").trim_end().into(), file, config: true, same })
}

/// `common`(共用の `.git`)のリポジトリが、枠の置き場 `root` に枠(`<リポジトリ>/slot-<N>`)を持つか。枠の中で作った試しの
/// リポジトリの worktree は、枠でない
fn shared(common: &Path, root: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let root = real(root);
    let Ok(list) = std::fs::read_dir(common.join("worktrees")) else { return false };
    list.flatten().any(|d| {
        let Ok(at) = std::fs::read_to_string(d.path().join("gitdir")) else { return false };
        // `worktree.useRelativePaths` なら、このフォルダからの相対で書いてある
        let at = d.path().join(at.trim_end());
        let Some(slot) = at.parent().map(real) else { return false };
        let Ok(rest) = slot.strip_prefix(&root) else { return false };
        if rest.components().count() != 2 || !rest.file_name().is_some_and(|n| n.to_string_lossy().starts_with("slot-"))
        {
            return false;
        }
        // 枠のほうも、ここを指しているか(丸ごと写したリポジトリにも、`worktrees/` は付いてくる)
        let back = std::fs::read_to_string(slot.join(".git")).unwrap_or_default();
        back.trim_end().strip_prefix("gitdir: ").is_some_and(|b| real(&slot.join(b)) == real(&d.path()))
    })
}

/// `-C` を順にたどった場所(空のものは、git と同じく、動かない)
fn base(globals: &[OsString]) -> PathBuf {
    let mut dir = std::env::current_dir().unwrap_or_default();
    let mut it = globals.iter();
    while let Some(a) = it.next() {
        if a == "-C" {
            dir.push(it.next().map_or(OsStr::new(""), |d| d));
        } else if GIT_WITH_VALUE.iter().any(|g| a == g) {
            it.next();
        }
    }
    dir
}

/// 書く先の、共用の `.git`
fn target(git: &OsStr, globals: &[OsString], w: &Write) -> Option<PathBuf> {
    if let Some(f) = w.file.clone().or_else(|| std::env::var_os("GIT_CONFIG").filter(|_| w.config)) {
        let f = base(globals).join(f);
        return (f.file_name()? == "config").then(|| f.parent().map(Path::to_path_buf))?;
    }
    let mut cmd = Command::new(git);
    cmd.args(globals).args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    use std::os::unix::ffi::OsStringExt;
    let mut path = out.stdout;
    while path.last() == Some(&b'\n') {
        path.pop();
    }
    Some(OsString::from_vec(path).into())
}

/// もう入っている値を、そのまま入れ直すだけか(husky などは、入れるたびに同じ `core.hooksPath` を書く。断ると、途中で止まる)
fn unchanged(git: &OsStr, common: &Path, w: &Write) -> bool {
    let Some((key, value)) = &w.same else { return false };
    let mut cmd = Command::new(git);
    cmd.args(["config", "--file"]).arg(common.join("config")).args(["--null", "--get-all", key]);
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| o.status.success() && o.stdout == [value.as_bytes(), b"\0"].concat())
}

/// `garenne git-gate <枠の置き場> <本物の git> <引数…>`。断るなら、わけを標準出力に書いて [`REFUSED`] で終わる。戻らない
pub fn gate(args: &[OsString], data: &Path) -> ! {
    let [root, git, args @ ..] = args else { std::process::exit(2) };
    let (globals, rest) = split(args);
    let Some(w) = writes(rest) else { std::process::exit(0) };
    let Some(common) = target(git, globals, &w).filter(|c| shared(c, Path::new(root))) else { std::process::exit(0) };
    if unchanged(git, &common, &w) {
        std::process::exit(0);
    }
    crate::windows::note_refused(data, "git");
    println!(
        "garenne: 共用のリポジトリの設定を書き換えるので、流さない(git {}。{})。\n\
         worktree はみな同じ設定を使うので、人とほかのタスクの git にも効く。\n\
         試し用のリポジトリのつもりなら、いまいるフォルダと `-C` の値を確かめる(変数が空だと、いまいるところに効く)。\n\
         1回だけ変えるなら `git -c <名前>=<値> …`。どうしても書き換えるなら、人に頼む。",
        crate::visible_line(&w.what),
        crate::visible_line(&common.join("config").to_string_lossy()),
    );
    std::process::exit(REFUSED);
}

/// 枠の置き場を書いておくファイル(`<データの置き場>/` の中)
const ROOT_FILE: &str = "slots-root";

/// 本体が立つときに、枠の置き場を書いておく。包みは CLI が書くこともあり(`garenne review` など)、エージェントが試しのために
/// 環境変数を変えていると、守るリポジトリが変わってしまうため
pub(crate) fn keep_root(data: &Path) -> anyhow::Result<()> {
    let root = crate::worktree::root()?;
    let root = root.to_str().ok_or_else(|| anyhow::anyhow!("枠の置き場が UTF-8 でない"))?;
    crate::wrap::write_if_changed(&data.join(ROOT_FILE), root, 0o600)
}

/// 守る枠の置き場。本体がまだ書いていなければ、いまの環境から決める
pub(crate) fn root(data: &Path) -> Option<PathBuf> {
    let kept = std::fs::read_to_string(data.join(ROOT_FILE)).ok().map(PathBuf::from).filter(|p| p.is_absolute());
    kept.or_else(|| crate::worktree::root().ok())
}

/// 包みの文。`exe` は garenne を呼ぶシェルの文。何度も呼ばれるので、関わりのないものは、garenne を立てずにそのまま流す
pub(crate) fn script(exe: &str, root: &Path) -> Option<String> {
    let root = crate::wrap::sh_quote(root.to_str()?);
    let mark = crate::windows::GATES_MARK;
    // 本物は、PATH のこのフォルダより後ろから探す(包みが重なっていれば、順にどれも通る)。後ろに無ければ、包みでないものにする
    // (包みどうしで呼び続けないように)
    // 呼んだ人の環境変数と同じ名前を使うと、本物の git とその子に渡る値が変わるので、名前に印を付ける
    Some(format!(
        "#!/bin/sh\n# garenne が書く。エージェントが、共用のリポジトリの設定を書き換えないようにする包み\n\
         _ggate_me=${{0%/*}}; _ggate_past=; _ggate_real=; _ggate_any=; _ggate_ifs=$IFS; IFS=:; set -f\n\
         for _ggate_d in $PATH; do\n\
         if [ \"$_ggate_d\" = \"$_ggate_me\" ]; then _ggate_past=1; _ggate_real=\n\
         elif [ -f \"$_ggate_d/git\" ] && [ -x \"$_ggate_d/git\" ]; then\n\
         [ -e \"$_ggate_d/{mark}\" ] || _ggate_any=${{_ggate_any:-$_ggate_d/git}}\n\
         [ -z \"$_ggate_past\" ] || _ggate_real=${{_ggate_real:-$_ggate_d/git}}\n\
         fi\n\
         done\n\
         IFS=$_ggate_ifs; set +f\n\
         _ggate_real=${{_ggate_real:-${{_ggate_any:-/usr/bin/git}}}}\n\
         case \" $* \" in\n\
         *\" config \"*|*\" remote \"*)\n\
         _ggate_said=$({exe} git-gate {root} \"$_ggate_real\" \"$@\" 2> /dev/null < /dev/null)\n\
         if [ $? = {REFUSED} ]; then printf '%s\\n' \"$_ggate_said\" >&2; exit 1; fi ;;\n\
         esac\n\
         exec \"$_ggate_real\" \"$@\"\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrote(line: &str) -> Option<String> {
        let args: Vec<OsString> = line.split(' ').map(|w| if w == "''" { "".into() } else { w.into() }).collect();
        writes(split(&args).1).map(|w| w.what)
    }

    #[test]
    fn only_writes_to_the_shared_settings_are_caught() {
        for (line, what) in [
            ("remote set-url origin /tmp/x", "remote set-url origin"),
            ("-C '' remote set-url origin /tmp/x", "remote set-url origin"),
            ("-c a.b=c --git-dir /x/.git --no-pager remote -v add up u", "remote add up"),
            ("remote rm origin", "remote rm origin"),
            ("config url./tmp/x.insteadOf https://github.com/me/proj", "config url./tmp/x.insteadOf"),
            ("config --local user.email t@example.com", "config user.email"),
            ("config core.hooksPath .husky", "config core.hooksPath"),
            ("config set --type bool core.bare true", "config core.bare"),
            ("config --add remote.origin.fetch x", "config remote.origin.fetch"),
            ("config --unset remote.origin.url", "config remote.origin.url"),
            ("config --unset-a remote.origin.url", "config remote.origin.url"),
            ("config unset user.name", "config user.name"),
            ("config --remove-section remote.origin", "config remote.origin"),
            ("config --type path core.hooksPath x", "config core.hooksPath"),
            ("config -t bool core.bare true", "config core.bare"),
            ("config -f/r/.git/config user.name t", "config user.name"),
            ("config user.name t --global", "config user.name"),
            ("config user.name t -f /tmp/x", "config user.name"),
            ("config remote.origin.tagOpt --no-tags", "config remote.origin.tagOpt"),
            ("config set user.name --worktree", "config user.name"),
            ("config -zf /r/.git/config user.name t", "config user.name"),
            ("config branch.autoSetupMerge false", "config branch.autoSetupMerge"),
            ("config --rename-section branch.a remote.b", "config branch.a"),
            ("config --rename-section branch.v1.0 remote.b", "config branch.v1.0"),
            ("config -e", "config"),
            ("config edit", "config"),
        ] {
            assert_eq!(wrote(line).as_deref(), Some(what), "{line}");
        }
        for line in [
            "remote",
            "remote -v",
            "remote get-url origin",
            "remote show origin",
            "remote update",
            "remote prune origin",
            "remote set-head origin -a",
            "config user.name",
            "config --get remote.origin.url",
            "config --get-regexp remote .*",
            "config get user.name",
            "config --list --show-origin",
            "config -zl",
            "config --type bool core.bare",
            "config -t bool core.bare",
            "config --default x user.name",
            "config --worktree user.name t",
            "config --global user.name t",
            "config set --global user.name t",
            "config get --all remote.origin.url",
            "config branch.a.merge refs/heads/a",
            "config --remove-section branch.a",
            "config lfs.https://github.com/o/r.git/info/lfs.locksverify true",
            "push -u origin config",
            "fetch origin",
            "commit -m config remote",
            "-C",
            "",
        ] {
            assert_eq!(wrote(line), None, "{line}");
        }
    }

    #[test]
    fn only_repositories_with_slots_are_guarded() {
        let d = std::env::temp_dir().join(format!("garenne git gate {}", std::process::id()));
        let root = d.join("wt");
        std::fs::create_dir_all(root.join("proj/slot-1/tmp/toy-wt")).unwrap();
        let has = |gitdir: &str| {
            let one = d.join("r/.git/worktrees/one");
            std::fs::create_dir_all(&one).unwrap();
            std::fs::write(one.join("gitdir"), format!("{gitdir}\n")).unwrap();
            shared(&d.join("r/.git"), &root)
        };
        let at = |p: &str| root.join(p).display().to_string();
        let slot = root.join("proj/slot-1/.git");
        std::fs::write(&slot, format!("gitdir: {}\n", d.join("r/.git/worktrees/one").display())).unwrap();
        assert!(has(&at("proj/slot-1/.git")));
        assert!(has("../../../../wt/proj/slot-1/.git"), "相対で書いてあっても");
        std::fs::write(&slot, format!("gitdir: {}\n", d.join("other/.git/worktrees/one").display())).unwrap();
        assert!(!has(&at("proj/slot-1/.git")), "枠は、ほかのリポジトリのもの(これは写し)");
        std::fs::write(&slot, "gitdir: ../../../r/.git/worktrees/one\n").unwrap();
        assert!(has(&at("proj/slot-1/.git")), "枠のほうが相対でも");
        assert!(!has(&at("proj/slot-1/tmp/toy-wt/.git")), "枠の中の、試しのもの");
        assert!(!has("/elsewhere/proj/slot-1/.git"));
        assert!(!shared(&d.join("none/.git"), &root));
        // 本体が書いておいた置き場が、環境変数より勝つ
        std::fs::write(d.join(ROOT_FILE), root.to_str().unwrap()).unwrap();
        assert_eq!(super::root(&d), Some(root.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
