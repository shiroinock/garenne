//! 消す・名前を変える処理が、決めたファイルの外に無いことを、本番のコードの文字を読んで確かめる。
//!
//! フォルダを消す・ファイルを消す・名前を変えるのは `discard.rs` だけ。git に消させる・捨てさせるのは、[`ALLOWED`] に並べたところだけ。
//! 数も合わせるので、増やすと落ち、一覧を直した差分がレビューで見える。
//!
//! 見つけられないもの:`scripts/` などの台本・名前を組み立てて渡すコマンド・ほかの言葉(python など)に頼むもの・
//! ファイルを空にする(`File::create`・`set_len`)・別の crate の関数が消すもの・エージェントが自分で打つ `rm`。

use std::collections::BTreeMap;
use std::path::Path;

/// 消す・名前を変える関数の名前(取り込みや別名を付ける行にも出る)
const NAMES: &[&str] = &[
    "remove_dir_all",
    "remove_dir",
    "remove_file",
    "rename",
    "unlink",
    "unlinkat",
    "rmdir",
    "renameat",
    "renameatx_np",
    "renameat2",
    "renamex_np",
];
/// 消す・名前を変えるコマンド(場所まで書いてあっても見る)
const COMMANDS: &[&str] = &["rm", "rmdir", "unlink", "trash", "shred", "mv"];
/// git などに渡すと、消す・捨てることになる言葉
const WORDS: &[&str] =
    &["clean", "reset", "prune", "-D", "-delete", "--delete", "restore", "remove", "gc", "update-ref"];

/// 許すところ:ファイル・名前・数・わけ
const ALLOWED: &[(&str, &str, usize, &str)] = &[
    ("garenne/discard.rs", "remove_dir_all", 1, "フォルダを消す、ただ1か所"),
    ("garenne/discard.rs", "remove_file", 7, "控え・ソケット・リンク(脇に置いた印も)を外す。フォルダには効かない"),
    (
        "garenne/discard.rs",
        "rename",
        8,
        "消す前に脇へ置く・戻す・脇に置いた印を付け替える・書き終えた控えを差し替える・作り終えたフォルダに名前を付ける",
    ),
    (
        "garenne-pty/server.rs",
        "remove_file",
        1,
        "だれも待っていないと確かめた、自分のソケット(別の crate なので、部品を使えない)",
    ),
    ("garenne/worktree.rs", "\"clean\"", 1, "枠を空ける。人が捨ててよいと言ったときだけ(free_slot の discard)"),
    ("garenne/worktree.rs", "\"reset\"", 2, "枠を空ける。同上(もう1つは bisect reset で、途中のものをやめるだけ)"),
    ("garenne/worktree.rs", "\"-D\"", 2, "枠を空けたタスクのブランチを消す。呼ぶ側が、届いていないコミットを先に見る"),
    ("garenne/worktree.rs", "\"prune\"", 2, "フォルダがもう無い作業場所の、登録だけを外す"),
    ("garenne/far_serve.rs", "\"clean\"", 2, "頼まれた仕事を流す、管理下の作業場所だけ(slots/<番号>)"),
    ("garenne/far_serve.rs", "\"reset\"", 1, "頼まれた仕事を流す、管理下の作業場所だけ(slots/<番号>)"),
    ("garenne/far_serve.rs", "\"update-ref\"", 1, "受け取った側の置き場の、古い頼みの印(refs/far/…)だけ"),
    (
        "garenne/far_serve.rs",
        "\"gc\"",
        1,
        "Nix の、どこからも使われていないもの。人が `--clean-nix` で nix の場所を書いたときだけ、その nix で消す",
    ),
    ("garenne/git_gate.rs", "\"remove\"", 1, "消すのでなく、設定を書き換えるコマンドを見分ける言葉"),
    ("garenne/git_gate.rs", "\"rm\"", 1, "消すのでなく、設定を書き換えるコマンドを見分ける言葉"),
    ("garenne/server/watch.rs", "\"clean\"", 1, "消すのでなく、通知の種類の名前"),
    ("garenne/usage/claude.rs", "\"reset\"", 1, "消すのでなく、利用枠の出力から、リセットの時刻の行を探す言葉"),
];

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Mark(char),
}

