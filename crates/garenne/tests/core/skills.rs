//! 場面ごとの手順(skill)が、役に合うものだけ渡り、書いてあるコマンドとツールが実在するか

use crate::harness::*;
use garenne::skills::{Skill, read};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// 役と、読み込まれる skill の名前。足すときは、ここにも足す
const TABLE: [(&str, &[&str]); 4] = [
    ("desk", &["ask-permission", "hand-out-work", "queue-heavy-work"]),
    ("lead", &["ask-human-to-choose", "fix-review-findings", "queue-heavy-work"]),
    ("implement", &["queue-heavy-work"]),
    ("review", &["queue-heavy-work"]),
];

fn mods() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods")
}

fn sorted(all: &[Skill]) -> Vec<&str> {
    let mut v: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
    v.sort_unstable();
    v
}

/// リポジトリにある skill の全部
fn all() -> Vec<Skill> {
    let dirs = std::fs::read_dir(mods()).unwrap().map(|e| e.unwrap().path());
    dirs.flat_map(|d| read(&d)).collect()
}

/// 立てたセッションの引数で渡った skill
fn given(argv: &[String]) -> Vec<Skill> {
    let dirs = argv.windows(2).filter(|w| w[0] == "--plugin-dir").map(|w| Path::new(&w[1]));
    dirs.flat_map(read).collect()
}

fn start(l: &Launcher, agent: &str, role: &str) -> (String, Vec<String>) {
    let id = ok(&l.cli(&["start", agent, "--role", role, "hi"])).trim().to_string();
    let argv = l.out_of(agent, &id);
    (id, argv)
}

#[test]
fn each_role_loads_exactly_its_own_skills() {
    let l = Launcher::new();
    for (role, want) in TABLE {
        assert_eq!(sorted(&given(&start(&l, "claude", role).1)), want, "{role}");
    }
    assert!(given(&start(&l, "claude", "none").1).is_empty());
    // Codex には、hook で同じものを渡す
    for (role, want) in TABLE.iter().filter(|(r, _)| *r != "review") {
        let (id, argv) = start(&l, "codex", role);
        assert!(argv.contains(&format!("ENV GARENNE_SKILL_ROLE={role}")), "{argv:?}");
        // 立てたときの印が無くても(続きから始めたときなど)、本体の知っている役で渡す
        let mark = if *role == "lead" { "" } else { *role };
        let mut c = garenne();
        c.args(["codex", "session-start"])
            .env("GARENNE_CORE_SOCK", l.core.sock())
            .env("GARENNE_DATA_DIR", l.core.data())
            .env("GARENNE_SESSION_ID", &id)
            .env("GARENNE_SKILL_ROLE", mark)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut c = c.spawn().unwrap();
        std::io::Write::write_all(&mut c.stdin.take().unwrap(), br#"{"session_id":"t-1","source":"startup"}"#).unwrap();
        let out = ok(&c.wait_with_output().unwrap());
        let got: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("- ")?.split(':').next()).collect();
        assert_eq!(got.iter().collect::<BTreeSet<_>>(), want.iter().collect(), "{role}: {out}");
        let files = out.lines().filter_map(|l| l.split_once("(ファイル:")?.1.strip_suffix(')'));
        assert_eq!(files.filter(|f| Path::new(f).is_file()).count(), want.len(), "{out}");
    }
}

