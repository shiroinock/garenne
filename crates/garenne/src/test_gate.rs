//! エージェントが、この Mac で大きいテストを始めるのを断る(GitHub で動かすよう案内する)。
//!
//! 文書に書くだけでは守られなかった(2026-12-31 に、人が「仕組みで止める」と決めた)。`git` の包み([`crate::git_gate`])と同じく、
//! エージェントの `PATH` の先頭に `cargo` と `nix` の包みを置く。人のシェルのペインには置かない。
//!
//! 働くのは、リポジトリの根の `.garenne/tests.toml` に `big = "github"` とあるときだけ。`nix develop -c …` は、開発環境の cargo を
//! `PATH` の先頭に足すので、中で動かすコマンドの前に、包みをもう一度先頭に置く。シェルの文は読まない(実際に呼ばれた引数だけを見る)。
//!
//! 取り違えを防ぐもので、わざと避けるもの(cargo を場所で呼ぶ、など)は止めない。

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(crate) const FILE: &str = "test-gate.jsonl";

/// 断るときの終わり方。包みは、これと [`INSIDE`] のほかなら、本物をそのまま動かす(包みを知らない前の版でも止まらないように)
const REFUSED: i32 = 97;

/// 中で動かすコマンドにも、包みを置く
const INSIDE: i32 = 98;

/// 例外で動かすわけ
const EXCUSE_ENV: &str = "GARENNE_LOCAL_TESTS";

/// 開発環境の中で、`PATH` の先頭に戻す包みのフォルダ(エージェントの `PATH` のフォルダの中)。ほかの包み(xcrun など)は、
/// 開発環境のものより先に出さない
const AGAIN: &str = "test-gates";

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Did {
    Refused,
    Ran,
    /// 大きいテストを、わけを付けて動かした
    Excused,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    v: u32,
    at_ms: u64,
    did: Did,
    cmd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(1))
}

/// 頼まれたこと
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Big,
    Small,
    /// 中で別のコマンドを動かす
    Inside,
    Other,
}

/// 値を次の語に取る、`cargo` の指定(`--test` は別に見る)
const CARGO_WITH_VALUE: &[&str] = &[
    "-p",
    "--package",
    "--exclude",
    "--bin",
    "--example",
    "--bench",
    "-j",
    "--jobs",
    "--build-jobs",
    "--profile",
    "--cargo-profile",
    "-P",
    "-F",
    "--features",
    "--target",
    "--target-dir",
    "--manifest-path",
    "--lockfile-path",
    "--config",
    "--config-file",
    "--color",
    "--message-format",
    "--test-threads",
    "--retries",
    "--partition",
    "--run-ignored",
    "--no-tests",
    "--max-fail",
    "--status-level",
    "--final-status-level",
    "--failure-output",
    "--success-output",
    "--message-format-version",
    "--archive-file",
    "--archive-format",
    "--extract-to",
    "--workspace-remap",
    "--cargo-metadata",
    "--binaries-metadata",
    "--target-dir-remap",
    "--tool-config-file",
    "--user-config-file",
    "--show-progress",
    "--stress-count",
    "--stress-duration",
    "-Z",
    "-C",
];

/// 値を次の語に取る、テストのプログラムの指定(`--` の後ろ)
const HARNESS_WITH_VALUE: &[&str] =
    &["--skip", "--test-threads", "--color", "--format", "--logfile", "--shuffle-seed", "-Z"];

fn cargo(args: &[String]) -> Asked {
    let mut it = args.iter().map(String::as_str).peekable();
    // サブコマンドまでの、`+nightly` と全体の指定
    let sub = loop {
        match it.next() {
            None => return Asked::Other,
            Some(a) if a.starts_with('+') => {}
            Some(a) if CARGO_WITH_VALUE.contains(&a) => _ = it.next(),
            Some(a) if a.starts_with('-') => {}
            Some(a) => break a,
        }
    };
    match sub {
        "test" | "t" => {}
        "nextest" if it.next_if(|a| ["run", "r"].contains(a)).is_some() => {}
        _ => return Asked::Other,
    }
    // 名前の数・`--lib` だけを選んでいるか
    let (mut names, mut lib, mut others) = (0, false, false);
    while let Some(a) = it.next() {
        match a {
            "--" => break,
            "-h" | "--help" | "--no-run" => return Asked::Other,
            "--lib" => lib = true,
            // nextest の絞り込みの式
            "-E" | "--filter-expr" | "--filterset" => {
                it.next();
                names += 1;
            }
            "--test" => {
                it.next();
                others = true;
            }
            "--bin" | "--example" | "--bench" => {
                it.next();
                others = true;
            }
            a if CARGO_WITH_VALUE.contains(&a) => _ = it.next(),
            a if a.starts_with('-') => {
                let key = a.split('=').next().unwrap_or(a);
                let all = ["--tests", "--bins", "--examples", "--benches", "--all-targets", "--doc"];
                others |= ["--test", "--bin", "--example", "--bench"].contains(&key) || all.contains(&key);
                names += ["--filter-expr", "--filterset"].contains(&key) as usize;
            }
            // 空の名前(スクリプトの空の変数など)は、全部のテストに当たる
            a => names += !a.is_empty() as usize,
        }
    }
    while let Some(a) = it.next() {
        match a {
            a if HARNESS_WITH_VALUE.contains(&a) => _ = it.next(),
            a if a.starts_with('-') => {}
            a => names += !a.is_empty() as usize,
        }
    }
    match names {
        0 => Asked::Big,
        1 => Asked::Small,
        _ if lib && !others => Asked::Small,
        _ => Asked::Big,
    }
}