/// Rust の文を、名前・文字列・記号に分ける(注は捨てる)
fn tokens(src: &str) -> Vec<Token> {
    let c: Vec<char> = src.chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    while i < c.len() {
        let is_word = |x: char| x.is_alphanumeric() || x == '_';
        if at(i) == '/' && at(i + 1) == '/' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if at(i) == '/' && at(i + 1) == '*' {
            let mut deep = 0;
            loop {
                match (at(i), at(i + 1)) {
                    ('/', '*') => (deep, i) = (deep + 1, i + 2),
                    ('*', '/') => (deep, i) = (deep - 1, i + 2),
                    _ => i += 1,
                }
                if deep == 0 || i >= c.len() {
                    break;
                }
            }
        } else if is_word(at(i)) {
            let from = i;
            while is_word(at(i)) {
                i += 1;
            }
            let word: String = c[from..i].iter().collect();
            // r"…"・r#"…"#・br"…"・b"…"・c"…"(r#名前 は、名前)
            let hashes = (i..).take_while(|j| at(*j) == '#').count();
            let raw = matches!(word.as_str(), "r" | "br" | "cr") && at(i + hashes) == '"';
            if raw {
                let from = i + hashes + 1;
                let end = |j: usize| at(j) == '"' && (1..=hashes).all(|h| at(j + h) == '#');
                let to = (from..c.len()).find(|j| end(*j)).unwrap_or(c.len());
                out.push(Token::Text(c[from..to].iter().collect()));
                i = to + 1 + hashes;
            } else if !(matches!(word.as_str(), "b" | "c") && at(i) == '"') {
                out.push(Token::Word(word));
            }
        } else if at(i) == '"' {
            let mut text = String::new();
            i += 1;
            while i < c.len() && c[i] != '"' {
                if c[i] == '\\' {
                    i += 1;
                }
                text.push(at(i));
                i += 1;
            }
            i += 1;
            out.push(Token::Text(text));
        } else if at(i) == '\'' && (at(i + 1) == '\\' || at(i + 2) == '\'') {
            // 文字(寿命の印 'a は、下で記号になる)
            i += if at(i + 1) == '\\' { 3 } else { 2 };
            while i < c.len() && c[i] != '\'' {
                i += 1;
            }
            i += 1;
        } else {
            if !at(i).is_whitespace() {
                out.push(Token::Mark(at(i)));
            }
            i += 1;
        }
    }
    out
}

/// `from` の開く括弧に合う、閉じる括弧の次
fn close(t: &[Token], from: usize) -> usize {
    let mut deep = 0;
    for (i, x) in t.iter().enumerate().skip(from) {
        match x {
            Token::Mark('(' | '[' | '{') => deep += 1,
            Token::Mark(')' | ']' | '}') => deep -= 1,
            _ => {}
        }
        if deep == 0 {
            return i + 1;
        }
    }
    t.len()
}

/// `#[cfg(test)]` の付いた項目 `t[i..]` の次
fn after_item(t: &[Token], mut i: usize) -> usize {
    let word = |i: usize| match t.get(i) {
        Some(Token::Word(w)) => w.as_str(),
        _ => "",
    };
    // 見える範囲や `unsafe` などを飛ばした、はじめの語
    let mut head = i;
    while matches!(word(head), "pub" | "unsafe" | "async" | "extern" | "default")
        || matches!(t.get(head), Some(Token::Mark('(') | Token::Text(_)))
        || (word(head) == "const" && matches!(word(head + 1), "fn" | "unsafe" | "async" | "extern"))
    {
        head = if t[head] == Token::Mark('(') { close(t, head) } else { head + 1 };
    }
    let line = matches!(word(head), "let" | "const" | "static" | "use" | "type");
    let item = matches!(word(head), "fn" | "mod" | "impl" | "struct" | "enum" | "union" | "trait" | "macro_rules");
    while i < t.len() {
        match t[i] {
            // 入れているほうが終わった(最後の引数や欄)
            Token::Mark(')' | ']' | '}') => return i,
            Token::Mark(';') => return i + 1,
            Token::Mark(',') if !line && !item => return i + 1,
            Token::Mark('{') if !line => return close(t, i),
            Token::Mark('(' | '[' | '{') => i = close(t, i),
            _ => i += 1,
        }
    }
    i
}

/// 試験だけのもの(ちょうど `#[cfg(test)]` の付いた項目)と、ほかの属性の中を除く。試験だけの、別のファイルのモジュールの名前も返す
fn real(t: &[Token]) -> (Vec<Token>, Vec<String>) {
    let (mut out, mut mods, mut i) = (Vec::new(), Vec::new(), 0);
    let test = tokens("#[cfg(test)]");
    while i < t.len() {
        let attr = |i: usize| t.get(i) == Some(&Token::Mark('#')) && t.get(i + 1) == Some(&Token::Mark('['));
        if t[i..].starts_with(&test) {
            i += test.len();
            while attr(i) {
                i = close(t, i + 1);
            }
            let end = after_item(t, i);
            if let [.., Token::Word(m), Token::Word(name), Token::Mark(';')] = &t[i..end]
                && m == "mod"
            {
                mods.push(name.clone());
            }
            i = end;
        } else if attr(i) {
            i = close(t, i + 1);
        } else {
            out.push(t[i].clone());
            i += 1;
        }
    }
    (out, mods)
}

