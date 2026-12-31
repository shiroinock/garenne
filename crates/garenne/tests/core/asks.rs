//! エージェントが人に聞く(`garenne ask`)

use crate::harness::*;
use std::time::{Duration, Instant};

/// 長い文を受ける引数は、どれも `-` なら標準入力から読む
#[test]
fn a_dash_reads_the_text_from_standard_input() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude"])).trim().to_string();
    let run_as = |who: Option<&str>, args: &[&str], input: &str| {
        let file = l.core.dir.join("input");
        std::fs::write(&file, input).unwrap();
        l.cli_from(who, args, std::fs::File::open(file).unwrap())
    };
    let run = |args: &[&str], input: &str| run_as(None, args, input);
    let err = |o: std::process::Output| {
        assert!(!o.status.success(), "通った: {o:?}");
        String::from_utf8_lossy(&o.stderr).to_string()
    };
    ok(&run(&["notify", "--to", &me, "-"], "報告\n二行目\n"));
    ok(&run(&["notify", "--to", &me], "引数なし"));
    let v: serde_json::Value =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--json", "--session", &me]))).unwrap();
    assert_eq!((&v[0]["body"], &v[1]["body"]), (&"報告\n二行目\n".into(), &"引数なし".into()));
    assert!(err(run(&["notify", "--to", &me, "-"], " \n")).contains("本文が空"));
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let id = ok(&run(&["ticket", "add", "題", "--cwd", repo.to_str().unwrap(), "--body", "-"], "説明の文"));
    assert!(ok(&l.cli(&["ticket", "show", id.trim()])).contains("説明の文"));
    let edit = ["ticket", "edit", id.trim(), "--body", "-"];
    assert!(err(run(&edit, "")).contains("説明が空"));
    let task = ok(&run(&["task", "new", "題", "--cwd", repo.to_str().unwrap(), "--body", "-"], "タスクの説明"));
    let task = task.trim();
    assert_eq!(task_json(&l, task)["body"], "タスクの説明");
    let lead = task_json(&l, task)["lead"].as_str().unwrap().to_string();
    let o = run(&["task", "new", "題", "--cwd", repo.to_str().unwrap(), "--body", "-", "--attach"], "x");
    assert!(err(o).contains("一緒に使えない"));
    ok(&run_as(Some(&lead), &["decision", "add", "決めた", "--task", task, "--body", "-"], "わけの文"));
    ok(&l.cli(&["task", "hold", "add", "確認", "--task", task]));
    ok(&run(&["task", "hold", "done", "1", "--task", task, "--note", "-"], "見た"));
    let t = task_json(&l, task);
    assert_eq!(
        (&t["decisions"][0]["body"], &t["holds"][0]["done"]["note"]),
        (&"わけの文".into(), &"見た".into()),
        "{t}"
    );
}

