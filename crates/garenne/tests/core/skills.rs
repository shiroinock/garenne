//! 場面ごとの手順(skill)が、入れたときだけ、ロールに合うものだけ渡り、書いてあるコマンドとツールが実在するか

use crate::harness::*;
use crate::tickets::refused;
use garenne::session::Role;
use garenne::skills::{self, Skill, load};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const ROLES: [Role; 4] = [Role::Desk, Role::Lead, Role::Implement, Role::Review];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods/skills")
}

/// リポジトリにある skill の全部
fn all() -> Vec<Skill> {
    load(&source()).unwrap()
}

/// `roles` に、そのロールを書いた skill の名前
fn written_for(role: Role) -> Vec<String> {
    all().into_iter().filter(|s| s.roles.contains(&role)).map(|s| s.name).collect()
}

/// 引数で渡った plugin のうち、手順のもの
fn handed(argv: &[String]) -> Vec<PathBuf> {
    let dirs = argv.windows(2).filter(|w| w[0] == "--plugin-dir").map(|w| PathBuf::from(&w[1]));
    dirs.filter(|d| d.join("skills").is_dir()).collect()
}

/// 引数で渡った skill の名前
fn given(argv: &[String]) -> Vec<String> {
    handed(argv).iter().flat_map(|d| load(&d.join("skills")).unwrap()).map(|s| s.name).collect()
}

/// 人が入れる
fn install(l: &Launcher) {
    assert!(ok(&l.cli(&["skill", "install"])).contains("入れた"));
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("garenne-skills-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `dir` に、`roles` の行を持つ skill を1つ書く
fn write(dir: &Path, name: &str, roles: &str) {
    std::fs::create_dir_all(dir.join(name)).unwrap();
    let text = format!("---\nname: {name}\ndescription: d\ntitle: t\nabout: a\n{roles}---\n本文\n");
    std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
}

/// フォルダの中の、ファイルと中身
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if e.is_dir() { dirs.push(e) } else { out.push((e.clone(), std::fs::read(&e).unwrap())) }
        }
    }
    out.sort();
    out
}

fn start(l: &Launcher, agent: &str, role: &str) -> (String, Vec<String>) {
    let id = ok(&l.cli(&["start", agent, "--role", role, "hi"])).trim().to_string();
    let argv = l.out_of(agent, &id);
    (id, argv)
}

#[test]
fn no_skill_is_handed_out_without_an_install_record() {
    let l = Launcher::new();
    for role in ROLES {
        assert!(handed(&start(&l, "claude", role.name()).1).is_empty(), "{role:?}");
    }
    assert!(ok(&l.cli(&["skill"])).contains("まだ入っていない"));
    // 入れたあとで外しても、渡らなくなる
    install(&l);
    assert!(!handed(&start(&l, "claude", "lead").1).is_empty());
    ok(&l.cli(&["skill", "remove"]));
    assert!(handed(&start(&l, "claude", "lead").1).is_empty());
}