/// 文字列 `s` が、コマンドの名前か、消す言葉か、消すシェルの文か
fn removes(s: &str) -> bool {
    let name = |w: &str| w.rsplit('/').next().unwrap_or_default().to_string();
    if COMMANDS.contains(&name(s).as_str()) || WORDS.contains(&s) {
        return true;
    }
    // シェルの文は、コマンドごとに分けて見る
    s.split([';', '|', '&', '\n', '(', ')', '`', '{', '}']).any(|part| {
        let before = |w: &&str| {
            let set = w.split_once('=').is_some_and(|(k, _)| k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            set || matches!(*w, "sudo" | "exec" | "command" | "then" | "do" | "else" | "!" | "env" | "nohup" | "time")
        };
        let words: Vec<&str> = part.split_whitespace().skip_while(before).collect();
        let Some((first, rest)) = words.split_first() else { return false };
        let has = |all: &[&str]| rest.iter().any(|w| all.contains(w));
        match name(first).as_str() {
            c if COMMANDS.contains(&c) => !rest.is_empty(),
            "git" => has(WORDS) || has(&["rm", "mv"]),
            "find" => has(&["-delete"]) || has(COMMANDS),
            "xargs" => has(COMMANDS),
            _ => false,
        }
    })
}

/// 見つけた名前と、数
fn found(src: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for t in real(&tokens(src)).0 {
        let hit = match &t {
            Token::Word(w) => NAMES.contains(&w.as_str()).then(|| w.clone()),
            Token::Text(s) => removes(s).then(|| format!("\"{s}\"")),
            Token::Mark(_) => None,
        };
        if let Some(h) = hit {
            *out.entry(h).or_insert(0) += 1;
        }
    }
    out
}

/// ファイル `p` が、試験だけのモジュールとして取り込むファイルとフォルダ
fn test_only(p: &Path, src: &str) -> Vec<std::path::PathBuf> {
    let (dir, stem) = (p.parent().unwrap(), p.file_stem().unwrap().to_str().unwrap());
    let base = if ["lib", "main", "mod"].contains(&stem) { dir.to_path_buf() } else { dir.join(stem) };
    let mods = real(&tokens(src)).1;
    mods.iter().flat_map(|m| [base.join(format!("{m}.rs")), base.join(m)]).collect()
}

fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        match e.file_type().unwrap().is_dir() {
            true => files(&e.path(), out),
            false if e.path().extension().is_some_and(|x| x == "rs") => out.push(e.path()),
            false => {}
        }
    }
}

#[test]
fn nothing_is_removed_outside_the_listed_places() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut all = Vec::new();
    for c in std::fs::read_dir(crates).unwrap() {
        let c = c.unwrap().path();
        if !c.join("Cargo.toml").is_file() {
            continue;
        }
        files(&c.join("src"), &mut all);
        if c.join("build.rs").exists() {
            all.push(c.join("build.rs"));
        }
    }
    let read = |p: &std::path::PathBuf| std::fs::read_to_string(p).unwrap();
    let tests: Vec<_> = all.iter().flat_map(|p| test_only(p, &read(p))).collect();
    all.retain(|p| !tests.iter().any(|t| p.starts_with(t)));
    assert!(all.len() > 50 && all.iter().any(|p| p.ends_with("garenne/src/discard.rs")), "本番のコードが見えていない");
    let mut got: BTreeMap<(String, String), usize> = BTreeMap::new();
    for p in &all {
        let name = p.strip_prefix(crates).unwrap().to_str().unwrap().replace("/src/", "/");
        for (what, n) in found(&read(p)) {
            got.insert((name.clone(), what), n);
        }
    }
    let want: BTreeMap<_, _> = ALLOWED.iter().map(|(f, w, n, _)| ((f.to_string(), w.to_string()), *n)).collect();
    let odd: Vec<_> = got.iter().filter(|(k, n)| want.get(k) != Some(n)).collect();
    let gone: Vec<_> = want.iter().filter(|(k, _)| !got.contains_key(k)).collect();
    assert!(
        odd.is_empty() && gone.is_empty(),
        "消す・名前を変えるのは、crates/garenne/src/discard.rs の関数を使う。どうしても要るなら、わけを付けて ALLOWED に足す。\n\
         一覧と違う: {odd:#?}\n一覧にあるのに無い: {gone:#?}"
    );
    assert!(ALLOWED.iter().all(|(.., why)| why.chars().count() >= 5), "わけを書く");
}

