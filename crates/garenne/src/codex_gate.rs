//! エージェントの呼ぶ `codex` の包み。1回で終わる実行を、人の Codex の履歴に残さない。
//!
//! エージェントが `codex exec` を流すと、会話が人の Codex のデスクトップの一覧に並ぶ。頼み方に任せず、`PATH` の先頭の包みで
//! `--ephemeral` を足す。人のシェルのペインには置かない([`crate::windows::write_gates`])。

use std::ffi::OsString;
use std::path::PathBuf;

/// 値を1つ取る指定(codex-cli 0.180.0 の `codex`・`codex exec`・`codex review` の `--help` から)
const WITH_VALUE: &[&str] = &[
    "--add-dir",
    "--approvals-reviewer",
    "--ask-for-approval",
    "--base",
    "--cd",
    "--color",
    "--commit",
    "--config",
    "--cyber-access-program",
    "--disable",
    "--effort",
    "--enable",
    "--env",
    "--image",
    "--local-provider",
    "--model",
    "--output-last-message",
    "--output-schema",
    "--profile",
    "--reasoning-summary",
    "--remote",
    "--remote-auth-token-env",
    "--sandbox",
    "--service-tier",
    "--thread-source",
    "--title",
    "--verbosity",
    "--web-search",
    "-C",
    "-a",
    "-c",
    "-i",
    "-m",
    "-o",
    "-p",
    "-s",
];

/// 指定と、その値を飛ばした、最初の語の場所(`--` か終わりまでに無ければ None)
fn first_word(args: &[OsString]) -> Option<usize> {
    let mut at = 0;
    loop {
        let a = args.get(at)?.to_string_lossy();
        // `-` は、標準入力から読む印
        if !a.starts_with('-') || a == "-" {
            return Some(at);
        }
        if a == "--" {
            return None;
        }
        at += if WITH_VALUE.contains(&a.as_ref()) { 2 } else { 1 };
    }
}

/// 流す引数を、履歴に残さない形にする。変えなければ None
///
/// - `codex exec …`(`exec review` も)に `--ephemeral` を足す
/// - `codex review …` には、その指定が無い。同じことをする `codex exec review …` に替える
/// - `codex exec resume`・`fork` は、前の会話が履歴にあるものなので、そのままにする
pub(crate) fn quiet(args: &[OsString]) -> Option<Vec<OsString>> {
    let at = first_word(args)?;
    let (head, rest) = (&args[..at], &args[at + 1..]);
    let put = |words: &[&str]| {
        Some(head.iter().cloned().chain(words.iter().map(OsString::from)).chain(rest.iter().cloned()).collect())
    };
    match args[at].to_str()? {
        "exec" | "e" => {
            let kept = first_word(rest).is_some_and(|i| rest[i] == "resume" || rest[i] == "fork");
            if kept || rest.iter().take_while(|a| *a != "--").any(|a| a == "--ephemeral") {
                return None;
            }
            put(&["exec", "--ephemeral"])
        }
        "review" => put(&["exec", "--ephemeral", "review"]),
        _ => None,
    }
}

/// 包みか、人のペインのラッパーか(どちらも、頭に garenne が書いたとある)
fn written_by_garenne(p: &std::path::Path) -> bool {
    use std::io::Read;
    // 名前付きパイプなどは、開くと待ち続ける
    if !std::fs::metadata(p).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut head = Vec::new();
    // 本物は大きいので、頭だけ読む
    let read = std::fs::File::open(p).and_then(|f| f.take(200).read_to_end(&mut head));
    read.is_ok() && head.starts_with(b"#!") && String::from_utf8_lossy(&head).contains("garenne が書く")
}

/// `garenne codex-gate <包みのフォルダ> <引数…>`。戻らない
pub fn run(args: &[OsString], data: &std::path::Path) -> ! {
    use std::os::unix::process::CommandExt;
    // 包みが、この garenne が codex-gate を知っているかを確かめる(古い版に戻すと、セッションの garenne だけが古い版になる)
    if args == ["ok"] {
        std::process::exit(0);
    }
    let Some((dir, args)) = args.split_first() else {
        eprintln!("garenne: codex の包みは、garenne が書いたものから呼ぶ");
        std::process::exit(2);
    };
    let path = std::env::var("PATH").unwrap_or_default();
    // 段の包みとセッションの包みが重なっていても、自分には戻らない。人のペインのラッパーも飛ばす(ラッパーは、エージェントの中では
    // PATH の次の codex、つまりこの包みに渡すので、互いに呼び続ける)
    let gates: Vec<PathBuf> = [PathBuf::from(dir), data.join("wrap/bin")]
        .into_iter()
        .chain(std::env::var_os(crate::wrap::WRAP_DIR_ENV).map(PathBuf::from))
        .chain(std::fs::read_dir(data.join("bin")).into_iter().flatten().flatten().map(|d| d.path()))
        // ほかのデータの置き場の包みも飛ばす(試験などで置き場だけが変わると、包みどうしが互いを本物とみなし、呼び続ける)
        // 空の項目は、探すとき([`crate::wrap::find_real`])と同じく、今のフォルダとして見る
        .chain(
            std::env::split_paths(&path)
                .map(|d| if d.as_os_str().is_empty() { ".".into() } else { d })
                .filter(|d| written_by_garenne(&d.join("codex"))),
        )
        .collect();
    let Some(real) = crate::wrap::find_real("codex", &path, &gates) else {
        eprintln!("garenne: 本物の codex が PATH に見つからない");
        std::process::exit(127);
    };
    let quiet = quiet(args);
    if quiet.is_some() {
        crate::windows::note_ephemeral(data);
    }
    let e = std::process::Command::new(&real).args(quiet.as_deref().unwrap_or(args)).exec();
    eprintln!("garenne: {} を流せない: {e}", crate::visible_line(&real.display().to_string()));
    std::process::exit(127);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(args: &str) -> Option<String> {
        let args: Vec<OsString> = args.split_whitespace().map(OsString::from).collect();
        quiet(&args).map(|a| a.iter().map(|a| a.to_str().unwrap()).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn one_shot_runs_leave_no_history() {
        for (from, to) in [
            ("exec hi", "exec --ephemeral hi"),
            ("e hi", "exec --ephemeral hi"),
            ("-m x -C dir exec -s read-only -", "-m x -C dir exec --ephemeral -s read-only -"),
            ("exec review --base main", "exec --ephemeral review --base main"),
            ("review --base main", "exec --ephemeral review --base main"),
            ("-c a=b review", "-c a=b exec --ephemeral review"),
            ("exec -- --ephemeral", "exec --ephemeral -- --ephemeral"),
            ("exec -C resume x", "exec --ephemeral -C resume x"),
            ("exec -- resume", "exec --ephemeral -- resume"),
            ("exec - ", "exec --ephemeral -"),
            ("--remote unix:// exec x", "--remote unix:// exec --ephemeral x"),
        ] {
            assert_eq!(got(from).as_deref(), Some(to), "{from}");
        }
        for same in [
            "",
            "--version",
            "hi",
            "resume --last",
            "login status",
            "app-server",
            "-m exec",
            "-- exec",
            "exec --ephemeral hi",
            "exec resume --last",
            "exec --json fork x",
            "exec -m m resume",
        ] {
            assert_eq!(got(same), None, "{same}");
        }
    }
}