#[test]
fn a_skill_goes_only_to_the_roles_its_frontmatter_names() {
    let l = Launcher::new();
    install(&l);
    for role in ROLES {
        let argv = start(&l, "claude", role.name()).1;
        assert_eq!(given(&argv), written_for(role), "{role:?}");
        assert!(!given(&argv).is_empty() && handed(&argv).len() == 1);
    }
    assert!(handed(&start(&l, "claude", "none").1).is_empty());
    // Codex には、まだ渡さない
    let argv = start(&l, "codex", "lead").1;
    let names = written_for(Role::Lead);
    assert!(argv.iter().all(|a| names.iter().all(|n| !a.contains(n.as_str()))), "{argv:?}");
    // 元の `roles` を書き換えて作ると、渡り先が変わる
    let d = temp("roles");
    let (from, to) = (d.join("from"), |n: u32| d.join(format!("to{n}")));
    let has = |n: u32, role: &str| to(n).join(format!("claude/{role}/skills/one/SKILL.md")).is_file();
    write(&from, "one", "roles: [lead]\n");
    let first = skills::build(&from, &to(1)).unwrap();
    assert!(has(1, "lead") && !to(1).join("claude/desk").exists());
    write(&from, "one", "roles: [desk, review]\n");
    let second = skills::build(&from, &to(2)).unwrap();
    assert!(has(2, "desk") && has(2, "review") && !has(2, "lead") && !has(2, "implement"));
    assert_ne!(first.version, second.version);
    write(&from, "one", "roles: [all]\n");
    skills::build(&from, &to(3)).unwrap();
    assert!(ROLES.iter().all(|r| has(3, r.name())));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_skill_with_no_roles_or_an_unknown_role_fails() {
    let d = temp("bad");
    for (n, roles) in
        ["", "roles:\n", "roles: []\n", "roles: [leader]\n", "roles: [lead, x]\n", "roles: lead\n"].iter().enumerate()
    {
        let from = d.join(format!("from{n}"));
        write(&from, "good", "roles: [lead]\n");
        assert!(load(&from).is_ok());
        write(&from, "bad", roles);
        // ビルドが呼ぶコマンドも、失敗で終わる
        let to = d.join(format!("to{n}"));
        let o = garenne().args(["skill", "build"]).args([&from, &to]).output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && said.contains("bad/SKILL.md") && !to.exists(), "{roles:?}: {said}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

/// 入れたあとで、アプリの中の skill が変わっても、もう一度入れるまで、前のものを渡す
#[test]
fn the_recorded_version_is_handed_out_until_the_record_changes() {
    let l = Launcher::new();
    install(&l);
    let argv = start(&l, "claude", "lead").1;
    let bundled = handed(&argv);
    // アプリの中のものが違うことを、記録のほうを別のバージョンにして作る
    let d = temp("version");
    write(&d.join("from"), "older", "roles: [lead]\n");
    // 一時フォルダとデータの置き場は、別のファイルシステムのことがあるので、はじめから置く先に作る
    let older = "abc0";
    let version = skills::build(&d.join("from"), &l.core.data().join("presets").join(older)).unwrap().version;
    let record = l.core.data().join("skills.json");
    let mut r: serde_json::Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    r["version"] = version.into();
    r["dir"] = older.into();
    std::fs::write(&record, r.to_string()).unwrap();
    for _ in 0..2 {
        assert_eq!(given(&start(&l, "claude", "lead").1), ["older"]);
    }
    assert!(ok(&l.cli(&["skill"])).contains("更新がある"));
    install(&l);
    assert_eq!(handed(&start(&l, "claude", "lead").1), bundled);
    assert!(ok(&l.cli(&["skill"])).contains("最新"));
    // 前のものは、動いているセッションが読むので残す
    assert!(l.core.data().join("presets").join(older).join("claude/lead/skills/older/SKILL.md").is_file());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_missing_recorded_version_is_told_not_replaced() {
    let l = Launcher::new();
    install(&l);
    std::fs::remove_dir_all(l.core.data().join("presets")).unwrap();
    let o = l.cli(&["start", "claude", "--role", "lead", "hi"]);
    let said = String::from_utf8_lossy(&o.stderr).to_string();
    // セッションは始まり、渡せなかったことが、始めた人に分かる
    let id = ok(&o).trim().to_string();
    assert!(said.contains("skill を渡さずに始めた") && said.contains("garenne skill install"), "{said}");
    assert!(handed(&l.out_of("claude", &id)).is_empty());
    assert!(ok(&l.cli(&["skill"])).contains("渡せない"));
    // 手順が1つ欠けただけでも、欠けたまま渡さず、一覧でも分かる。入れ直すと、直る
    install(&l);
    let whole = handed(&start(&l, "claude", "lead").1);
    let one = whole[0].join("skills").join(&written_for(Role::Lead)[0]).join("SKILL.md");
    std::fs::remove_file(&one).unwrap();
    let o = l.cli(&["start", "claude", "--role", "lead", "hi"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("入れたときと違う"), "{o:?}");
    assert!(ok(&l.cli(&["skill"])).contains("渡せない"));
    install(&l);
    assert_eq!(given(&start(&l, "claude", "lead").1), written_for(Role::Lead));
    // 壊れたほうは、動いているセッションが読んでいるかもしれないので、触らない
    assert!(whole[0].is_dir() && !one.exists());
    // 途中まで書かれたものも渡さない。あとから増えただけのものは、気にしない
    let now = handed(&start(&l, "claude", "lead").1).remove(0);
    std::fs::write(now.join(".DS_Store"), "x").unwrap();
    assert!(ok(&l.cli(&["skill"])).contains("最新"));
    std::fs::write(now.join(".claude-plugin/plugin.json"), "{\"name\"").unwrap();
    assert!(ok(&l.cli(&["skill"])).contains("渡せない"));
    install(&l);
    // ほかのロールの手順が混ざっても、渡さない
    let now = handed(&start(&l, "claude", "lead").1).remove(0);
    write(&now.join("skills"), "mixed", "roles: [desk]\n");
    assert!(ok(&l.cli(&["skill"])).contains("渡せない"));
    assert!(handed(&start(&l, "claude", "lead").1).is_empty());
    // 壊れた記録も、入れていないことにしない
    std::fs::write(l.core.data().join("skills.json"), r#"{"v":1,"version":"x","dir":"../../x","at_ms":1}"#).unwrap();
    let o = l.cli(&["start", "claude", "--role", "lead", "hi"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("skill を渡さずに始めた"), "{o:?}");
    install(&l);
    assert!(!handed(&start(&l, "claude", "lead").1).is_empty());
}

#[test]
fn installing_never_writes_to_the_users_claude_or_codex_folders() {
    let home = temp("home");
    for d in [".claude/skills/mine", ".codex", ".agents/skills"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(home.join(".claude/settings.json"), "{}").unwrap();
    std::fs::write(home.join(".codex/config.toml"), "model = \"x\"\n").unwrap();
    let (before, data) = (tree(&home), temp("data"));
    let run = |act: &str, session: Option<&str>| {
        let mut c = garenne();
        c.args(["skill", act]).env("HOME", &home).env("GARENNE_DATA_DIR", &data);
        c.envs(session.map(|s| ("GARENNE_SESSION_ID", s))).output().unwrap()
    };
    // 入れる・もう一度入れる(更新)・外す
    for act in ["install", "install", "remove"] {
        ok(&run(act, None));
        assert_eq!(tree(&home), before, "{act}");
    }
    // 決めるのは人だけ
    for act in ["install", "remove"] {
        refused(run(act, Some("claude-aaaaaa")), "人だけ");
    }
    assert!(!data.join("skills.json").exists());
    [home, data].iter().for_each(|d| std::fs::remove_dir_all(d).unwrap());
}

#[test]
fn every_skill_says_how_it_ends() {
    for s in all() {
        assert!(s.body.contains("## 終わりの形"), "{}", s.name);
    }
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
    for role in ROLES {
        let mine = all().into_iter().filter(|s| s.roles.contains(&role));
        let n: usize = mine.map(|s| s.name.chars().count() + s.description.chars().count()).sum();
        assert!(n <= 3000, "{role:?}: {n}");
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

/// 画面に、何がどこに入っているかと、することの有無(未インストール・更新あり・渡せない)が届き、画面から入れて外せる
#[test]
fn the_screen_is_told_what_is_installed_and_what_to_do() {
    let l = Launcher::new();
    let mut s = Screen::subscribed(&l.core.dir);
    let mut ask = |op: &str| {
        let r = s.ask(serde_json::json!({ "op": op }));
        assert_eq!(r["ok"], true, "{r}");
        r["skills"].clone()
    };
    let v = ask("skills");
    assert_eq!((v["state"].as_str(), v["path"].as_str()), (Some("absent"), None));
    assert_eq!(v["skills"].as_array().unwrap().len(), all().len());
    // ロールごとに並び、全部のロールのものは最後
    let roles: Vec<&str> = v["skills"].as_array().unwrap().iter().map(|s| s["roles"].as_str().unwrap()).collect();
    let mut once = roles.clone();
    once.dedup();
    assert!(once == ["メインエージェント", "タスクリード", "全部のロール"], "{roles:?}");
    // いつも入っているものは、どれも場所がある
    let always = v["always"].as_array().unwrap();
    assert!(always.len() == 3 && always.iter().all(|p| p["path"].as_str().unwrap().starts_with('/')), "{v}");
    let v = ask("skills_install");
    assert_eq!((v["state"].as_str(), &v["version"]), (Some("latest"), &v["bundled"]));
    assert!(v["installed_ms"].as_u64().unwrap() > 0);
    assert!(!handed(&start(&l, "claude", "lead").1).is_empty());
    // 入っているものと、アプリにあるものが違えば、更新がある
    let list = Path::new(v["path"].as_str().unwrap()).join("preset.json");
    let text = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, text.replace(v["version"].as_str().unwrap(), "000000000000")).unwrap();
    let old = ask("skills");
    assert_eq!((old["state"].as_str(), old["version"].as_str()), (Some("outdated"), Some("000000000000")), "{old}");
    assert_eq!((&old["bundled"], &old["path"]), (&v["bundled"], &v["path"]));
    let v = ask("skills_install");
    assert_eq!((v["state"].as_str(), &v["version"]), (Some("latest"), &v["bundled"]));
    std::fs::remove_dir_all(v["path"].as_str().unwrap()).unwrap();
    let v = ask("skills");
    assert!(v["state"] == "broken" && v["trouble"].as_str().unwrap().contains("無い"), "{v}");
    assert_eq!(ask("skills_install")["state"], "latest");
    assert_eq!(ask("skills_remove")["state"], "absent");
    assert!(handed(&start(&l, "claude", "lead").1).is_empty());
}