/// 試験のコードと本番のコードを、間違えて分けない
#[test]
fn the_reader_tells_real_code_from_tests() {
    let n = |src: &str| found(src).values().sum::<usize>();
    // 見つける
    for src in [
        "fn a() { std::fs::remove_dir_all(p); }",
        "use std::fs::{self, remove_file as f};",
        "use std::fs::rename;",
        "fn a() { fs :: remove_dir (p) }",
        "fn a() { git(top, &[\"clean\", \"-f\"]); }",
        "fn a() { Command::new(\"rm\"); }",
        "fn a() { sh(\"cd x && rm -rf y\"); }",
        "fn a() { sh(r#\"git clean -f\"#); }",
        // 試験の前と後ろ
        "#[cfg(test)]\nmod tests { fn x() { let a = '{'; let b = \"}\"; } }\nfn a() { fs::remove_file(p) }",
        "#[cfg(test)]\nuse x::y;\nfn a() { fs::remove_file(p) }",
        "#[cfg(test)]\npub fn t(x: [u8; 2]) -> u8 { 1 }\nfn a() { fs::remove_file(p) }",
        "#[cfg(test)]\nmod tests;\nfn a() { fs::remove_file(p) }",
        "struct S { #[cfg(test)] t: u8, }\nfn a() { fs::remove_file(p) }",
        // 試験のときだけではない
        "#[cfg(not(test))]\nfn a() { fs::remove_file(p) }",
        "#[cfg(any(test, unix))]\nfn a() { fs::remove_file(p) }",
        "// #[cfg(test)]\nfn a() { fs::remove_file(p) }",
        "const X: &str = \"#[cfg(test)]\"; fn a() { fs::remove_file(p) }",
        "fn a<'a>(x: &'a str) { fs::remove_file(x) }",
        "fn a() { let q = '\"'; fs::remove_file(p); let r = '\"'; }",
        "fn a() { let q = '\\''; fs::remove_file(p) }",
        "fn a() { let s = \"\\\"\"; fs::remove_file(p) }",
        "/* /* */ */ fn a() { fs::remove_file(p) }",
        "mod tests { fn a() { fs::remove_file(p) } }",
        // 試験だけの引数や欄が、最後にある
        "fn a(p: &Path, #[cfg(test)] hook: u8) { fs::remove_file(p) }",
        "struct S { #[cfg(test)] t: u8 }\nfn a() { fs::remove_file(p) }",
        "fn a() { #[cfg(test)] let x = S { a: 1 }; fs::remove_file(p) }",
        "fn a() { #[cfg(test)] { x() } fs::remove_file(p) }",
        "#[cfg(test)]\nconst fn t() {}\nfn a() { fs::remove_file(p) }",
        "#[cfg(test)]\nconst T: S = S { a: 1 };\nfn a() { fs::remove_file(p) }",
        // コマンド
        "fn a() { Command::new(\"/bin/rm\"); }",
        "fn a() { Command::new(\"mv\"); }",
        "fn a() { sh(\"rm \\\"$f\\\"\"); }",
        "fn a() { sh(\"cd x; A=1 /bin/mv a b\"); }",
        "fn a() { sh(\"git -C x clean -ffdx\"); }",
        "fn a() { sh(\"git branch -D x\"); }",
        "fn a() { sh(\"find . -name x -delete\"); }",
        "fn a() { sh(\"ls | xargs rm -f\"); }",
    ] {
        assert_eq!(n(src), 1, "見つけていない: {src}");
    }
    // 見つけない
    for src in [
        "#[cfg(test)]\nmod tests { fn a() { fs::remove_file(p); { fs::rename(a, b) } } }",
        "#[cfg(test)]\n#[allow(unused)]\nfn a(x: [u8; 2]) { fs::remove_file(p) }",
        "// fs::remove_file(p)\n/* fs::rename */",
        "#[serde(rename = \"x\")] struct S;",
        "const X: &str = \"remove_file は使わない\";",
        "fn a() { store.remove(x); my_rename(); }",
        "#[cfg(test)]\nfn a<A, B>(p: &P) -> Result<(), String> { fs::remove_file(p) }",
        "#[cfg(test)]\npub(crate) unsafe fn a() -> HashMap<K, V> { fs::remove_file(p) }",
        "#[cfg(test)]\nimpl X for Y<A, B> { fn a() { fs::remove_file(p) } }",
        "const X: &str = \"xterm -e; confirm - y/n; git status; find . -name rm.rs\";",
    ] {
        assert_eq!(n(src), 0, "間違えて見つけた: {src}");
    }

    // 別のファイルに分けた、試験だけのモジュール
    let only = |src: &str| test_only(Path::new("/c/src/screen.rs"), src);
    assert_eq!(
        only("#[cfg(test)]\npub(crate) mod swift;\nmod real;"),
        [Path::new("/c/src/screen/swift.rs"), Path::new("/c/src/screen/swift")]
    );
    assert_eq!(test_only(Path::new("/c/src/lib.rs"), "#[cfg(test)] mod t;")[0], Path::new("/c/src/t.rs"));
    assert!(only("#[cfg(test)] mod tests { mod x; }").is_empty());
}