#[test]
fn an_agent_asks_a_human_and_gets_the_answer() {
    let mut l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let err = |o: std::process::Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    let ask = [
        "ask",
        "色はどちらにするか",
        "--option",
        "赤",
        "赤になる",
        "--option",
        "青",
        "青になる",
        "--background",
        "青がよいと思う",
    ];
    let ask = [&ask[..], &["--detail", "印刷で試した"]].concat();
    // 答えを知らせる先が分からないものは聞けない
    assert!(err(l.cli(&ask)).contains("セッションから"));
    assert!(err(l.cli_as(Some("claude-zzzzzz"), &ask)).contains("動いているセッションでない"));
    assert!(err(l.cli_as(Some(&me), &["ask", "色は", "--option", "赤", "赤になる"])).contains("2〜8 個"));

    // 画面に出て、選んで答えると、聞いたセッションに届く
    let mut s = Screen::subscribed(&l.core.dir);
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    let asks = s.asks_until("質問", |a| a.len() == 1);
    assert_eq!(
        (&asks[0]["id"], &asks[0]["from"], &asks[0]["human"]),
        (&id.as_str().into(), &me.as_str().into(), &true.into())
    );
    // くわしいことは、背景と分けて渡す
    assert_eq!((&asks[0]["brief"], &asks[0]["detail"]), (&"青がよいと思う".into(), &"印刷で試した".into()));
    assert_eq!(asks[0]["choices"][0]["effect"], "赤になる");
    // 前の版の画面のために、本文には全部を入れておく
    let full = "青がよいと思う\n\n効果:\n- 赤:赤になる\n- 青:青になる\n\nくわしく:\n印刷で試した";
    assert_eq!(asks[0]["background"], full);
    assert!(ok(&l.cli(&["asks"])).contains("くわしく:\n    印刷で試した"));
    assert!(asks[0]["task"].is_null() && asks[0]["choices"].as_array().unwrap().len() == 3, "{asks:?}");
    // 本体が落ちても、聞いたことは残る
    l.crash_and_restart();
    let mut s = Screen::subscribed(&l.core.dir);
    s.asks_until("落ちたあとの質問", |a| a.len() == 1);
    let r = s.ask(serde_json::json!({"op": "answer", "ask": id, "choice": "2", "note": "濃いめで"}));
    assert_eq!(r["ok"], true, "{r}");
    s.asks_until("答えた", |a| a.is_empty());
    // 画面での答えには、質問の ID の印が付く
    let peek = |l: &Launcher, who: &str| {
        let s = ok(&l.cli(&["inbox", "--peek", "--json", "--session", who]));
        serde_json::from_str::<serde_json::Value>(&s).unwrap()
    };
    assert_eq!(peek(&l, &me)[0]["answer"], id.as_str());
    // 知らせたことを書く前に本体が落ちたのと同じ形(記録から消す)にしても、同じ答えを重ねて置かない
    let log = l.core.data().join("questions.jsonl");
    let lines = std::fs::read_to_string(&log).unwrap();
    let kept: Vec<&str> = lines.lines().filter(|l| !l.contains("told")).collect();
    assert!(kept.len() < lines.lines().count(), "{lines}");
    std::fs::write(&log, kept.join("\n") + "\n").unwrap();
    l.crash_and_restart();
    let mut s = Screen::subscribed(&l.core.dir);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(peek(&l, &me).as_array().unwrap().len(), 1);
    let got = ok(&l.cli_as(Some(&me), &["inbox"]));
    assert!(got.contains("答え:青") && got.contains("人のひとこと:濃いめで") && got.contains(&id), "{got}");
    assert_eq!(s.ask(serde_json::json!({"op": "answer", "ask": id, "choice": "1"}))["ok"], false);

    // 口で答えたことは、人の言葉を添えて記録する。関係の無いセッションは伝えられない
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    assert!(ok(&l.cli(&["asks"])).contains(&format!("({me} から)")));
    let said = ["answer", &id, "other", "緑", "--human", "緑にして"];
    assert!(err(l.cli_as(Some(&me), &said[..4])).contains("人が決める"));
    assert!(err(l.cli_as(Some(&other), &said)).contains("聞いたセッションだけ"));
    ok(&l.cli(&["role", &other, "desk"]));
    ok(&l.cli_as(Some(&other), &said));
    // ほかのセッションが伝えた答えと、ID の無い呼び手の知らせには、印が付かない
    ok(&l.cli(&["notify", "--to", &me, "人のふり"]));
    let v = peek(&l, &me);
    assert!(
        v[0]["from"] == "human" && v[0]["answer"].is_null() && v[1]["from"] == "human" && v[1]["answer"].is_null(),
        "{v}"
    );
    let got = ok(&l.cli_as(Some(&me), &["inbox"]));
    assert!(got.contains("(文で答える):緑") && got.contains(&format!("人の言葉({other} が伝えた):緑にして")), "{got}");

    // 聞いた本人が記録したら、自分には知らせない。取り下げられるのは聞いた本人だけで、終わったセッションのものは出ない
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    ok(&l.cli_as(Some(&me), &["answer", &id, "1", "--human", "赤"]));
    assert!(ok(&l.cli_as(Some(&me), &["inbox"])).contains("済んでいない知らせは無い"));
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    assert!(err(l.cli_as(Some(&other), &["ask", "--withdraw", &id])).contains("聞いたセッションだけ"));
    ok(&l.cli_as(Some(&me), &["ask", "--withdraw", &id]));
    assert!(!ok(&l.cli(&["asks"])).contains(&id));
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    assert!(ok(&l.cli(&["asks"])).contains(&id));
    ok(&l.cli(&["stop", &me]));
    assert!(!ok(&l.cli(&["asks"])).contains(&id));
}