/// サーバーにつながらず、立てることもできなくても、立てたときの印のロールの手順は渡す
#[test]
fn codex_gets_its_skills_even_without_the_server() {
    let l = Launcher::new();
    // フォルダでないものの下なので、ソケットを作れない
    let file = l.core.dir.join("not-a-folder");
    std::fs::write(&file, "").unwrap();
    let mut c = garenne();
    c.args(["codex", "session-start"])
        .env("GARENNE_CORE_SOCK", file.join("core.sock"))
        .env("GARENNE_DATA_DIR", file.join("data"))
        .env("GARENNE_SESSION_ID", "codex-aaaaaa")
        .env("GARENNE_SKILL_ROLE", "lead")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut c = c.spawn().unwrap();
    std::io::Write::write_all(&mut c.stdin.take().unwrap(), br#"{"session_id":"t-1","source":"startup"}"#).unwrap();
    let o = c.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    // 会話は止めずに、届け出られなかったことを標準エラー出力に書く
    assert!(out.contains("ask-human-to-choose") && o.status.success() && !o.stderr.is_empty(), "{o:?}");
}

#[test]
fn the_first_five_skills_exist_for_their_roles() {
    let of = |set: &str| read(&mods().join(format!("garenne-{set}")));
    assert_eq!(sorted(&of("desk")), ["ask-permission", "hand-out-work"]);
    assert_eq!(sorted(&of("lead")), ["ask-human-to-choose", "fix-review-findings"]);
    assert_eq!(sorted(&of("all")), ["queue-heavy-work"]);
    for s in all() {
        assert_eq!(s.path.parent().unwrap().file_name().unwrap().to_str(), Some(&s.name[..]));
        assert!(!s.description.is_empty() && s.body.contains("## 終わりの形"), "{}", s.name);
    }
    // 読めない SKILL.md を、無いものとして見落とさない
    let mut n = 0;
    for d in std::fs::read_dir(mods()).unwrap().map(|e| e.unwrap().path().join("skills")).filter(|d| d.is_dir()) {
        n += std::fs::read_dir(d).unwrap().count();
    }
    assert_eq!(n, all().len());
}

/// `garenne <words>` の使い方。無いコマンドなら `None`
fn help(words: &[&str]) -> Option<String> {
    let o = garenne().args(words).arg("--help").output().unwrap();
    o.status.success().then(|| String::from_utf8(o.stdout).unwrap())
}

/// 使い方に並ぶ、下のコマンド
fn below(help: &str) -> BTreeSet<&str> {
    let list = help.split_once("\nCommands:\n").map_or("", |(_, l)| l);
    list.lines().take_while(|l| !l.is_empty()).filter_map(|l| l.split_whitespace().next()).collect()
}

/// 本文の `garenne …` とツールの名前のうち、実在しないもの
fn missing(text: &str) -> Vec<String> {
    let tools: serde_json::Value = serde_json::from_str(include_str!("../../../../schema/mcp.json")).unwrap();
    let tools_all = tools.as_array().unwrap().clone();
    let tools = tools.as_array().unwrap();
    // ツールの名前と、渡す欄の名前
    let fields = tools.iter().filter_map(|t| t["inputSchema"]["properties"].as_object()).flat_map(|p| p.keys());
    let tools: BTreeSet<&str> =
        tools.iter().filter_map(|t| t["name"].as_str()).chain(fields.map(|k| k.as_str())).collect();
    let mut bad = Vec::new();
    // 「- `欄`:」の形で並べたものは、入れ子も含めて、ツールに渡す欄の名前か
    fn names(v: &serde_json::Value, out: &mut BTreeSet<String>) {
        if let Some(p) = v["properties"].as_object() {
            out.extend(p.keys().cloned());
        }
        match v {
            serde_json::Value::Object(m) => m.values().for_each(|v| names(v, out)),
            serde_json::Value::Array(a) => a.iter().for_each(|v| names(v, out)),
            _ => {}
        }
    }
    let mut known = BTreeSet::new();
    tools_all.iter().for_each(|t| names(&t["inputSchema"], &mut known));
    let listed = text.lines().filter_map(|l| l.trim_start().strip_prefix("- `")?.split_once("`:")).map(|(n, _)| n);
    let word = |n: &&str| n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    bad.extend(listed.filter(word).filter(|n| !known.contains(*n)).map(str::to_string));
    // 単独で書いた `--…` は、同じ本文に出てくるコマンドのどれかにあるか
    let (mut alone, mut usages) = (Vec::new(), Vec::new());
    let mut fenced = false;
    let mut code: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            code.push(line);
        } else {
            code.extend(line.split('`').skip(1).step_by(2));
        }
    }
    let has =
        |usage: &str, flag: &str| usage.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').any(|u| u == flag);
    for c in code {
        alone.extend(c.split_whitespace().next().filter(|w| w.starts_with("--")));
        let snake = |w: &&str| w.contains('_') && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        bad.extend(c.split_whitespace().filter(snake).filter(|w| !tools.contains(w)).map(str::to_string));
        let Some((_, rest)) = c.split_once("garenne ").filter(|(b, _)| b.is_empty() || b.ends_with(' ')) else {
            continue;
        };
        let (mut path, mut usage) = (Vec::new(), help(&[]).unwrap());
        let mut deeper = true;
        for w in rest.split_whitespace().take_while(|w| *w != "--") {
            if let Some(flag) = w.strip_prefix("--") {
                deeper = false;
                let flag = format!("--{}", flag.split('=').next().unwrap());
                if !has(&usage, &flag) {
                    bad.push(format!("garenne {} {flag}", path.join(" ")));
                }
            } else if deeper && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') && !below(&usage).is_empty() {
                path.push(w);
                match help(&path).filter(|_| below(&usage).contains(w)) {
                    Some(h) => usage = h,
                    None => {
                        bad.push(format!("garenne {}", path.join(" ")));
                        break;
                    }
                }
            } else {
                deeper = false;
            }
        }
        usages.push(usage);
    }
    bad.extend(alone.into_iter().filter(|f| !usages.iter().any(|u| has(u, f))).map(str::to_string));
    bad
}