/// 中で動かすコマンドを渡す指定か(`-Lc` のように、ほかの短い指定とまとめたものも)
fn takes_command(a: &str) -> bool {
    let short = a.strip_prefix('-').and_then(|a| a.strip_suffix('c'));
    a == "--command" || short.is_some_and(|s| s.len() <= 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// `nix` 自身への引数(中で動かすコマンドと、`--` の後ろの、アプリに渡すものを除く)
fn own(args: &[String]) -> &[String] {
    args.split(|a| a == "--" || takes_command(a)).next().unwrap_or_default()
}

fn nix(args: &[String]) -> Asked {
    let own = own(args);
    let has = |w: &str| own.iter().any(|a| a == w);
    let sub = own.iter().map(String::as_str).find(|a| ["flake", "develop", "shell", "run", "build"].contains(a));
    match sub {
        Some("flake") if own.windows(2).any(|w| w == ["flake", "check"]) && !has("--help") && !has("--no-build") => {
            Asked::Big
        }
        Some("develop" | "shell") if args.get(own.len()).is_some_and(|a| takes_command(a)) => Asked::Inside,
        _ => Asked::Other,
    }
}

/// このフォルダのリポジトリが、大きいテストを GitHub で動かすと決めているか
fn guarded(dir: &Path) -> bool {
    #[derive(Deserialize)]
    struct Tests {
        big: Option<String>,
    }
    let Some(root) = dir.ancestors().find(|d| d.join(".git").exists()) else { return false };
    let text = match std::fs::read_to_string(root.join(".garenne/tests.toml")) {
        Ok(t) => t,
        // 読めないか書き損じて、黙って働かなくならないように
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    toml::from_str::<Tests>(&text).map_or(true, |t| t.big.as_deref() == Some("github"))
}

/// 引数で指した、テストするリポジトリの中の場所(指していなければ無し)
fn aimed(tool: &str, args: &[String]) -> Option<PathBuf> {
    if tool == "cargo" {
        let own = args.split(|a| a == "--").next().unwrap_or_default();
        let value = |k: &str| {
            let at = own.iter().position(|a| a == k || a.strip_prefix(k).is_some_and(|r| r.starts_with('=')))?;
            own[at].split_once('=').map(|(_, v)| v.to_string()).or_else(|| own.get(at + 1).cloned())
        };
        let dir = PathBuf::from(value("-C").unwrap_or_default());
        return match value("--manifest-path") {
            Some(m) => Some(dir.join(m).parent()?.to_path_buf()),
            None => (!dir.as_os_str().is_empty()).then_some(dir),
        };
    }
    // nix の、フォルダを指す flake の場所(`path:/x`・`./x#name`)
    let own = own(args);
    let at = own.iter().position(|a| ["check", "develop", "shell"].contains(&a.as_str()))?;
    own[at + 1..].iter().filter(|a| !a.starts_with('-') && a.contains(['/', '.'])).find_map(|a| {
        let a = a.split(['#', '?']).next()?;
        let dir = PathBuf::from(a.strip_prefix("path:").or(a.strip_prefix("git+file://")).unwrap_or(a));
        dir.is_dir().then_some(dir)
    })
}

/// `garenne test-gate <cargo か nix> <引数…>`。断るなら、わけを標準出力に書いて [`REFUSED`] で終わる。戻らない
pub fn gate(args: &[OsString], data: &Path) -> ! {
    let [tool, args @ ..] = args else { std::process::exit(2) };
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let asked = match tool.to_str() {
        Some("cargo") => cargo(&args),
        Some("nix") => nix(&args),
        _ => std::process::exit(2),
    };
    if asked == Asked::Other {
        std::process::exit(0);
    }
    let Ok(here) = std::env::current_dir() else { std::process::exit(0) };
    let there = aimed(&tool.to_string_lossy(), &args).and_then(|d| here.join(d).canonicalize().ok());
    // 引数の読み違いで働かなくならないように、別の場所を指していても、いまいるところも見る
    if !guarded(&here) && !there.is_some_and(|d| guarded(&d)) {
        std::process::exit(0);
    }
    if asked == Asked::Inside {
        std::process::exit(INSIDE);
    }
    let why = std::env::var(EXCUSE_ENV).ok().map(|w| w.trim().to_string()).filter(|w| !w.is_empty());
    let (did, why) = match (asked, why) {
        (Asked::Small, _) => (Did::Ran, None),
        (_, Some(why)) => (Did::Excused, Some(why)),
        _ => (Did::Refused, None),
    };
    let words: Vec<String> = std::iter::once(tool.to_string_lossy().into_owned()).chain(args).collect();
    let cmd = crate::queue::command_line(&words);
    if did == Did::Refused {
        println!(
            "garenne: 大きいテストなので、この Mac では実行しない({})。\n\
             下書きの PR に push して、GitHub で動かす。\n\
             ここで動かせるのは、名前を1つ付けたテスト(例: cargo test -p <クレート> --test <名前> -- <テストの名前>)と、cargo check などの型の検査。\n\
             GitHub で動かせないときか、人がよいと言ったときだけ、わけを付けて実行する: {EXCUSE_ENV}='<わけ>' <コマンド>",
            crate::visible_line(&cmd),
        );
    }
    let line = Line { v: 1, at_ms: crate::store::now_ms(), did, cmd, why };
    // 記録できなくても、止めるかどうかは変えない
    let _ = crate::store::append_json(&data.join(FILE), &line);
    std::process::exit(if did == Did::Refused { REFUSED } else { 0 });
}

/// `dir`(エージェントの `PATH` の先頭)と、その中の [`AGAIN`] に、包みを置く。`garenne` は garenne の場所(無ければ `dir` のもの)
pub(crate) fn write(dir: &Path, garenne: Option<&Path>) -> anyhow::Result<()> {
    let again = dir.join(AGAIN);
    garenne_pty::create_private_dir(&again)?;
    crate::wrap::write_if_changed(&again.join(crate::windows::GATES_MARK), crate::windows::MARKED, 0o644)?;
    let exe = garenne.map_or_else(|| dir.join("garenne"), PathBuf::from);
    for tool in ["cargo", "nix"] {
        let Some(body) = script(tool, &exe, &again) else { continue };
        for d in [dir, &again] {
            crate::wrap::write_if_changed(&d.join(tool), &body, 0o755)?;
        }
    }
    Ok(())
}

/// 包みの文。関わりのないものは、garenne を立てずにそのまま動かす
fn script(tool: &str, exe: &Path, again: &Path) -> Option<String> {
    let (exe, again) = (crate::wrap::sh_quote(exe.to_str()?), crate::wrap::sh_quote(again.to_str()?));
    let mark = crate::windows::GATES_MARK;
    let words = match tool {
        "cargo" => "*\" test \"*|*\" t \"*|*\" nextest \"*",
        _ => "*\" flake \"*|*\" develop \"*|*\" shell \"*",
    };
    // 本物は、PATH のこのフォルダより後ろの、包みでない最初のもの。開発環境の中では、この包みが2度出るので、はじめに出たところ
    // から探す。呼んだ人の環境変数と重ならないように、名前に印を付ける
    Some(format!(
        "#!/bin/sh\n# garenne が書く。エージェントが、この Mac で大きいテストを始めないようにする包み\n\
         _tgate_me=${{0%/*}}; _tgate_past=; _tgate_real=; _tgate_any=; _tgate_ifs=$IFS; IFS=:; set -f\n\
         for _tgate_d in $PATH; do\n\
         if [ \"$_tgate_d\" = \"$_tgate_me\" ]; then _tgate_past=1\n\
         elif [ -f \"$_tgate_d/{tool}\" ] && [ -x \"$_tgate_d/{tool}\" ] && [ ! -e \"$_tgate_d/{mark}\" ]; then\n\
         _tgate_any=${{_tgate_any:-$_tgate_d/{tool}}}\n\
         [ -z \"$_tgate_past\" ] || _tgate_real=${{_tgate_real:-$_tgate_d/{tool}}}\n\
         fi\n\
         done\n\
         IFS=$_tgate_ifs; set +f\n\
         _tgate_real=${{_tgate_real:-$_tgate_any}}\n\
         [ -n \"$_tgate_real\" ] || {{ echo '{tool}: command not found' >&2; exit 127; }}\n\
         case \" $* \" in\n\
         {words})\n\
         _tgate_said=$({exe} test-gate {tool} \"$@\" 2> /dev/null < /dev/null)\n\
         case $? in\n\
         {REFUSED}) printf '%s\\n' \"$_tgate_said\" >&2; exit 1 ;;\n\
         {INSIDE})\n\
         _tgate_in=\n\
         for _tgate_a do\n\
         shift; set -- \"$@\" \"$_tgate_a\"\n\
         case $_tgate_in$_tgate_a in\n\
         -c|--command|-[a-zA-Z]c|-[a-zA-Z][a-zA-Z]c) _tgate_in=1; set -- \"$@\" /bin/sh -c 'PATH=$0:$PATH; export PATH; exec \"$@\"' {again} ;;\n\
         esac\n\
         done ;;\n\
         esac ;;\n\
         esac\n\
         exec \"$_tgate_real\" \"$@\"\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_is_big_unless_one_name_picks_it() {
        use Asked::*;
        for (line, want) in [
            ("test", Big),
            ("+nightly --config a=b t --workspace", Big),
            ("test -p garenne --lib --profile ci -j 4", Big),
            ("test --test core -- --test-threads 1 --skip x", Big),
            ("test --test core -- flows permits", Big),
            ("test --test=core --lib -- a b", Big),
            ("test -- a b", Big),
            ("nextest run -p garenne", Big),
            ("test -q --test core -- flows::a --exact", Small),
            ("test --locked a_name", Small),
            ("test -p garenne --lib -- a b", Small),
            ("nextest run -E test(a)", Small),
            ("test --no-run", Other),
            ("nextest run --run-ignored all --status-level fail", Big),
            ("nextest run queue --run-ignored all", Small),
            ("nextest run --show-progress none --stress-count 5", Big),
            ("nextest list", Other),
            ("build -p test", Other),
            ("run -- test", Other),
            ("", Other),
        ] {
            let args: Vec<String> = line.split_whitespace().map(String::from).collect();
            assert_eq!(cargo(&args), want, "cargo {line}");
        }
        let empty = ["test", "--test", "core", "--", ""].map(String::from);
        assert_eq!(cargo(&empty), Big);
        for (line, want) in [
            ("flake check --print-build-logs", Big),
            ("--max-jobs 1 flake check", Big),
            ("flake check --no-build", Other),
            ("flake show", Other),
            ("build .#checks", Other),
            ("develop", Other),
            ("develop --max-jobs 1 -c nix flake check", Inside),
            ("shell nixpkgs#cargo --command cargo test", Inside),
            ("develop -Lc cargo test", Inside),
            ("develop . -- -c x", Other),
            ("flake check --override-input a path:../a", Big),
            ("run .#x -- -c", Other),
            ("run .#manage -- shell -c print(1)", Other),
            ("run .#x -- flake check", Other),
        ] {
            let args: Vec<String> = line.split_whitespace().map(String::from).collect();
            assert_eq!(nix(&args), want, "nix {line}");
        }
    }

    #[test]
    fn a_broken_setting_still_guards() {
        let d = std::env::temp_dir().join(format!("garenne-test-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".garenne")).unwrap();
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join(".git"), "").unwrap();
        for (text, want) in [("big = \"github\"", true), ("big = \"here\"", false), ("", false), ("big = ", true)] {
            std::fs::write(d.join(".garenne/tests.toml"), text).unwrap();
            assert_eq!(guarded(&d.join("a/b")), want, "{text}");
        }
        std::fs::write(d.join(".garenne/tests.toml"), b"\xff\xfeb\0").unwrap();
        assert!(guarded(&d));
        std::fs::remove_file(d.join(".garenne/tests.toml")).unwrap();
        assert!(!guarded(&d));

        let at = d.to_str().unwrap();
        for (tool, line, want) in [
            ("cargo", format!("test --manifest-path {at}/a/Cargo.toml"), Some("a")),
            ("cargo", format!("-C {at} test --manifest-path=a/Cargo.toml"), Some("a")),
            ("cargo", format!("test -- --manifest-path {at}/Cargo.toml"), None),
            ("nix", format!("flake check {at}"), Some("")),
            ("nix", format!("develop --max-jobs 1 path:{at}/a#x -c cargo test"), Some("a")),
            ("nix", "flake check .#nothing-here/x github:a/b".into(), Some(".")),
            ("nix", format!("develop -c ls {at}"), None),
        ] {
            let args: Vec<String> = line.split_whitespace().map(String::from).collect();
            let want = want.map(|w| if w == "." { PathBuf::from(".") } else { d.join(w) });
            assert_eq!(aimed(tool, &args), want, "{tool} {line}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
