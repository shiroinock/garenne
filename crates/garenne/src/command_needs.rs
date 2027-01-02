//! コマンドの文から、それを動かす先に要ることを決める。

use crate::places::Need;

/// コマンドの文から、動かす先に要ることを決める。いまと同じ種類の機械で流すのは、いつも要る。渡すものは、いつも非公開とみなす
/// (リポジトリが公開かは見ない)。
///
/// ほかへ送ってよいのは、文の全部が、良し悪しだけを見る検査と組み立てと分かるときだけ(できたものは、こちらには戻らない)。1つでも
/// 分からないものがあれば `human-files` を付け、この機械で流す
pub fn needs_of(cmd: &str) -> Vec<Need> {
    let known = Known::of_line(cmd).filter(|k| k.build || k.cargo);
    let k = known.unwrap_or_default();
    let mut needs = vec![
        "data = private".to_string(),
        format!("os = {}", std::env::consts::OS),
        format!("arch = {}", std::env::consts::ARCH),
    ];
    needs.extend((k.build || seems_to_build(cmd)).then(|| "build".into()));
    // Mac では、コマンドラインツールだけの `swift` に、テストのライブラリも、アプリ向けの SDK の一部も無い。Nix の開発環境の
    // 中でも、Xcode のものを使う
    let swift = (k.swift && cfg!(target_os = "macos")).then(|| "xcode >= 1".into());
    needs.extend(k.xcode.then(|| "xcode >= 26".into()).or(swift));
    needs.extend(k.nix.then(|| "tool.nix >= 2".into()));
    needs.extend(k.cargo.then(|| "tool.cargo >= 1".into()));
    needs.extend(known.is_none().then(|| "human-files".into()));
    needs.iter().map(|n| n.parse().expect("決まった言葉")).collect()
}

/// 中に、組み立てらしいものが見えるか。何をするか分からない文でも、ここではさせないと決めたことを見落とさないように、緩く見る
fn seems_to_build(cmd: &str) -> bool {
    const CARGO: [&str; 21] = [
        "test",
        "t",
        "check",
        "c",
        "clippy",
        "nextest",
        "build",
        "b",
        "run",
        "r",
        "bench",
        "install",
        "doc",
        "rustc",
        "fix",
        "llvm-cov",
        "miri",
        "watch",
        "hack",
        "expand",
        "tarpaulin",
    ];
    let words: Vec<&str> =
        cmd.split(|c: char| c.is_whitespace() || "'\"\\;()<>|&`".contains(c)).filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(i, w)| {
        // 指定(`+nightly`・`-q`)を飛ばした、次の言葉
        let next = words[i + 1..].iter().copied().find(|n| !n.starts_with(['-', '+'])).unwrap_or_default();
        match w.rsplit('/').next().unwrap_or(w) {
            "cargo" => CARGO.contains(&next),
            "nix" => ["build", "run", "develop", "shell", "flake"].contains(&next),
            "swift" => ["build", "test", "run"].contains(&next),
            "ios.sh" => next == "check",
            "xcodebuild" | "make" | "cmake" | "ninja" => true,
            _ => false,
        }
    })
}

/// 検査と組み立てだけと分かった文が、使うもの
#[derive(Clone, Copy, Default)]
struct Known {
    build: bool,
    cargo: bool,
    nix: bool,
    swift: bool,
    xcode: bool,
}

impl Known {
    /// シェルの文。1つでも分からないものがあれば None
    fn of_line(line: &str) -> Option<Known> {
        let mut all = Known::default();
        for c in simple_commands(line)? {
            let k = Known::of(&c.iter().map(String::as_str).collect::<Vec<_>>())?;
            all.build |= k.build;
            all.cargo |= k.cargo;
            all.nix |= k.nix;
            all.swift |= k.swift;
            all.xcode |= k.xcode;
        }
        Some(all)
    }

    /// 1つのコマンド
    fn of(words: &[&str]) -> Option<Known> {
        let none = Known::default();
        let assigns = |w: &&&str| {
            w.split_once('=')
                .is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        };
        let (sets, words) = words.split_at(words.iter().take_while(assigns).count());
        // リポジトリの外を指すもの
        let outside = |w: &&str| {
            (w.starts_with('/') && *w != "/dev/null")
                || w.starts_with('~')
                || w.split(['=', ':']).skip(1).any(|p| p.starts_with(['/', '~']))
                || w.split(['/', '=', ':']).any(|p| p == "..")
        };
        let Some((name, args)) = words.split_first() else { return Some(none) };
        // シェルに渡す文は、中で見る
        if let ("sh" | "bash" | "zsh", ["-c" | "-ec" | "-euc", line]) = (*name, args) {
            return if sets.iter().any(outside) { None } else { Known::of_line(line) };
        }
        if ["nix", "timeout"].contains(name) {
            let at = match *name {
                "timeout" => args.first().is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())).then_some(1),
                _ if args.first() == Some(&"develop") => {
                    args.iter().position(|a| ["-c", "--command"].contains(a)).map(|i| i + 1)
                }
                _ => None,
            };
            if let Some(at) = at {
                let (own, rest) = args.split_at(at);
                if own.iter().chain(sets).any(outside) || rest.is_empty() {
                    return None;
                }
                let k = Known::of(rest)?;
                // 開発環境の中のものは、Nix が用意する
                return Some(if *name == "nix" { Known { nix: true, cargo: false, build: true, ..k } } else { k });
            }
        }
        if words.iter().chain(sets).any(outside) {
            return None;
        }
        let has = |w: &[&str]| args.iter().any(|a| w.contains(&a.split('=').next().unwrap_or(a)));
        let build = Known { build: true, ..none };
        match *name {
            "cargo" => {
                let args = if args.first().is_some_and(|a| a.starts_with('+')) { &args[1..] } else { args };
                match *args.first()? {
                    "test" | "check" | "clippy" | "nextest" if !has(&["--fix"]) => Some(Known { cargo: true, ..build }),
                    "fmt" if has(&["--check"]) => Some(Known { cargo: true, ..none }),
                    _ => None,
                }
            }
            "nix" if !has(&["-o", "--out-link", "--profile"]) => match args {
                ["flake", "check", ..] | ["build", ..] => Some(Known { nix: true, ..build }),
                _ => None,
            },
            "swift" if matches!(args, ["build" | "test", ..]) => Some(Known { swift: true, ..build }),
            "scripts/ios.sh" | "./scripts/ios.sh" if args == ["check"] => Some(Known { xcode: true, ..build }),
            // 読むだけのもの
            "echo" | "printf" | "pwd" | "true" | "false" | "cat" | "ls" | "exit" | "cd" | "set" | "test" | "head"
            | "tail" | "grep" | "wc" => Some(none),
            _ => None,
        }
    }
}