#[test]
fn a_question_goes_away_with_its_agent_and_holds_back_the_cleanup() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let ask = ["ask", "続きも出すか", "--option", "出す", "出すになる", "--option", "出さない", "出さないになる"];
    let until = |what: &str, f: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !f() {
            assert!(Instant::now() < deadline, "{what}: {}", l.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    // 止められたのでなく、自分で終わったエージェントの質問も出なくなる
    let gone = ok(&l.cli(&["start", "claude", "--role", "none", "--", "exit-soon"])).trim().to_string();
    let id = ok(&l.cli_as(Some(&gone), &ask)).trim().to_string();
    until("終わったエージェントの質問が残る", &|| !ok(&l.cli(&["asks"])).contains(&id));
    let rec = l.sessions().into_iter().find(|s| s["id"] == gone.as_str()).unwrap();
    assert_eq!((&rec["state"], rec["stopped"] == true), (&"exited".into(), false));

    // 人の答えを待っているあいだは、終わったタスクも本体が片付けない
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "調べもの"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let asked = l.cli_as(Some(&lead), &ask);
    assert!(String::from_utf8_lossy(&asked.stderr).contains("ターンを終えてよい"), "{asked:?}");
    let id = ok(&asked).trim().to_string();
    ok(&l.cli_as(Some(&lead), &["task", "done", &task]));
    until("待っていることを知らせない", &|| {
        ok(&l.cli(&["inbox", "--peek", "--session", &desk])).contains("人の答えを待っている")
    });
    assert!(ok(&l.cli(&["asks"])).contains(&id));
    assert_eq!(task_json(&l, &task)["closed"], serde_json::Value::Null);

    // 窓口には、答えの届き方が違うことを伝える
    let o = l.cli_as(Some(&desk), &ask);
    assert!(String::from_utf8_lossy(&o.stderr).contains("Claude Code のメインエージェントには答えが届く"), "{o:?}");

    // 切り捨てた背景では聞かない(上限のすぐあとに改行があっても)
    let long = format!("{}\n大事な行", "a".repeat(256 * 1024));
    let args = ["ask", "色は", "--option", "赤", "赤になる", "--option", "青", "青になる", "--background", "-"];
    let o = cli_at(&l.core.dir, Some(&desk), &args, Some(&long));
    assert!(String::from_utf8_lossy(&o.stderr).contains("背景が長すぎる"), "{o:?}");

    // 持ち手が落ちて、つなげないソケットだけが残っても、質問は消え、タスクも片付く
    assert!(ok(&l.cli(&["asks"])).contains(&id));
    let pid_file = dir.join("pty.pid");
    let pid: i64 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    std::fs::remove_file(&pid_file).unwrap();
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    wait_dead(pid);
    assert!(dir.join("pty.sock").exists());
    until("持ち手ごと落ちたエージェントの質問が残る", &|| ok(&l.cli(&["asks"])).trim().is_empty());
    until("タスクが片付かない", &|| task_json(&l, &task)["closed"] == true);
}

#[test]
fn the_desk_hears_a_human_answer_to_someone_else_without_being_woken() {
    let l = Launcher::with_env(&[("GARENNE_REPORT_WAKE_MS", "50")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "色決め"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let ask = ["ask", "色はどちらにするか", "--option", "赤", "赤になる", "--option", "青", "青になる"];
    let peek = |who: &str| {
        let s = ok(&l.cli(&["inbox", "--peek", "--json", "--session", who]));
        serde_json::from_str::<Vec<serde_json::Value>>(&s).unwrap()
    };
    let mut s = Screen::subscribed(&l.core.dir);
    let mut on_screen = |id: &str| {
        let r = s.ask(serde_json::json!({"op": "answer", "ask": id, "choice": "2", "note": "濃いめで"}));
        assert_eq!(r["ok"], true, "{r}");
    };
    assert!(peek(&desk).is_empty());

    // リードの質問に画面で答えると、リードにはこれまでどおり、窓口には本体の知らせが1件だけ届く。起こす知らせは付かない
    let id = ok(&l.cli_as(Some(&lead), &ask)).trim().to_string();
    on_screen(&id);
    let got = peek(&lead);
    assert_eq!((got.len(), &got[0]["from"], &got[0]["answer"]), (1, &"human".into(), &id.as_str().into()));
    std::thread::sleep(Duration::from_millis(500));
    let got = peek(&desk);
    assert_eq!(got.len(), 1, "{got:?}");
    let n = &got[0];
    assert_eq!((&n["from"], &n["kind"]), (&"garenne:task".into(), &"info".into()));
    assert!(n["answer"].is_null() && n["wake"].is_null(), "{n}");
    let body = n["body"].as_str().unwrap();
    for want in
        ["「色決め」", "人が画面で答えた", &id, "色はどちらにするか", "2 番「青」", "ひとことも", "承認ではない"]
    {
        assert!(body.contains(want), "{want}: {body}");
    }
    assert!(!body.contains(&lead) && !body.contains("濃いめで") && n["echo"] == true, "{n}");
    ok(&l.cli_as(Some(&desk), &["inbox"]));

    // リードが人の言葉を記録したものも届く。文での答えも添える
    let id = ok(&l.cli_as(Some(&lead), &ask)).trim().to_string();
    ok(&l.cli_as(Some(&lead), &["answer", &id, "other", "緑", "--human", "緑にして"]));
    let got = ok(&l.cli_as(Some(&desk), &["inbox"]));
    assert!(got.contains("代わりに記録した") && got.contains("(緑)") && got.contains("緑にして"), "{got}");

    // 窓口が伝えた答えと、窓口が自分で聞いたことは、重ねて知らせない
    let id = ok(&l.cli_as(Some(&lead), &ask)).trim().to_string();
    ok(&l.cli_as(Some(&desk), &["answer", &id, "1", "--human", "赤"]));
    assert!(peek(&desk).is_empty());
    let id = ok(&l.cli_as(Some(&desk), &ask)).trim().to_string();
    on_screen(&id);
    let got = peek(&desk);
    assert_eq!((got.len(), &got[0]["answer"]), (1, &id.as_str().into()), "{got:?}");
}

/// 止まるものを書くと、背景の頭に出る。書かなければ、背景だけ
#[test]
fn a_question_says_what_it_holds_up() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let ask = |more: &[&str]| {
        let o = l.cli_as(
            Some(&id),
            &[
                &["ask", "並びは", "--option", "新しい順", "新しい順になる", "--option", "名前順", "名前順になる"][..],
                more,
            ]
            .concat(),
        );
        let q = ok(&o).trim().to_string();
        let all: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
        let q = all.as_array().unwrap().iter().find(|a| a["id"] == q.as_str()).unwrap().clone();
        (q["brief"].clone(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    let (brief, told) = ask(&["--blocks", "一覧の画面", "--background", "新しい順がよい"]);
    assert_eq!(brief, "止まるもの:一覧の画面(ほかは、答えを待たずに進める)\n\n新しい順がよい");
    assert!(told.contains("待たずに進める"), "{told}");
    assert_eq!(ask(&["--background", "新しい順がよい"]).0, "新しい順がよい");
    assert_eq!(ask(&[]).0, "");
    let o = l.cli_as(Some(&id), &["ask", "x", "--option", "a", "aになる", "--option", "b", "bになる", "--blocks", " "]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("止まるもの"), "{o:?}");
}

/// 質問には、リポジトリと、関係するチケットの題が付く。タスクがはじめに受けた仕事の題では代えない
#[test]
fn the_header_names_the_ticket_the_question_is_about() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let name = repo.file_name().unwrap().to_str().unwrap();
    let add = |t: &str| ok(&l.cli(&["ticket", "add", t, "--cwd", repo.to_str().unwrap()])).trim().to_string();
    let (first, second) = (add("はじめの仕事"), add("値段の並べ方"));
    let task = ok(&l.cli(&["ticket", "start", &first, "--why", "x"])).trim().to_string();
    ok(&l.cli(&["ticket", "give", &second, "--to", &task, "--why", "x"]));
    let show: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["task", "show", &task, "--json"]))).unwrap();
    let own = std::path::PathBuf::from(show["worktree"].as_str().unwrap());
    let id = show["lead"].as_str().unwrap().to_string();
    let ask = |cwd: &std::path::Path, more: &[&str]| {
        let base = ["ask", "並びは", "--option", "安い順", "安い順になる", "--option", "名前順", "名前順になる"];
        let q = ok(&l.cli_at(cwd, Some(&id), &[&base[..], more].concat(), &[])).trim().to_string();
        let all: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
        let q = all.as_array().unwrap().iter().find(|a| a["id"] == q.as_str()).unwrap().clone();
        (q["repo"].clone(), q["about"].clone())
    };
    assert_eq!(ask(&own, &["--ticket", &second]), (name.into(), "値段の並べ方".into()));
    // どのチケットか分からなければ、止まるもの。それも無ければ、リポジトリだけ
    assert_eq!(ask(&own, &["--blocks", "一覧の画面"]), (name.into(), "一覧の画面".into()));
    assert_eq!(ask(&own, &[]), (name.into(), serde_json::Value::Null));
}

/// 使わないと決めた言葉(docs/terms.toml)。このファイルも用語の検査を通るよう、文字の番号で書く
const COINED: &str = "\u{679d}";

#[test]
fn a_question_with_a_coined_term_is_not_sent() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let bad = format!("新しい{COINED}を切る");
    let refused = |args: &[&str], at: &str| {
        let o = l.cli_as(Some(&me), args);
        let e = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success() && o.stdout.is_empty(), "{o:?}");
        assert!(e.contains("質問を出していない") && e.contains(&format!("{at}の「{COINED}」→ ブランチ")), "{e}");
    };
    let ask = |q, c, b, s| {
        ["ask", q, "--option", "赤", "赤になる", "--option", c, "色が変わる", "--background", b, "--blocks", s]
    };
    refused(&ask(&bad, "青", "x", "x"), "質問");
    refused(&ask("色は", &bad, "x", "x"), "選択肢");
    refused(&ask("色は", "青", &bad, "x"), "背景");
    refused(&ask("色は", "青", "x", &bad), "止まるもの");
    let two = ["ask", "色は", "--option", "赤", "赤になる", "--option", "青"];
    refused(&[&two[..], &[bad.as_str()]].concat(), "効果");
    refused(&[&two[..], &["青になる", "--detail", &bad]].concat(), "くわしいこと");
    refused(&["task", "word", "t-aaaaaa/flow-1", &bad, "x"], "質問");
    refused(&["task", "word", "t-aaaaaa/flow-1", "x", &bad], "説明");
    // 許可を聞く質問の、どの項目でも
    let names = [
        "対象",
        "聞くこと",
        "「いいよ」のあとにすること",
        "「だめ」の効果",
        "「いいよ」の効果",
        "「いいよ」のとき困ること",
        "課題",
    ];
    for (n, name) in names.iter().enumerate() {
        let of = |i| if i == n { bad.as_str() } else { "x" };
        let head =
            ["ask", "permit", "--target", of(0), "--question", of(1), "--reason", "外への投稿", "--silence", "wait"];
        let tail = ["--if-yes", of(2), "--if-no", of(3), "--change", of(4), "--harm", of(5), "--problem", of(6)];
        refused(&[&head[..], &tail].concat(), name);
    }
    assert_eq!(ok(&l.cli(&["asks", "--json"])).trim(), "[]", "出ていないこと");
    // 直せば出る
    ok(&l.cli_as(Some(&me), &ask("新しいブランチを切るか", "青", "x", "x")));
}

#[test]
fn a_quoted_term_in_a_question_is_allowed() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let ask = |q: &str| {
        l.cli_as(Some(&me), &["ask", q, "--option", "直す", "新しい名前になる", "--option", "残す", "いまのまま"])
    };
    ok(&ask(&format!("画面の「{COINED}」を直すか")));
    ok(&ask(&format!("`{COINED}.md` の名前を替えるか")));
    // ふつうの言葉の中の、同じ文字も
    ok(&ask(&format!("{COINED}分かれを減らすか")));
    // 長い文は、「」で囲んでも引用とみなさない
    let long = ask(&format!("「新しい{COINED}を切ってから、古いほうを片付けて、それから次に進む」でよいか"));
    assert!(!long.status.success(), "{long:?}");
}