#[test]
fn every_command_and_tool_named_in_a_skill_exists() {
    for s in all() {
        assert_eq!(missing(&s.body), Vec::<String>::new(), "{}", s.name);
    }
    // 役の説明に書いたものも
    for d in garenne::duties::LEAD.iter().chain(&garenne::duties::DESK).chain(&garenne::duties::OTHERS) {
        assert_eq!(missing(d.short), Vec::<String>::new());
    }
}

#[test]
fn a_skill_naming_a_missing_command_fails_the_check() {
    for (text, want) in [
        ("`garenne no-such` を使う", "garenne no-such"),
        ("`garenne ticket no-such <ID>`", "garenne ticket no-such"),
        ("`garenne ask permit --no-such <ID>`", "garenne ask permit --no-such"),
        ("`garenne ask <文> --no-such`", "garenne ask --no-such"),
        ("```sh\ngarenne queue run --no-such -- x\n```", "garenne queue run --no-such"),
        ("`ask_nobody` を呼ぶ", "ask_nobody"),
        ("`if_maybe` に書く", "if_maybe"),
        ("   - `effects`:選ぶと起きること", "effects"),
        ("`garenne queue run -- x` に `--priorty trial` を付ける", "--priorty"),
    ] {
        assert_eq!(missing(text), [want], "{text}");
    }
    assert!(missing("- `effect`:選ぶと起きること").is_empty());
    for text in [
        "`garenne queue run -- cargo --no-such`",
        "`ask_human` を呼ぶ",
        "garenne no-such(コードでない)",
        "`garenne queue`",
    ] {
        assert!(missing(text).is_empty(), "{text}: {:?}", missing(text));
    }
}

#[test]
fn skill_names_and_descriptions_fit_in_3000_characters_per_role() {
    let by: BTreeMap<String, Skill> = all().into_iter().map(|s| (s.name.clone(), s)).collect();
    for (role, names) in TABLE {
        let n: usize = names.iter().map(|n| n.chars().count() + by[*n].description.chars().count()).sum();
        assert!(n <= 3000, "{role}: {n}");
    }
}

#[test]
fn each_skill_body_fits_in_4000_characters() {
    for s in all() {
        assert!(s.body.chars().count() <= 4000, "{}: {}", s.name, s.body.chars().count());
    }
}

/// 40 字以上の文(空白と、行のはじめの記号は見ない)
fn sentences(text: &str) -> BTreeSet<String> {
    let one = |s: &str| s.trim_start_matches(['-', '|', ' ']).split_whitespace().collect::<String>();
    text.split(['。', '\n']).map(one).filter(|s| s.chars().count() >= 40).collect()
}

#[test]
fn role_text_and_skills_do_not_repeat_a_sentence() {
    let l = Launcher::new();
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let (_, desk) = start(&l, "claude", "desk");
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "図"])).trim().to_string();
    let lead = l.out_of("claude", task_json(&l, &task)["lead"].as_str().unwrap());
    let duties = garenne::duties::LEAD.iter().chain(&garenne::duties::DESK).chain(&garenne::duties::OTHERS);
    let mut told = sentences(&format!("{}\n{}", desk.join("\n"), lead.join("\n")));
    assert!(told.iter().any(|s| s.contains("garennereview")), "{told:?}");
    told.extend(duties.flat_map(|d| sentences(d.short)));
    let mut seen = BTreeSet::new();
    for s in all() {
        for t in sentences(&s.body).into_iter().chain(sentences(&s.description)) {
            assert!(!told.contains(&t), "{} と役の説明:{t}", s.name);
            assert!(seen.insert(t.clone()), "{} とほかの skill:{t}", s.name);
        }
    }
}