/// シェルの文を、1つずつのコマンドの言葉に分ける。変数・置き換え・ファイルへの出力・括弧など、読み切れないものがあれば None
fn simple_commands(line: &str) -> Option<Vec<Vec<String>>> {
    let mut all = vec![vec![]];
    let mut word: Option<String> = None;
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match it.next()? {
                            c @ ('"' | '\\' | '$' | '`') => w.push(c),
                            '\n' => {}
                            c => w.extend(['\\', c]),
                        },
                        c => w.push(c),
                    }
                }
            }
            '\\' => match it.next()? {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            ' ' | '\t' => all.last_mut()?.extend(word.take()),
            '\n' | ';' | '|' | '&' => {
                // 裏で流すものは、読み切れない
                if c == '&' && it.next_if_eq(&'&').is_none() {
                    return None;
                }
                if c == '|' {
                    it.next_if_eq(&'|');
                }
                all.last_mut()?.extend(word.take());
                all.push(vec![]);
            }
            '>' => {
                // 捨てるか、もう一方に混ぜるだけのもの
                if word.take_if(|w| ["1", "2"].contains(&w.as_str())).is_none() {
                    all.last_mut()?.extend(word.take());
                }
                while it.next_if_eq(&' ').is_some() {}
                let mut to = String::new();
                while let Some(c) = it.next_if(|c| !c.is_whitespace() && !";|)".contains(*c)) {
                    to.push(c);
                }
                if !["/dev/null", "&1", "&2"].contains(&to.as_str()) {
                    return None;
                }
            }
            '#' if word.is_none() => return None,
            '$' | '`' | '(' | ')' | '{' | '}' | '<' | '*' | '?' | '[' | ']' | '!' => return None,
            c => word.get_or_insert_default().push(c),
        }
    }
    all.last_mut()?.extend(word.take());
    all.retain(|c| !c.is_empty());
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_known_to_be_a_check_can_be_sent() {
        let has = |cmd: &str, w: &str| needs_of(cmd).iter().any(|n| n.to_string().split(' ').next() == Some(w));
        for cmd in [
            "cargo test -q -p garenne --lib",
            "cargo +nightly clippy",
            "nix flake check --print-build-logs",
            "nix build --no-link",
            "nix develop --max-jobs 1 -c bash -c 'cargo fmt --check && cargo test 2>/dev/null'",
            "swift build --package-path app",
            "scripts/ios.sh check",
            "timeout 90 cargo test -- --skip stale_core",
            "sh -c 'cd app && RUST_LOG=info cargo test 2>&1 | tail -5'",
        ] {
            assert!(has(cmd, "build") && !has(cmd, "human-files"), "{cmd}: {:?}", needs_of(cmd));
        }
        // 書き換えるもの・この機械のものに触れるもの・分からないもの
        for cmd in [
            "cargo build --release",
            "nix develop -c bash -c 'cargo fmt; cargo test'",
            "cargo test --manifest-path ../other/Cargo.toml",
            "cargo run -- ${HOME}/data.json",
            "cargo test > /tmp/log",
            "cargo test --target-dir=$TMPDIR/t",
            "cargo update",
            "nix run .#tool",
            "make test",
            "scripts/verify.sh app x",
            "./check.sh",
            "rg cargo",
            "cargo clippy --fix --allow-dirty",
            "sh -c 'python3 gen.py && cargo test'",
            "sh -c 'cargo test > result.txt'",
            "sh -c 'cargo test && git push'",
            "sh -c 'cargo test --features \"$FEATURES\"'",
            "sh -c 'cargo test $(cat list)'",
            "sh -c 'cargo test &'",
            "nix build -o out",
            "nix flake check --override-input lib path:../lib",
            "nix build git+file:///abs",
            "nix develop",
        ] {
            assert!(has(cmd, "human-files"), "{cmd}: {:?}", needs_of(cmd));
        }
        for cmd in ["nix run .#tool", "swift run Foo", "cargo llvm-cov", "sh -c 'x; cargo +nightly -q test'"] {
            assert!(has(cmd, "build"), "{cmd}");
        }
        assert!(has("make test", "build") && has("cargo build", "build") && !has("rg cargo", "build"));
        assert!(has("cargo test", "tool.cargo") && !has("nix develop -c cargo test", "tool.cargo"));
        assert!(has("scripts/ios.sh check", "xcode") && !has("cargo test", "xcode"));
        for cmd in ["swift test", "swift build --package-path app", "nix develop -c swift test"] {
            assert_eq!(has(cmd, "xcode"), cfg!(target_os = "macos"), "{cmd}");
        }
    }
}
