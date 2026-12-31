//! ワークフロー

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

/// ワークフローの試験の場:実装のあとにコマンドを流す定義を置き、タスクを1つ立てる。タスクの ID・リード・worktree を返す
fn flow_task(l: &Launcher, script: &str) -> (String, String, PathBuf) {
    task_with(
        l,
        &format!(
            "id = \"test\"\nkind = \"script\"\nrun = [\"sh\", \"-c\", '{script}']\non_fail = \"impl\"\nmax_failures = 2\n"
        ),
    )
}

/// 実装のあとの段を指して、`flow_task` と同じ場を作る
fn task_with(l: &Launcher, step: &str) -> (String, String, PathBuf) {
    task_in(l, step, &[])
}

/// 同じく、環境 `env` を足してリードを立てる
fn task_in(l: &Launcher, step: &str, env: &[(&str, &str)]) -> (String, String, PathBuf) {
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    let head =
        "description = \"試し\"\n[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n";
    std::fs::write(dir.join("config/garenne/workflows/mini.toml"), format!("{head}[[step]]\n{step}")).unwrap();
    let repo = repo_with_origin(&dir);
    let id = ok(&l.cli_with(None, &["task", "new", "--cwd", repo.to_str().unwrap(), "流れ"], env)).trim().to_string();
    let t = task_json(l, &id);
    (id, t["lead"].as_str().unwrap().into(), t["worktree"].as_str().unwrap().into())
}

/// ワークフローが `want` の様子になるまで待つ
pub fn wait_flow(l: &Launcher, id: &str, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let f = task_json(l, id)["flow"].take();
        if want(&f) {
            return f;
        }
        assert!(Instant::now() < until, "ワークフローが進まない: {f}\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn commit(slot: &Path, file: &str) {
    std::fs::write(slot.join(file), "x\n").unwrap();
    git_in(slot, &["add", "."]);
    git_in(slot, &["commit", "--quiet", "-m", file]);
}

#[test]
fn a_workflow_goes_back_on_failure_asks_at_the_limit_and_finishes() {
    let l = Launcher::new();
    let (id, lead, slot) =
        flow_task(&l, "echo task=$GARENNE_TASK_ID session=$GARENNE_SESSION_ID; echo err >&2; test -f good.txt");
    let flow = |args: &[&str]| {
        let mut a = vec!["task", "flow"];
        a.extend(args);
        a.extend(["--task", &id]);
        l.cli_as(Some(&lead), &a)
    };
    let err = |o: Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    let inbox = || ok(&l.cli_as(Some(&lead), &["inbox"]));
    let waiting = |f: &serde_json::Value| f["at"] == "impl" && f["status"]["state"] == "running";

    // まだ動かせない段のある定義・無い定義は、始める前に断る
    let wait = "description = \"x\"\n[[step]]\nid = \"ok\"\nkind = \"approval\"\n";
    std::fs::write(l.core.dir.join("config/garenne/workflows/wait.toml"), wait).unwrap();
    assert!(err(flow(&["start", "wait"])).contains("まだ動かせない段"));
    assert!(err(flow(&["start", "nai"])).contains("無い"));
    ok(&flow(&["start", "mini"]));
    assert!(err(flow(&["start", "mini"])).contains("もうワークフロー"));
    wait_flow(&l, &id, waiting);
    let got = inbox();
    assert!(got.contains(&format!("garenne task flow done 1 --task {id}")), "{got}");
    assert!(got.contains("役 implement、重さ light"), "{got}");
    // どのブランチにもいないときは、終えられない
    git_in(&slot, &["checkout", "--quiet", "--detach"]);
    assert!(err(flow(&["done", "1"])).contains("detached"));
    git_in(&slot, &["checkout", "--quiet", "-"]);

    // 違う番号・コミットしていない変更のあるときは、終えられない(新しいファイルを見せない設定でも気付く)
    assert!(err(flow(&["done", "2"])).contains("終わりを待っていない"));
    git_in(&slot, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(slot.join("a.txt"), "x").unwrap();
    assert!(err(flow(&["done", "1"])).contains("a.txt"));
    commit(&slot, "a.txt");
    ok(&flow(&["done", "1"]));

    // 落ちたら直しに戻り、出力の見方を添えて知らせる
    let f = wait_flow(&l, &id, |f| waiting(f) && f["runs"].as_array().unwrap().len() == 3);
    assert_eq!((&f["runs"][1]["result"], &f["runs"][1]["exit"]), (&"failed".into(), &1.into()));
    assert_eq!(f["runs"][1]["head"], git_in(&slot, &["rev-parse", "HEAD"]).as_str());
    assert!(inbox().contains(&format!("garenne task flow log 2 --task {id}")));
    // 出力は標準エラーも残る。セッションの印は渡さない
    assert_eq!(ok(&flow(&["log", "2"])), format!("task={id} session=\nerr\n"));

    // 遅れて届いた1回目の done は、次の回を終わらせない
    assert!(err(flow(&["done", "1"])).contains("終わりを待っていない"));
    // 2回目で聞く
    ok(&flow(&["done", "3"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["status"]["told"] == true);
    let got = inbox();
    let ask = |n: u32| format!("{id}/flow-{n}");
    // 上限まで落ちたものは、人が決める。代わりに答えるなら、人に言われたことを添えるよう案内する
    assert!(
        got.contains("「流れ」の変更で、自動の検査に2回通りませんでした。このまま進めますか?")
            && got.contains("人が決める")
            && got.contains(&format!("garenne answer {} retry --human", ask(1))),
        "{got}"
    );
    assert!(got.contains("flow log 4"), "{got}");
    assert!(err(flow(&["done", "4"])).contains("終わりを待っていない"));

    // コミットしていない変更があれば、流さずに聞く。コミットしてやり直せば、最後まで進む
    std::fs::write(slot.join("good.txt"), "x").unwrap();
    // はじめは人に出さず、リードが上げたら出る
    let mut screen = Screen::subscribed(&l.core.dir);
    screen.asks_until("まだ出さない", |a| a.is_empty());
    ok(&l.cli_as(Some(&lead), &["task", "word", &ask(1), "このまま進めてよいですか?", "起動を速くしました。"]));
    ok(&l.cli_as(Some(&lead), &["task", "raise", &ask(1), "手元では直せない"]));
    let asks = screen.asks_until("上限の質問", |a| a.len() == 1);
    assert_eq!((asks[0]["id"].as_str(), asks[0]["human"].as_bool()), (Some(ask(1).as_str()), Some(true)), "{asks:?}");
    // 題と選択肢だけで、何を決めるのかが分かる。ワークフローの名前は出さず、コマンドは「詳しく」にまとめる
    let labels: Vec<_> = asks[0]["choices"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap()).collect();
    assert_eq!(
        labels,
        [
            "もう一度、自動の検査をする",
            "このまま進める(自動の検査は通っていないまま)",
            "ここでやめる(作ったものは取っておく)",
            "どれでもない(文で答える)"
        ]
    );
    let (why, detail) = asks[0]["background"].as_str().unwrap().split_once("詳しく:").unwrap();
    assert!(why.contains("終了コード 1") && !why.contains("garenne task") && !why.contains("mini"), "{why}");
    assert!(detail.contains("garenne task flow log 4"), "{detail}");
    // CLI からは、リードも、セッションの外からも、人に言われたことを添えなければ、どの道でも答えられない
    for from in [Some(lead.as_str()), None] {
        for choice in ["retry", "stop"] {
            assert!(err(l.cli_as(from, &["answer", &ask(1), choice])).contains("人が決める"));
            assert!(err(l.cli_as(from, &["answer", &ask(1), choice, "--human", " "])).contains("人が決める"));
            assert!(err(l.cli_as(from, &["task", "flow", choice, "--task", &id])).contains("人が決める"));
        }
    }
    assert!(ok(&l.cli(&["asks"])).contains("人が決める"));
    let answer =
        |choice: &str, note: &str| serde_json::json!({"op": "answer", "ask": ask(1), "choice": choice, "note": note});
    for (bad, why) in [(answer("nai", ""), "選べない"), (answer("retry", "a\nb"), "1行")] {
        let r = screen.ask(bad);
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains(why), "{r}");
    }
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let r = screen.ask(answer("retry", " good.txt を見て "));
    assert_eq!(r["ok"], true, "{r}");
    // 窓口にも、答えたことだけが届く
    let got = ok(&l.cli_as(Some(&desk), &["inbox"]));
    assert!(
        got.contains(&ask(1)) && got.contains("人が画面で答えた") && got.contains("もう一度、自動の検査をする"),
        "{got}"
    );
    // 答えたことが記録に残り、リードにひとことごと届く。同じ質問には、もう答えられない
    let a = task_json(&l, &id)["answers"][0].take();
    assert_eq!(
        (&a["screen"], &a["note"], &a["by"]),
        (&true.into(), &"good.txt を見て".into(), &serde_json::Value::Null)
    );
    let got = inbox();
    assert!(got.contains("人が画面で答えた") && got.contains("人のひとこと:good.txt を見て"), "{got}");
    assert_eq!(screen.ask(answer("stop", ""))["ok"], false);
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true);
    assert!(f["status"]["reason"].as_str().unwrap().contains("good.txt"), "{f}");
    commit(&slot, "good.txt");
    // 直せば進むだけのもの(上限でないもの)は、人には出さず、リードが片付ける
    screen.asks_until("人への質問が消える", |a| a.is_empty());
    let all = ok(&l.cli(&["asks"]));
    assert!(all.contains("「タスクリードの対応」を待っている") && all.contains(&ask(2)), "{all}");
    // 前に聞いたことへの遅れた答えは、今聞いていることに当てない
    assert!(err(l.cli_as(Some(&lead), &["answer", &ask(1), "stop"])).contains("聞いていない"));
    ok(&l.cli_as(Some(&lead), &["answer", &ask(2), "retry"]));
    assert!(!ok(&l.cli(&["asks"])).contains(&ask(2)));
    // リードが自分で決めたものは、窓口に知らせない
    assert!(ok(&l.cli_as(Some(&desk), &["inbox"])).contains("済んでいない知らせは無い"));
    let t = task_json(&l, &id);
    let asked: Vec<_> = t["answers"].as_array().unwrap().iter().map(|a| a["ask"].as_str().unwrap()).collect();
    assert_eq!(asked, [ask(1), ask(2)]);
    wait_flow(&l, &id, |f| f["status"]["state"] == "done" && f["status"]["told"] == true);
    assert!(inbox().contains("最後まで済んだ"));
    let shown = ok(&l.cli(&["task", "show", &id]));
    assert!(shown.contains("最後まで済んだ") && shown.contains("落ちた(終了コード 1)"), "{shown}");
    // 済んだら、また始められる
    ok(&flow(&["start", "mini"]));
    ok(&flow(&["stop"]));
    assert!(err(flow(&["stop"])).contains("進めているワークフローが無い"));
}

#[test]
fn a_script_step_is_run_again_after_the_core_dies_and_stops_when_told() {
    let mut l = Launcher::new();
    // deps/ は無視するファイル。裏の子の PID を書かせる
    let (id, lead, slot) = flow_task(&l, "mkdir -p deps; sleep 600 & echo $! > deps/pid; wait");
    let child = || {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(p) = std::fs::read_to_string(slot.join("deps/pid")).ok().and_then(|s| s.trim().parse().ok()) {
                std::fs::remove_file(slot.join("deps/pid")).unwrap();
                return p;
            }
            assert!(Instant::now() < until, "コマンドが動かない");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let running = |step: &'static str, n: u64| move |f: &serde_json::Value| f["at"] == step && f["status"]["run"] == n;
    let inbox_count = |l: &Launcher| {
        let o = ok(&l.cli(&["inbox", "--peek", "--json", "--session", &lead]));
        serde_json::from_str::<Vec<serde_json::Value>>(&o).unwrap().len()
    };
    wait_flow(&l, &id, running("impl", 1));
    assert_eq!(inbox_count(&l), 1);

    // エージェントの段を待っているあいだに本体が落ちても、そのまま待つ(知らせ直さない)
    l.crash_and_restart();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(task_json(&l, &id)["flow"]["runs"].as_array().unwrap().len(), 1);
    assert_eq!(inbox_count(&l), 1);
    // 待っているあいだも、片付けられない
    ok(&l.cli(&["task", "done", &id]));
    let o = l.cli(&["task", "clean", &id]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("を進めている"), "{o:?}");
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));

    // コマンドを流しているあいだに本体が落ちたら、残ったものを止めて流し直す
    let old = child();
    assert!(alive(old));
    let before = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array());
    let half = l.core.dir.join(format!("data/blobs/tmp/{id}-2"));
    assert!(half.exists());
    l.crash_and_restart();
    let f = wait_flow(&l, &id, running("test", 3));
    assert_eq!(f["runs"][1]["result"], "interrupted");
    assert!(f["failures"].is_null(), "{f}");
    wait_dead(old);
    // 流しかけの出力は残さない
    assert!(!half.exists());

    // 見張り役だけが殺されても、コマンドは止まり、聞く
    let old = child();
    let f = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array() && f["proc"]["cmd"][0] != before["proc"]["cmd"][0]);
    unsafe { libc::kill(f["proc"]["pid"].as_i64().unwrap() as i32, libc::SIGKILL) };
    wait_dead(old);
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking");
    // `garenne answer` でないコマンドで人が答えても、窓口に知らせる
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    ok(&l.cli(&["task", "flow", "retry", "--task", &id]));
    let got = ok(&l.cli_as(Some(&desk), &["inbox"]));
    assert!(got.contains("人がターミナルで答えた") && got.contains(&format!("{id}/flow-")), "{got}");
    wait_flow(&l, &id, running("test", 4));

    // やめたら、流しているものを止める
    let now = child();
    assert!(alive(now));
    ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
    wait_dead(now);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "stopped");
    assert_eq!(f["runs"][3]["result"], "interrupted");
}

#[test]
fn an_answer_on_the_screen_waits_for_someone_to_tell() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let (id, lead, _) = flow_task(&l, "exit 1");
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    for run in [1, 3] {
        wait_flow(&l, &id, |f| f["status"]["run"] == run);
        ok(&l.cli(&["task", "flow", "done", &run.to_string(), "--task", &id]));
    }
    wait_flow(&l, &id, |f| f["status"]["told"] == true);
    // 上限で聞いているあいだは、CLI でやめるようには案内しない
    ok(&l.cli(&["task", "done", &id]));
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let got = ok(&l.cli_as(Some(&lead), &["inbox"]));
        if got.contains("待っているので、片付けない") {
            assert!(got.contains("人が決める") && !got.contains("flow stop"), "{got}");
            break;
        }
        assert!(Instant::now() < until, "知らせが来ない: {}", l.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    // リードも窓口もいないときに答えても、あとから立った窓口に、次の段の番より先に届く(届くのは1度だけ)
    ok(&l.cli(&["stop", &lead]));
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(
        serde_json::json!({"op": "answer", "ask": format!("{id}/flow-1"), "choice": "retry", "note": "先に設定を見て"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "ready");
    std::thread::sleep(Duration::from_millis(500));
    assert!(task_json(&l, &id)["answers"][0].get("told").is_none());
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    wait_flow(&l, &id, |f| f["told_to"] == desk.as_str());
    let got = ok(&l.cli_as(Some(&desk), &["inbox"]));
    let (note, turn) = (got.find("人のひとこと:先に設定を見て"), got.find("garenne task flow done"));
    assert!(note.is_some() && note < turn && got.matches("人のひとこと").count() == 1, "{got}");
    assert_eq!(task_json(&l, &id)["answers"][0]["told"]["to"], desk.as_str());
    // 済ませた知らせは、相手がいなくなっても知らせ直さない。読まれないままいなくなったら、次の窓口に知らせ直す
    let next_desk = |old: &str| {
        ok(&l.cli(&["stop", old]));
        ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string()
    };
    let desk = next_desk(&desk);
    let f = wait_flow(&l, &id, |f| f["told_to"] == desk.as_str());
    assert!(!ok(&l.cli_as(Some(&desk), &["inbox"])).contains("人のひとこと"));
    // やり直したコマンドの段で1回落ちているので、あと1回で上限になる
    ok(&l.cli(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["told"] == true);
    // 人に言われた窓口が、言われたことを添えてやり直す。記録に残り、回数は数え直す
    let args = ["answer", &format!("{id}/flow-2"), "retry", "--human", "方針を変えてやり直して"];
    ok(&l.cli_as(Some(&desk), &args));
    let a = task_json(&l, &id)["answers"][1].take();
    assert_eq!((&a["by"], &a["said"]), (&desk.as_str().into(), &"方針を変えてやり直して".into()));
    assert!(a.get("screen").is_none(), "{a}");
    assert!(ok(&l.cli(&["task", "show", &id])).contains("人の指示: 方針を変えてやり直して"));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert_eq!(f["failures"]["test"], 1, "{f}");
    ok(&l.cli(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["told"] == true);
    let r = s.ask(
        serde_json::json!({"op": "answer", "ask": format!("{id}/flow-3"), "choice": "stop", "note": "後で見直す"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let desk = next_desk(&desk);
    let until = Instant::now() + Duration::from_secs(60);
    while !ok(&l.cli_as(Some(&desk), &["inbox"])).contains("人のひとこと:後で見直す") {
        assert!(Instant::now() < until, "知らせ直さない: {}", l.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_step_that_changes_the_worktree_or_never_ends_does_not_pass() {
    let mut l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let (id, lead, slot) = flow_task(&l, "test -f slow.txt && sleep 600; echo x > made.txt; test ! -f fail.txt");
    let flow = |args: &[&str]| {
        let mut a = vec!["task", "flow"];
        a.extend(args);
        a.extend(["--task", &id]);
        ok(&l.cli(&a))
    };

    // 番を知らせたリードがいなくなり、窓口が現れたら、窓口に知らせ直す
    let desk = || ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let told = |to: &str, what: &str| {
        let f = wait_flow(&l, &id, |f| f["told_to"] == to);
        let got = ok(&l.cli_as(Some(to), &["inbox"]));
        assert!(got.contains(what), "{got}");
        f
    };
    flow(&["start", "mini"]);
    told(&lead, "flow done 1");
    ok(&l.cli(&["stop", &lead]));
    let first = desk();
    told(&first, "flow done 1");
    flow(&["stop"]);
    ok(&l.cli(&["stop", &first]));

    // 知らせる先がいなければ始めずに待ち、現れたら知らせる
    flow(&["start", "mini"]);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(task_json(&l, &id)["flow"]["status"]["state"], "ready");
    let f = told(&desk(), "flow done 2");
    assert_eq!(f["status"]["run"], 2, "{f}");

    // 0 で終わっても、コミットしていない変更ができたなら、通ったとしない
    flow(&["done", "2"]);
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true);
    assert_eq!(f["runs"][1]["result"], "void", "{f}");
    assert!(f["status"]["reason"].as_str().unwrap().contains("made.txt"), "{f}");

    // 落ちたときも、中身が変わっていれば、落ちた回数に入れずに聞く
    std::fs::remove_file(slot.join("made.txt")).unwrap();
    commit(&slot, "fail.txt");
    flow(&["retry"]);
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true && f["runs"].as_array().unwrap().len() == 3);
    assert_eq!((&f["runs"][2]["result"], &f["runs"][2]["exit"]), (&"void".into(), &1.into()));
    assert!(f["failures"].is_null(), "{f}");

    // 時間が過ぎたら止めて、落ちたとする
    std::fs::remove_file(slot.join("made.txt")).unwrap();
    commit(&slot, "slow.txt");
    // 短い上限は、終わらない段だけに使う(上の段は、混んでいると、すぐ終わるはずのものも間に合わない)
    l.crash();
    l.restart_with(&[("GARENNE_STEP_TIMEOUT_MS", "1000"), ("GARENNE_TASK_POLL_MS", "200")]);
    ok(&l.cli(&["task", "flow", "retry", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["run"] == 6);
    assert_eq!((&f["at"], &f["runs"][3]["result"]), (&"impl".into(), &"failed".into()));
    assert!(f["runs"][3]["note"].as_str().unwrap().contains("終わらないので止めた"), "{f}");

    // ほかは片付けられるのに、ワークフローが待ったままなら、そう知らせる
    ok(&l.cli(&["task", "done", &id]));
    let to = f["told_to"].as_str().unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    while !ok(&l.cli_as(Some(to), &["inbox"])).contains("待っているので、片付けない") {
        assert!(Instant::now() < until, "知らせが来ない: {}", l.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn children_left_after_both_the_core_and_the_supervisor_die_are_reported() {
    let mut l = Launcher::new();
    // 1つ目は印があるので止める。2つ目は環境を空にするので、流したものだと確かめられない
    let script = r#"mkdir -p deps; set -m; sleep 600 & echo $! > deps/marked; set +m; env -i "$(command -v sleep)" 600 & echo $! > deps/pid; wait"#;
    let (id, _, slot) = flow_task(&l, script);
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array() && slot.join("deps/pid").exists());
    std::thread::sleep(Duration::from_millis(100));
    let pid = |f: &str| -> i64 { std::fs::read_to_string(slot.join(f)).unwrap().trim().parse().unwrap() };
    let (child, marked) = (pid("deps/pid"), pid("deps/marked"));
    let kill = |pid: &serde_json::Value, sig| unsafe { libc::kill(pid.as_i64().unwrap() as i32, sig) };
    // 見張り役が後始末をする前に、本体・見張り役・コマンドの頭を殺し、裏の子だけを残す
    kill(&f["proc"]["pid"], libc::SIGSTOP);
    l.crash();
    kill(&f["proc"]["pid"], libc::SIGKILL);
    kill(&f["proc"]["cmd"][0], libc::SIGKILL);
    // 殺したものが残っているうちに立て直すと、待つあいだに見張り役がいなくならず、わけに見張り役の PID が出ることがある
    for pid in [&f["proc"]["pid"], &f["proc"]["cmd"][0]] {
        wait_dead_within(pid.as_i64().unwrap(), Duration::from_secs(30));
    }
    // 終わったものを回収する親がいない所(コンテナなど)では、頭の番号が残る。ふつうは、すぐに回収されて消える。
    // 時間で決めるわけ:回収されるかを、親(PID 1 など)に聞く方法が無い
    let head = f["proc"]["cmd"][0].as_i64().unwrap() as i32;
    let until = Instant::now() + Duration::from_secs(10);
    while unsafe { libc::kill(head, 0) } == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let held = unsafe { libc::kill(head, 0) } == 0;
    // 確かめられない子は、いつまで待ってもいなくならないので、待つのを短くする。短すぎると、混んだ機械で、印のある子が止まり切る前に終わる
    l.restart_with(&[("GARENNE_STEP_LEFT_MS", "5000")]);
    let again = |f: &serde_json::Value| f["status"]["state"] == "running" && f["status"]["run"] == 3;
    let g = wait_flow(&l, &id, |f| f["status"]["state"] == "asking" || again(f));
    if again(&g) {
        // 番号が残っているあいだは使い回されないので、同じグループの子も、流したものだと確かめられる。止めて、聞かずにやり直す
        assert!(held && !alive(child) && !alive(marked), "{g}");
        ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
        return;
    }
    let reason = g["status"]["reason"].as_str().unwrap();
    assert!(reason.contains(&format!("プロセスグループ {}", f["proc"]["cmd"][0])), "{g}");
    wait_dead(marked);
    // 確かめられないものは、勝手には止めない。人が止めてやり直せば、進む
    assert!(alive(child));
    unsafe { libc::kill(child as i32, libc::SIGKILL) };
    wait_dead(child);
    ok(&l.cli(&["task", "flow", "retry", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 3);
    ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
}

#[test]
fn a_step_does_not_start_the_core_that_runs_it() {
    let mut l = Launcher::new();
    let (id, _, slot) = flow_task(&l, "mkdir -p deps; printenv GARENNE_STEP_SOCKS > deps/socks");
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let socks = std::fs::read_to_string(slot.join("deps/socks")).unwrap();
    l.crash();
    let core = |sock: &Path| {
        let mut c = garenne();
        c.args(["asks"]).env("GARENNE_STEP_SOCKS", socks.trim_end()).env("GARENNE_CORE_SOCK", sock);
        c.env("GARENNE_DATA_DIR", l.core.dir.join("data")).output().unwrap()
    };
    let o = core(&l.core.dir.join("core.sock"));
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("段の中からは立てない"), "{o:?}");
    l.restart();
}

#[test]
fn an_agent_step_tells_what_the_profile_picks() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let (id, lead, slot) = flow_task(&l, "true");
    let file = l.core.dir.join("config/garenne/profiles.toml");
    let notice = || {
        ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
        wait_flow(&l, &id, |f| f["status"]["state"] == "running");
        let got = ok(&l.cli_as(Some(&lead), &["inbox"]));
        ok(&l.cli_as(Some(&lead), &["task", "flow", "stop", "--task", &id]));
        got
    };
    // プロファイルが無ければ、何も添えない
    let got = notice();
    assert!(got.contains("役 implement、重さ light") && !got.contains("プロファイル"), "{got}");
    let text = r#"default = "p"
[profile.p]
light = { agent = "claude", model = "haiku" }
standard = { agent = "claude", model = "sonnet" }
heavy = { agent = "claude", model = "opus" }
implement.light = { agent = "codex", model = "gpt-x" }
"#;
    std::fs::write(&file, text).unwrap();
    let got = notice();
    assert!(got.contains("プロファイル p では codex(モデル gpt-x)に当たる"), "{got}");
    let cwd = slot.to_str().unwrap();
    assert!(got.contains(&format!("`garenne start --tier light --role implement --cwd '{cwd}' <頼むこと>`")), "{got}");
    // リードがそのとおりに立てると、タスクに入る
    let s = ok(&l.cli_as(Some(&lead), &["start", "--tier", "light", "--role", "implement", "--cwd", cwd, "x"]))
        .trim()
        .to_string();
    let out = l.out_of("codex", &s);
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={id}")) && out.contains(&format!("ENV PWD={cwd}")), "{out:?}");
    // リードは、指したときだけ「名指し」と残る
    let kept = |id: &str| {
        let log = std::fs::read_to_string(l.core.dir.join("data/sessions.jsonl")).unwrap();
        let line =
            log.lines().find(|r| r.contains(&format!("\"{id}\"")) && r.contains("\"pick\"")).unwrap().to_string();
        line.contains(r#""by":"named""#)
    };
    assert!(!kept(&lead));
    let slot = std::path::Path::new(cwd);
    let named =
        ok(&l.cli(&["task", "new", "--cwd", slot.to_str().unwrap(), "--agent", "claude", "--name", "named", "x"]));
    let named = task_json(&l, named.trim())["lead"].as_str().unwrap().to_string();
    assert!(kept(&named));
    // 段を終えると、だれが進めたかと、選んだわけが残る
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "running");
    let n = f["runs"].as_array().unwrap().last().unwrap()["n"].to_string();
    ok(&l.cli_as(Some(&lead), &["notify", "--to", &s, "続きも頼む"]));
    ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &n, "--task", &id]));
    let shown = ok(&l.cli(&["task", "show", &id]));
    assert!(shown.contains("codex、モデル gpt-x、重さ light(プロファイル p の先頭)"), "{shown}");
    // 次の段はすぐ通るので、自分で終わる
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let _ = ok(&l.cli_as(Some(&lead), &["inbox"]));
    // 壊れていても、段は進める。中身は出さない
    std::fs::write(&file, text.replace("model = \"haiku\"", "model = \"-sk-secret\"")).unwrap();
    let got = notice();
    assert!(got.contains("garenne profile check") && !got.contains("sk-secret"), "{got}");
    // リードがいなくなって窓口に知らせるときは、コマンドを出さない(窓口が立てると、タスクに入らないので)
    std::fs::write(&file, text).unwrap();
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "running");
    ok(&l.cli(&["stop", &lead]));
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let until = Instant::now() + Duration::from_secs(60);
    let got = loop {
        let got = ok(&l.cli_as(Some(&desk), &["inbox"]));
        if got.contains("段 impl の番") {
            break got;
        }
        assert!(Instant::now() < until, "メインエージェントに知らせ直さない: {got}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(got.contains("codex(モデル gpt-x)に当たる") && got.contains("立てるのはタスクリード"), "{got}");
    assert!(!got.contains("garenne start"), "{got}");
}

/// レビューの振りに、指摘(重さと要約)を答えさせる
fn answer_review(l: &Launcher, findings: &[(&str, &str)]) {
    let findings: Vec<_> = findings
        .iter()
        .map(|(severity, summary)| {
            serde_json::json!({"severity": severity, "file": "a.txt", "line": 1, "summary": summary,
                "scenario": "場面", "aspect": null})
        })
        .collect();
    let out = serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
        "structured_output": {"findings": findings, "aspects": []}});
    std::fs::write(l.core.dir.join("review.sh"), format!("cat <<'END'\n{out}\nEND\n")).unwrap();
}

const REVIEW: &str = "id = \"rev\"\nkind = \"review\"\ntier = \"heavy\"\non_fail = \"impl\"\nmax_rounds = 2\n";

#[test]
fn a_review_waits_for_judgements_and_a_human_can_go_on_at_the_limit() {
    let mut l = Launcher::with_env(&[("ANTHROPIC_API_KEY", "sk-should-not-pass")]);
    let (id, lead, slot) = task_with(&l, REVIEW);
    let flow = |l: &Launcher, args: &[&str]| {
        let mut a = vec!["task", "flow"];
        a.extend(args);
        a.extend(["--task", &id]);
        l.cli_as(Some(&lead), &a)
    };
    let err = |o: Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    let inbox = |l: &Launcher| ok(&l.cli_as(Some(&lead), &["inbox"]));
    let judging = |n: u64| {
        move |f: &serde_json::Value| {
            f["status"]["state"] == "judging" && f["status"]["run"] == n && f["status"]["told"] == true
        }
    };
    let turn = |n: u64| move |f: &serde_json::Value| f["at"] == "impl" && f["status"]["run"] == n;
    answer_review(&l, &[("important", "指摘あ\u{1b}[2J"), ("important", "違う"), ("nit", "細かい")]);
    ok(&flow(&l, &["start", "mini"]));
    wait_flow(&l, &id, turn(1));
    commit(&slot, "a.txt");
    ok(&flow(&l, &["done", "1"]));

    // 指摘をリードに知らせて、判定を待つ。答えの制御文字は、そのまま出さない
    wait_flow(&l, &id, judging(2));
    let got = inbox(&l);
    assert!(got.contains("1. [重い] a.txt:1 指摘あ") && got.contains("3. [nit] a.txt:1 細かい"), "{got}");
    assert!(got.contains("garenne task flow judge 2 --accept") && !got.contains('\u{1b}'), "{got}");
    let read = |f: &str| std::fs::read_to_string(l.core.dir.join(f)).unwrap();
    let args = read("review.args");
    assert!(args.starts_with("claude key= -p") && args.contains("--tools Read,Grep,Glob"), "{args}");
    assert!(read("review.prompt").contains("> 流れ") && !read("review.prompt").contains("判定した指摘"));
    // 材料は残さない
    assert!(std::fs::read_dir(l.core.data().join("blobs/tmp")).unwrap().next().is_none());

    // 判定を待つあいだに本体が落ちても、流し直さずに待つ
    l.crash_and_restart();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(task_json(&l, &id)["flow"]["runs"].as_array().unwrap().len(), 2);
    assert!(!ok(&l.cli(&["task", "show", &id])).contains("落ちた"));
    assert!(err(flow(&l, &["judge", "2", "--accept", "1"])).contains("重い指摘 2 の判定が無い"));
    assert!(err(flow(&l, &["judge", "2", "--accept", "1", "--reject", "2"])).contains("理由"));
    assert!(err(flow(&l, &["judge", "1", "--accept", "1,2"])).contains("判定を待っていない"));
    ok(&flow(&l, &["judge", "2", "--accept", "1", "--reject", "2:起きない"]));

    // 採用した指摘を添えて、直しに戻る。次のレビューには、これまでの判定を渡す
    wait_flow(&l, &id, turn(3));
    let got = inbox(&l);
    assert!(got.contains("採用した重い指摘") && got.contains("指摘あ") && !got.contains("違う"), "{got}");
    assert!(ok(&flow(&l, &["log", "2"])).contains("3. [nit]"));
    commit(&slot, "b.txt");
    ok(&flow(&l, &["done", "3"]));
    wait_flow(&l, &id, judging(4));
    let prompt = std::fs::read_to_string(l.core.dir.join("review.prompt")).unwrap();
    assert!(
        prompt.contains("> 却下(理由: 起きない) a.txt: 違う") && prompt.contains("> 採用 a.txt: 指摘あ"),
        "{prompt}"
    );
    ok(&flow(&l, &["judge", "4", "--accept", "1,2"]));

    // 上限。人に言われたことを添えれば、このまま進められる。どの commit のことかを言えないときは断る
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["status"]["told"] == true);
    assert_eq!(f["status"]["limit"], true, "{f}");
    let ask = format!("{id}/flow-1");
    let got = inbox(&l);
    assert!(got.contains(&format!("garenne answer {ask} proceed --human")) && got.contains("違う"), "{got}");
    assert!(got.contains("「流れ」の変更で、レビューを2回しても、直すべき指摘が2件残りました"), "{got}");
    assert!(err(l.cli_as(Some(&lead), &["answer", &ask, "proceed"])).contains("人が決める"));
    let go = ["answer", &ask, "proceed", "--human", "このまま進めて"];
    std::fs::write(slot.join("c.txt"), "x").unwrap();
    assert!(err(l.cli_as(Some(&lead), &go)).contains("c.txt"));
    // 聞いたあとに進んだ commit は、だれも見ていないので断る
    commit(&slot, "c.txt");
    assert!(err(l.cli_as(Some(&lead), &go)).contains("聞いたあとに"));
    git_in(&slot, &["reset", "--quiet", "--hard", "HEAD~1"]);
    ok(&l.cli_as(Some(&lead), &go));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let last = &f["runs"][4];
    assert_eq!(
        (&last["result"], &last["head"]),
        (&"waived".into(), &git_in(&slot, &["rev-parse", "HEAD"]).as_str().into()),
        "{f}"
    );
    assert!(ok(&l.cli(&["task", "show", &id])).contains("人が進めると決めた"));

    // 重い指摘が無ければ、判定を待たずに進み、小さい指摘は見せる
    answer_review(&l, &[("nit", "細かいだけ")]);
    ok(&flow(&l, &["start", "mini"]));
    wait_flow(&l, &id, turn(6));
    ok(&flow(&l, &["done", "6"]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done" && f["status"]["told"] == true);
    assert_eq!(f["runs"][1]["result"], "passed", "{f}");
    assert!(inbox(&l).contains("細かいだけ"));
}

#[test]
fn a_review_is_run_again_after_the_core_dies_and_asks_when_it_cannot_run() {
    let mut l = Launcher::new();
    let (id, lead, slot) = task_with(&l, REVIEW);
    let review = |l: &Launcher, sh: &str| std::fs::write(l.core.dir.join("review.sh"), sh).unwrap();
    let flow = |l: &Launcher, args: &[&str]| ok(&l.cli(&[&["task", "flow"], args, &["--task", &id]].concat()));
    let pid = l.core.dir.join("review.pid");
    let child = || {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(p) = std::fs::read_to_string(&pid).ok().and_then(|s| s.trim().parse().ok()) {
                std::fs::remove_file(&pid).unwrap();
                return p;
            }
            assert!(Instant::now() < until, "レビューが動かない");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let asking = |l: &Launcher, runs: usize| {
        let f = wait_flow(l, &id, |f| f["status"]["told"] == true && f["runs"].as_array().unwrap().len() == runs);
        // どれも回数に数えず、リードがやり直せる
        assert_eq!((&f["status"]["limit"], &f["runs"][runs - 1]["result"]), (&false.into(), &"void".into()), "{f}");
        assert!(f["rounds"].is_null() && f["failures"].is_null(), "{f}");
        // 答えを使えなくても、どのエージェントに見せたかと、わけは残る(流す前に止めた回には無い)
        let made = &f["runs"][runs - 1]["made"];
        if runs < 6 {
            assert!(made["agent"].is_string() && made["pick"]["why"]["by"] == "no_profile", "{f}");
        }
        f["status"]["reason"].as_str().unwrap().to_string()
    };
    review(&l, "echo $$ > \"$cd/review.pid\"; sleep 600\n");
    flow(&l, &["start", "mini"]);
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    commit(&slot, "a.txt");
    flow(&l, &["done", "1"]);
    let old = child();
    l.crash_and_restart();
    wait_dead(old);
    let f = wait_flow(&l, &id, |f| f["status"]["run"] == 3);
    assert_eq!(f["runs"][1]["result"], "interrupted", "{f}");
    let now = child();

    // 流しているあいだに worktree が変われば、答えを使わない
    std::fs::write(slot.join("made.txt"), "x").unwrap();
    answer_review(&l, &[]);
    unsafe { libc::kill(now as i32, libc::SIGKILL) };
    assert!(asking(&l, 3).contains("シグナル 9"));
    std::fs::remove_file(slot.join("made.txt")).unwrap();
    let made = slot.join("made.txt");
    let good = std::fs::read_to_string(l.core.dir.join("review.sh")).unwrap();
    review(&l, &format!("echo x > '{}'\n{good}", made.display()));
    flow(&l, &["retry"]);
    assert!(asking(&l, 4).contains("made.txt"));
    assert!(flow(&l, &["log", "4"]).contains("指摘は無い"));
    std::fs::remove_file(&made).unwrap();

    // 答えの形が違う(中身は理由に出さず、出力に残す)・サブスクリプションでない
    let shown = |l: &Launcher| {
        let asks: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
        // 出すときは、人の番だと分かる印を付ける
        assert!(asks.as_array().unwrap().iter().all(|a| a["stuck"] == true && a["human"].is_null()), "{asks}");
        asks[0]["id"].is_string()
    };
    assert!(!shown(&l));
    review(&l, "echo himitsu; echo log >&2\n");
    flow(&l, &["retry"]);
    let why = asking(&l, 5);
    // 同じ段で3回続けて止まったら、リードだけでは片付かないとみて、人にも出す。リードへの知らせも、そう書く
    assert!(shown(&l));
    let got = ok(&l.cli_as(Some(&lead), &["inbox"]));
    assert!(got.matches("人には出していない").count() == 2 && got.matches("人にも出す").count() == 1, "{got}");
    assert!(why.contains("形が違う") && !why.contains("himitsu"), "{why}");
    let log = flow(&l, &["log", "5"]);
    assert!(log.contains("himitsu") && log.contains("log"), "{log}");
    std::fs::write(l.core.dir.join("auth.sh"), "echo '{\"loggedIn\":false,\"authMethod\":\"none\"}'; exit 1\n")
        .unwrap();
    flow(&l, &["retry"]);
    assert!(asking(&l, 6).contains("ログインしていない"));
    std::fs::remove_file(l.core.dir.join("auth.sh")).unwrap();

    // 直せば、指摘が無いので最後まで進む
    review(&l, &good);
    flow(&l, &["retry"]);
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 直したあとの中身を、実装と別のエージェントがまだ見ていなければ、最後のレビューは、枠によらず別のほうにする
#[test]
fn the_last_review_goes_to_the_other_agent_when_it_has_not_seen_the_fix() {
    let l = Launcher::new();
    let step = "id = \"eye\"\nkind = \"review\"\ntier = \"light\"\nother_agent = true\non_fail = \"impl\"\nmax_rounds = 1\n\
                on_limit = \"pass\"\n[[step]]\nid = \"rev\"\nkind = \"review\"\ntier = \"light\"\non_fail = \"impl\"\nmax_rounds = 3\n";
    let (id, lead, slot) = task_with(&l, step);
    let both = r#"[{ agent = "claude", model = "c" }, { agent = "codex", model = "gpt-6-x" }]"#;
    let text = format!("default = \"p\"\n[profile.p]\nlight = {both}\nstandard = {both}\nheavy = {both}\n");
    std::fs::write(l.core.dir.join("config/garenne/profiles.toml"), text).unwrap();
    let flow = |args: &[&str]| ok(&l.cli_as(Some(&lead), &[&["task", "flow"], args, &["--task", &id]].concat()));
    // どちらのエージェントの形でも答える
    let answer = |findings: serde_json::Value| {
        let report = serde_json::json!({"findings": findings, "aspects": []});
        let claude =
            serde_json::json!({"type": "result", "subtype": "success", "is_error": false, "structured_output": report});
        let sh = format!(
            "case \"$*\" in exec*|*\\ exec\\ *) cat <<'END'\n{report}\nEND\n;; *) cat <<'END'\n{claude}\nEND\n;; esac\n"
        );
        std::fs::write(l.core.dir.join("review.sh"), sh).unwrap();
    };
    answer(
        serde_json::json!([{"severity": "important", "file": "a.txt", "line": 1, "summary": "指摘", "scenario": "場面", "aspect": null}]),
    );
    flow(&["start", "mini"]);
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    commit(&slot, "a.txt");
    flow(&["done", "1"]);
    // 実装はリード(Claude)なので、別の目は Codex
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "judging");
    assert_eq!(f["runs"][1]["made"]["agent"], "codex", "{f}");
    flow(&["judge", "2", "--accept", "1"]);
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == 3);
    commit(&slot, "b.txt");
    answer(serde_json::json!([]));
    flow(&["done", "3"]);
    // 別の目は上限で飛ばすので、最後のレビューが Codex になる
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let runs = f["runs"].as_array().unwrap();
    assert_eq!((&runs[3]["step"], &runs[3]["result"]), (&"eye".into(), &"skipped".into()), "{f}");
    assert_eq!((&runs[4]["step"], &runs[4]["made"]["agent"]), (&"rev".into(), &"codex".into()), "{f}");

    // 別の目が、同じ中身をもう見ていれば、並びの先頭
    flow(&["start", "mini"]);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "running" && f["at"] == "impl");
    flow(&["done", &f["status"]["run"].to_string()]);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let runs = f["runs"].as_array().unwrap();
    let of = |step: &str| &runs.iter().rfind(|r| r["step"] == step).unwrap()["made"]["agent"];
    assert_eq!((of("eye"), of("rev")), (&"codex".into(), &"claude".into()), "{f}");
}

const VERIFY: &str = "id = \"ver\"\nkind = \"verify\"\ntier = \"light\"\non_fail = \"impl\"\nmax_failures = 2\n";

/// 自分の既定の方針で、どのファイルにも `verify` を当てる(空なら、どの規則も書かない)
fn verify_policy(l: &Launcher, verify: &str) {
    let rule = if verify.is_empty() { "" } else { &format!("[[rule]]\npaths = [\"**\"]\nverify = \"{verify}\"\n") };
    std::fs::write(l.core.dir.join("config/garenne/policy.toml"), rule).unwrap();
}

/// worktree で共用している設定のファイル
fn repo_config(slot: &Path) -> PathBuf {
    PathBuf::from(git_in(slot, &["rev-parse", "--path-format=absolute", "--git-common-dir"])).join("config")
}

/// 動かして確かめる claude の振り:証拠のフォルダを `$ev` にして `before` を流してから、`checks`(手順・結果・証拠)を答える
fn answer_verify(l: &Launcher, before: &str, checks: &[(u32, &str, &[&str])]) {
    let checks: Vec<_> = checks
        .iter()
        .map(|(p, r, e)| {
            serde_json::json!({"procedure": p, "did": format!("{r} を見た"), "result": r, "evidence": e, "note": null})
        })
        .collect();
    let out = serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "structured_output": { "checks": checks },
        "modelUsage": { "claude-opus-5-6": { "outputTokens": 5 } },
    });
    let sh = format!(
        "ev=; for a in \"$@\"; do [ \"$ev\" = next ] && ev=$a; [ \"$a\" = --add-dir ] && ev=next; done\n{before}\ncat <<'EOF'\n{out}\nEOF\n"
    );
    std::fs::write(l.core.dir.join("review.sh"), sh).unwrap();
}

#[test]
fn a_change_is_verified_with_evidence_before_it_goes_on() {
    let l = Launcher::new();
    let (id, lead, slot) = task_with(&l, VERIFY);
    let flow = |args: &[&str]| ok(&l.cli_as(Some(&lead), &[&["task", "flow"], args, &["--task", &id]].concat()));
    let inbox = || ok(&l.cli_as(Some(&lead), &["inbox"]));
    let turn = |n: u64| wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
    let asked = |runs: usize| {
        wait_flow(&l, &id, |f| {
            f["status"]["state"] == "asking"
                && f["status"]["told"] == true
                && f["runs"].as_array().unwrap().len() == runs
        })
    };
    let err = |o: Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    verify_policy(&l, "verify.md");
    // 落ちたら、わけを添えて直しに戻る
    answer_verify(&l, "echo x > \"$ev/a.log\"", &[(1, "failed", &["a.log"]), (1, "passed", &["a.log"])]);
    flow(&["start", "mini"]);
    turn(1);
    commit(&slot, "verify.md");
    flow(&["done", "1"]);
    let f = turn(3);
    assert_eq!((&f["runs"][1]["result"], &f["failures"]["ver"]), (&"failed".into(), &1.into()), "{f}");
    let got = inbox();
    assert!(got.contains("1. [落ちた] failed を見た") && !got.contains("passed を見た"), "{got}");
    let prompt = std::fs::read_to_string(l.core.dir.join("review.prompt")).unwrap();
    assert!(prompt.contains("1. verify.md(対象: **)") && prompt.contains("> 流れ"), "{prompt}");

    // 証拠の無い「通った」は受け取らない。やり直すのはリードでよいが、確かめずに進めるのは人が決める
    answer_verify(&l, "", &[(1, "passed", &["a.log"])]);
    flow(&["done", "3"]);
    let f = asked(4);
    assert_eq!((&f["status"]["limit"], &f["runs"][3]["result"]), (&false.into(), &"void".into()), "{f}");
    assert_eq!(f["runs"][3]["made"]["pick"]["tier"], "light", "{f}");
    // 使えない答えでも、実際のモデルは残す
    assert_eq!(f["runs"][3]["made"]["pick"]["ran"], "claude-opus-5-6", "{f}");
    assert!(f["status"]["reason"].as_str().unwrap().contains("a.log を受け取れない: ファイルが無い"), "{f}");
    let got = inbox();
    assert!(got.contains("proceed --human") && !got.contains("retry --human"), "{got}");
    let (one, two) = (format!("{id}/flow-1"), format!("{id}/flow-2"));
    assert!(err(l.cli_as(Some(&lead), &["answer", &one, "proceed"])).contains("人が決める"));
    // 確かめられなかったものがあっても、まずリードに任せる。リードは、見立てを添えて人に上げられる
    answer_verify(&l, "", &[(1, "unverified", &[])]);
    ok(&l.cli_as(Some(&lead), &["answer", &one, "retry"]));
    let f = asked(5);
    assert_eq!((&f["status"]["limit"], &f["failures"]["ver"]), (&false.into(), &1.into()), "{f}");
    let got = inbox();
    assert!(
        got.contains("- unverified を見た")
            && got.contains("実機チェックの1件を確かめられませんでした。このまま進めますか?")
            && got.contains(&format!("garenne task raise {id}/flow-")),
        "{got}"
    );
    assert_eq!(ok(&l.cli(&["asks", "--json"])).trim(), "[]");
    assert!(!l.cli_as(Some(&lead), &["task", "raise", &two, " "]).status.success());
    // 前の止まり方への見立ては、今のものに付けない
    assert!(err(l.cli_as(Some(&lead), &["task", "raise", &one, "前の見立て"])).contains("もう聞いていない"));
    assert_eq!(ok(&l.cli(&["asks", "--json"])).trim(), "[]");
    // 人に上げる前に、読んで分かる文を書かせる
    let raise = ["task", "raise", &two, "手元では動かせない\n進めてよいと思う"];
    assert!(err(l.cli_as(Some(&lead), &raise)).contains("garenne task word"));
    ok(&l
        .cli_as(Some(&lead), &["task", "word", &two, "色を見ないまま仕上げてよいですか?", "ボタンの色を変えました。"]));
    ok(&l.cli_as(Some(&lead), &raise));
    let asks: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    let background = asks[0]["background"].as_str().unwrap();
    assert!(asks[0]["stuck"] == true && asks[0]["id"] == two.as_str(), "{asks}");
    assert!(
        background.contains("タスクリードかメインエージェントの見立て") && background.contains("進めてよいと思う"),
        "{asks}"
    );
    assert!(err(l.cli_as(Some(&lead), &["answer", &two, "proceed"])).contains("人が決める"));
    ok(&l.cli_as(Some(&lead), &["answer", &two, "proceed", "--human", "確かめなくてよい"]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    // 答えを読んで分かった実際のモデルも、段の行に出る
    let shown = ok(&l.cli(&["task", "show", &id]));
    assert!(shown.lines().any(|l| l.contains("\tver\t") && l.contains("claude-opus-5-6")), "{shown}");
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    assert_eq!((&f["runs"][5]["result"], &f["runs"][5]["head"]), (&"waived".into(), &head.as_str().into()), "{f}");

    // 確かめているあいだに worktree が変われば、この commit の結果とは言えない印を付ける(証拠は書き出せる)
    let made = slot.join("made.txt");
    answer_verify(&l, &format!("echo x > \"$ev/a.log\"; echo x > '{}'", made.display()), &[(1, "passed", &["a.log"])]);
    flow(&["start", "mini"]);
    turn(7);
    flow(&["done", "7"]);
    let f = asked(2);
    assert_eq!((&f["runs"][1]["result"], &f["runs"][1]["verify"]["moved"]), (&"void".into(), &true.into()), "{f}");
    assert!(f["status"]["reason"].as_str().unwrap().contains("made.txt"), "{f}");
    assert!(flow(&["log", "8"]).contains("[通った]"));
    flow(&["evidence", "8", "--to", l.core.dir.join("moved").to_str().unwrap()]);
    std::fs::remove_file(&made).unwrap();
    flow(&["stop"]);

    // 確かめているあいだに、worktree で共用している設定が変わったら、通ったとは言わず、窓口に伝える(本体は戻さない)
    let shared = repo_config(&slot);
    let kept = std::fs::read_to_string(&shared).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let write = format!("printf '[remote \"other\"]\\n\\turl = /tmp/x\\n' >> '{}'", shared.display());
    answer_verify(&l, &format!("echo x > \"$ev/a.log\"; {write}"), &[(1, "passed", &["a.log"])]);
    flow(&["start", "mini"]);
    turn(9);
    flow(&["done", "9"]);
    let f = asked(2);
    let reason = f["status"]["reason"].as_str().unwrap();
    assert!(f["runs"][1]["result"] == "void" && reason.contains("設定 remote.other.url"), "{f}");
    assert!(reason.contains("メインエージェントに伝えた") && flow(&["log", "10"]).contains("[通った]"), "{f}");
    let told = inbox_json(&l.core, &desk).iter().map(|n| n["body"].to_string()).collect::<String>();
    assert!(told.contains("remote.other.url") && !told.contains("/tmp/x"), "{told}");
    assert!(std::fs::read_to_string(&shared).unwrap().contains("/tmp/x"), "本体が戻した");
    std::fs::write(&shared, kept).unwrap();
    flow(&["stop"]);

    // 証拠は成果物の置き場に写し、書き出せる。材料と、残した子は残さない
    let left = slot.join("deps/left");
    let before = format!(
        "mkdir -p \"$ev/shot\" '{}'; echo picture > \"$ev/shot/a.png\"; set -m; sleep 600 >/dev/null 2>&1 & echo $! > '{}'",
        slot.join("deps").display(),
        left.display()
    );
    answer_verify(&l, &before, &[(1, "passed", &["shot/a.png"])]);
    flow(&["start", "mini"]);
    turn(11);
    flow(&["done", "11"]);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(f["runs"][1]["result"], "passed", "{f}");
    wait_dead(std::fs::read_to_string(&left).unwrap().trim().parse().unwrap());
    assert!(std::fs::read_dir(l.core.data().join("blobs/tmp")).unwrap().next().is_none());
    assert!(flow(&["log", "12"]).contains("証拠: shot/a.png(8 バイト)"));
    let to = l.core.dir.join("out");
    flow(&["evidence", "12", "--to", to.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(to.join("1/shot/a.png")).unwrap(), "picture\n");
}

#[test]
fn the_screen_shows_what_a_task_was_asked_and_did() {
    use serde_json::json;
    let l = Launcher::new();
    let (id, lead, slot) = task_with(&l, &VERIFY.replace("kind", "label = \"動かす\"\nkind"));
    let run = |args: &[&str]| ok(&l.cli_as(Some(&lead), args));
    verify_policy(&l, "verify.md");
    answer_verify(&l, "mkdir \"$ev/shot\"; echo picture > \"$ev/shot/a.png\"", &[(1, "passed", &["shot/a.png"])]);
    run(&["task", "flow", "start", "mini", "--task", &id]);
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == 1);
    commit(&slot, "verify.md");
    run(&["task", "flow", "done", "1", "--task", &id]);
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");

    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let mut s = Screen::subscribed(&l.core.dir);
    let stamp = |v: &[serde_json::Value]| v.iter().find(|t| t["id"] == *id).map(|t| t["stamp"].clone());
    let before = stamp(s.line()["tasks"].as_array().unwrap());
    run(&["decision", "add", "決めた", "--body", "わけ", "--task", &id]);
    // 決めたことだけが増えても、画面が読み直せるように、印が変わる
    while stamp(s.line()["tasks"].as_array().unwrap()) == before {}
    run(&["notify", "--up", "--kind", "report", "撮った: /tmp/x.png"]);
    run(&["notify", "--up", "--kind", "info", "ただの知らせ"]);
    ok(&l.cli_as(Some(&desk), &["notify", "--to", &lead, "--kind", "report", "ほかからの報告"]));

    let r = s.ask(json!({"op": "task", "task": id}));
    let t = &r["task"];
    assert_eq!((&t["title"], &t["by"], &t["closed"]), (&"流れ".into(), &"人".into(), &false.into()), "{r}");
    assert_eq!(
        (&t["decisions"][0]["title"], &t["decisions"][0]["by"]),
        (&"決めた".into(), &"タスクリード".into()),
        "{r}"
    );
    let reports = t["reports"].as_array().unwrap();
    assert!(
        reports.len() == 1 && reports[0]["body"] == "撮った: /tmp/x.png" && reports[0]["by"] == "タスクリード",
        "{r}"
    );
    let ver = &t["runs"][1];
    assert_eq!((&ver["name"], &ver["result"]), (&"動かす".into(), &"passed".into()), "{r}");
    assert!(ver["started_ms"].is_u64() && ver["ended_ms"].is_u64(), "{r}");
    // 人に見せるものに、セッションの ID を入れない
    assert!(!r.to_string().contains(&lead) && !r.to_string().contains(&desk), "{r}");

    // 証拠は、種類の分かる名前の、読むだけのファイルで渡す。ほかの仕事や、記録に無いものは渡さない
    let e = &ver["verified"][0]["evidence"][0];
    let mut file = |task: &str, blob: &serde_json::Value| {
        s.ask(json!({"op": "task_file", "task": task, "blob": blob, "name": "shot/a.png"}))
    };
    let got = file(&id, &e["blob"]);
    let path = PathBuf::from(got["path"].as_str().unwrap_or_else(|| panic!("{got}")));
    assert!(path.ends_with("a.png") && std::fs::read_to_string(&path).unwrap() == "picture\n");
    assert!(std::fs::metadata(&path).unwrap().permissions().readonly());
    assert_eq!(file(&id, &e["blob"])["path"], got["path"]);
    let none = format!("sha256:{}", "0".repeat(64));
    for (task, blob, why) in
        [(&*id, none.as_str(), "記録に無い"), (&*id, "../x", "記録に無い"), ("t-000000", &none, "タスクが無い")]
    {
        let r = file(task, &blob.into());
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains(why), "{r}");
    }
}

#[test]
fn verifying_is_skipped_without_a_procedure_and_run_again_after_the_core_dies() {
    let mut l = Launcher::new();
    let (id, _, slot) = task_with(&l, VERIFY);
    let flow = |l: &Launcher, args: &[&str]| ok(&l.cli(&[&["task", "flow"], args, &["--task", &id]].concat()));
    let turn = |l: &Launcher, n: u64| wait_flow(l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
    commit(&slot, "verify.md");
    // 流れることの無いよう、呼ばれたら落ちるようにしておく
    std::fs::write(l.core.dir.join("review.sh"), "exit 9\n").unwrap();
    for (n, verify, skip) in [(1, "", "unset"), (3, "none", "none")] {
        verify_policy(&l, verify);
        flow(&l, &["start", "mini"]);
        turn(&l, n);
        flow(&l, &["done", &n.to_string()]);
        let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
        assert_eq!((&f["runs"][1]["result"], &f["runs"][1]["skip"]), (&"skipped".into(), &skip.into()), "{f}");
    }

    // 流しているあいだに本体が落ちたら、残った子を止めて、空の証拠のフォルダから流し直す
    verify_policy(&l, "verify.md");
    let pid = l.core.dir.join("review.pid");
    let before = format!("echo x > \"$ev/old\"; echo $$ > '{}'; sleep 600", pid.display());
    answer_verify(&l, &before, &[(1, "passed", &["old"])]);
    flow(&l, &["start", "mini"]);
    turn(&l, 5);
    flow(&l, &["done", "5"]);
    let until = Instant::now() + Duration::from_secs(60);
    let old = loop {
        if let Some(p) = std::fs::read_to_string(&pid).ok().and_then(|s| s.trim().parse().ok()) {
            break p;
        }
        assert!(Instant::now() < until, "動かない");
        std::thread::sleep(Duration::from_millis(50));
    };
    l.crash();
    wait_dead(old);
    answer_verify(&l, "", &[(1, "passed", &["old"])]);
    l.restart();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking");
    assert_eq!((&f["runs"][1]["result"], &f["runs"][2]["result"]), (&"interrupted".into(), &"void".into()), "{f}");
    assert!(f["status"]["reason"].as_str().unwrap().contains("old を受け取れない: ファイルが無い"), "{f}");
}

#[test]
fn a_review_sees_what_every_step_verified_at_the_same_commit() {
    let l = Launcher::new();
    let two = VERIFY.replace("\"ver\"", "\"ver2\"");
    let (id, lead, slot) = task_with(&l, &format!("{VERIFY}[[step]]\n{two}[[step]]\n{REVIEW}"));
    verify_policy(&l, "verify.md");
    // 確かめる段とレビューの段で、同じ claude の振りを呼ぶので、道具で見分ける。証拠の名前は、大文字と小文字だけが違う
    answer_review(&l, &[]);
    let review = std::fs::read_to_string(l.core.dir.join("review.sh")).unwrap();
    let answer = |before: &str, checks: &[(u32, &str, &[&str])]| {
        answer_verify(&l, before, checks);
        let verify = std::fs::read_to_string(l.core.dir.join("review.sh")).unwrap();
        let sh = format!(
            "case \"$*\" in *Bash*) {verify}\n;; *) m=$(sed -n 's/.*証拠のファイルは \\(.*\\)\\/evidence の、段.*/\\1/p' \"$cd/review.prompt\")\n\
             cat \"$m/evidence/ver/1/a.png\" \"$m/evidence/ver2/1/b.png\" \"$m/verified.txt\" > \"$cd/seen\"\n{review}\n;; esac\n"
        );
        std::fs::write(l.core.dir.join("review.sh"), sh).unwrap();
    };
    let flow = |args: &[&str]| ok(&l.cli(&[&["task", "flow"], args, &["--task", &id]].concat()));
    answer("echo one > \"$ev/a.png\"; echo one > \"$ev/A.png\"", &[(1, "unverified", &["a.png", "A.png"])]);
    flow(&["start", "mini"]);
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    commit(&slot, "verify.md");
    flow(&["done", "1"]);
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["status"]["told"] == true);
    answer("echo two > \"$ev/b.png\"", &[(1, "passed", &["b.png"]), (1, "noticed", &[])]);
    ok(&l.cli(&["answer", &format!("{id}/flow-1"), "proceed", "--human", "進めて"]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done" || f["status"]["state"] == "asking");
    assert_eq!(f["status"]["state"], "done", "{f}");
    let seen = std::fs::read_to_string(l.core.dir.join("seen")).unwrap();
    assert!(seen.starts_with("one\ntwo\n# 段 ver\n") && seen.contains("# 段 ver2\n"), "{seen}");
    // 気付いたことは、段を落とさずに、レビューと記録に出る
    assert!(seen.contains("2. [気付いたこと] noticed を見た"), "{seen}");
    let ver2 = &f["runs"][3];
    assert_eq!((&ver2["result"], &ver2["note"]), (&"passed".into(), &"気付いたことが 1 件ある".into()), "{f}");
    assert!(flow(&["log", &ver2["n"].to_string()]).contains("[気付いたこと] noticed を見た"));
    let told = ok(&l.cli_as(Some(&lead), &["inbox"]));
    assert!(told.contains("最後まで済んだ") && told.contains("2. [気付いたこと] noticed を見た"), "{told}");
    let prompt = std::fs::read_to_string(l.core.dir.join("review.prompt")).unwrap();
    assert!(prompt.contains("- 段 ver で動かして確かめていないこと"), "{prompt}");
    // 並べた証拠を片付けても、置き場のものは壊れず、残る
    let to = l.core.dir.join("out");
    flow(&["evidence", &f["runs"][3]["n"].to_string(), "--to", to.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(to.join("1/b.png")).unwrap(), "two\n");
    let one = f["runs"][1]["verify"]["checks"][0]["evidence"][0]["blob"].as_str().unwrap();
    assert_eq!(garenne::blob::get(&l.core.data(), one).unwrap(), b"one\n");
}

/// 目的は、タスクを立てたときの説明でなく、ワークフローのチケットのものを渡す。どれのことか分からなければ、全部を断り付きで渡す
#[test]
fn the_purpose_is_the_ticket_of_the_workflow() {
    let l = Launcher::new();
    let (id, _, slot) = task_with(&l, &format!("{VERIFY}[[step]]\n{REVIEW}"));
    verify_policy(&l, "verify.md");
    answer_review(&l, &[]);
    let review = std::fs::read_to_string(l.core.dir.join("review.sh")).unwrap();
    answer_verify(&l, "echo x > \"$ev/a.log\"", &[(1, "passed", &["a.log"])]);
    let verify = std::fs::read_to_string(l.core.dir.join("review.sh")).unwrap();
    let sh = format!(
        "case \"$*\" in *Bash*) cp \"$cd/review.prompt\" \"$cd/verify.prompt\"\n{verify}\n;; *) {review}\n;; esac\n"
    );
    std::fs::write(l.core.dir.join("review.sh"), sh).unwrap();
    commit(&slot, "verify.md");
    let run = |more: &[&str]| {
        let flow = |args: &[&str]| ok(&l.cli(&[&["task", "flow"], args, &["--task", &id]].concat()));
        flow(&[&["start", "mini"], more].concat());
        let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
        flow(&["done", &f["status"]["run"].to_string()]);
        let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done" || f["status"]["state"] == "asking");
        assert_eq!(f["status"]["state"], "done", "{f}");
        let read = |f: &str| std::fs::read_to_string(l.core.dir.join(f)).unwrap();
        [read("verify.prompt"), read("review.prompt")]
    };
    let give = |title: &str, body: &str| {
        let repo = slot.to_str().unwrap();
        let t = ok(&l.cli(&["ticket", "add", title, "--cwd", repo, "--body", body])).trim().to_string();
        ok(&l.cli(&["ticket", "give", &t, "--to", &id, "--why", "x"]));
        t
    };
    let check = |prompts: [String; 2], has: &[&str], not: &[&str]| {
        for p in prompts {
            assert!(has.iter().all(|w| p.contains(w)) && !not.iter().any(|w| p.contains(w)), "{has:?} {not:?}: {p}");
        }
    };
    const UNSURE: &str = "どれのための変更かは記録に無く";
    // チケット無しで立てたタスクに足された1枚は、もとの仕事と区別が付かない
    let a = give("Alpha", "あの説明");
    check(run(&[]), &[UNSURE, "候補 1:\n> 流れ\n", "候補 2:\n> Alpha\n> \n> あの説明"], &[]);
    let b = give("Beta", "いの説明");
    check(run(&["--ticket", &b]), &["> Beta\n> \n> いの説明"], &["> 流れ", "Alpha", UNSURE]);
    // 済んだチケットでも、指したものはそのまま渡す
    ok(&l.cli(&["ticket", "done", &a]));
    check(run(&["--ticket", &a]), &["> あの説明"], &["Beta", UNSURE]);
    // 始める前に済んだものは、候補にしない
    check(run(&[]), &[UNSURE, "> 流れ", "> Beta"], &["Alpha"]);
}

/// チケットから立てたタスク:1枚ならそのもの。途中で担当が変わっても、始めたときのものを候補から落とさない
#[test]
fn the_purpose_keeps_the_tickets_held_since_the_start() {
    let l = Launcher::new();
    let (_, _, slot) = task_with(&l, REVIEW);
    let repo = slot.to_str().unwrap();
    answer_review(&l, &[]);
    let add = |title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", repo])).trim().to_string();
    let (a, b) = (add("Alpha"), add("Beta"));
    let id = ok(&l.cli(&["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let own = PathBuf::from(task_json(&l, &id)["worktree"].as_str().unwrap());
    commit(&own, "a.txt");
    let flow = |args: &[&str]| ok(&l.cli(&[&["task", "flow"], args, &["--task", &id]].concat()));
    let start = || {
        flow(&["start", "mini"]);
        wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running")
    };
    let finish = |f: serde_json::Value| {
        flow(&["done", &f["status"]["run"].to_string()]);
        wait_flow(&l, &id, |f| f["status"]["state"] == "done");
        std::fs::read_to_string(l.core.dir.join("review.prompt")).unwrap()
    };
    const UNSURE: &str = "どれのための変更かは記録に無く";
    // 始めたときに1枚なら、あとから足されても変わらない
    let f = start();
    ok(&l.cli(&["ticket", "give", &b, "--to", &id, "--why", "x"]));
    let p = finish(f);
    assert!(p.contains("> Alpha") && !p.contains("Beta") && !p.contains(UNSURE), "{p}");
    // 2枚で始めたら、途中で片方を済ませても、両方を渡す(タスクの説明は Alpha の写しなので、足さない)
    let f = start();
    ok(&l.cli(&["ticket", "done", &a]));
    let p = finish(f);
    assert!(p.contains(UNSURE) && p.contains("候補 1:\n> Alpha") && p.contains("候補 2:\n> Beta"), "{p}");
    assert!(!p.contains("候補 3"), "{p}");
    // 済んだ Alpha の写しは、もう候補にしない。始める前に担当が無ければ、足されたものだけを目的と決めつけない
    let c = add("Gamma");
    ok(&l.cli(&["ticket", "give", &c, "--to", &id, "--why", "x"]));
    let p = finish(start());
    assert!(!p.contains("Alpha") && p.contains("候補 1:\n> Beta") && p.contains("候補 2:\n> Gamma"), "{p}");
    ok(&l.cli(&["ticket", "done", &b]));
    ok(&l.cli(&["ticket", "done", &c]));
    let f = start();
    let d = add("Delta");
    ok(&l.cli(&["ticket", "give", &d, "--to", &id, "--why", "x"]));
    let p = finish(f);
    assert!(p.contains("候補 1:\n> Alpha") && p.contains("候補 2:\n> Delta") && !p.contains("候補 3"), "{p}");
}

#[test]
fn script_steps_wait_in_the_heavy_queue() {
    use crate::queue::{queue_run, wait_queue};
    let l = Launcher::new();
    // 段の中から `queue run` を呼んでも、自分を待って止まらない
    let script = format!("{} queue run -- echo ran", env!("CARGO_BIN_EXE_garenne"));
    let (id, lead, slot) = flow_task(&l, &script);
    let flow = |args: &[&str]| {
        ok(&l.cli_as(Some(&lead), &[&["task", "flow"][..], args, &["--task", &id]].concat()));
    };
    let shown = format!("sh -c '{script}'");
    let mut first = queue_run(&l, None, &["--", "sleep", "603"]);
    wait_queue(&l, &["sleep 603"], &[]);
    // 待つあいだにやめたら、列から外れる
    flow(&["start", "mini"]);
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    commit(&slot, "a.txt");
    flow(&["done", "1"]);
    wait_queue(&l, &["sleep 603"], &[&shown]);
    assert!(ok(&l.cli(&["queue"])).contains("タスク「流れ」"));
    flow(&["stop"]);
    wait_queue(&l, &["sleep 603"], &[]);
    // 枠が空いたら流れて、終わったら枠を返す
    flow(&["start", "mini"]);
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    let n = f["runs"].as_array().unwrap().last().unwrap()["n"].to_string();
    flow(&["done", &n]);
    wait_queue(&l, &["sleep 603"], &[&shown]);
    // 待つあいだに worktree が変わったら、流さずに聞く
    commit(&slot, "b.txt");
    first.kill().unwrap();
    first.wait().unwrap();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking");
    assert!(f["status"].to_string().contains("順番を待つあいだに"), "{f}");
    // 落ちた回数には数えない
    assert_eq!(f["runs"].as_array().unwrap().last().unwrap()["result"], "void", "{f}");
    flow(&["retry"]);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(f["runs"].as_array().unwrap().last().unwrap()["result"], "passed", "{f}");
    wait_queue(&l, &[], &[]);
}

/// 方針の検査を順に流し、落ちたところで止めて直しに戻る。検査が無ければ、飛ばしたと記録して進む
#[test]
fn checks_come_from_the_policy() {
    let l = Launcher::new();
    let (id, lead, slot) =
        task_with(&l, "id = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\non_fail = \"impl\"\n");
    let conf = std::fs::canonicalize(&l.core.dir).unwrap().join("config/garenne/policy.toml");
    let all = "[[rule]]\npaths = [\"**\"]\nchecks = [\"echo one\", \"test ! -e bad\", \"echo 'it is' three\"]\n\
               [[rule]]\npaths = [\"*\"]\nchecks = [\"echo one\"]\n";
    std::fs::write(&conf, all).unwrap();
    commit(&slot, "bad");
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    let done = |n: &str| ok(&l.cli_as(Some(&lead), &["task", "flow", "done", n, "--task", &id]));
    let waiting = |n: u64| wait_flow(&l, &id, |f| f["status"]["state"] == "running" && f["status"]["run"] == n);
    waiting(1);
    done("1");
    let f = waiting(3);
    assert_eq!((&f["at"], &f["runs"][1]["result"]), (&"impl".into(), &"failed".into()));
    // どれが落ちたかを、質問に出せるように残す
    assert_eq!(f["runs"][1]["note"], "3つの検査のうち、2つ目が落ちた(終了コード 1)");
    let log = ok(&l.cli_as(Some(&lead), &["task", "flow", "log", "2", "--task", &id]));
    assert!(log.contains("$ echo one\none\n$ test ! -e bad") && !log.contains("three"), "{log}");
    git_in(&slot, &["rm", "--quiet", "bad"]);
    commit(&slot, "good");
    done("3");
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(f["runs"][3]["result"], "passed");
    let log = ok(&l.cli_as(Some(&lead), &["task", "flow", "log", "4", "--task", &id]));
    assert_eq!((log.matches("$ echo one").count(), log.contains("it is three")), (1, true), "{log}");

    std::fs::write(&conf, "").unwrap();
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    waiting(5);
    done("5");
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(f["runs"][1]["result"], "skipped");
}

/// GitHub の振り:PR を1つ持ち、頼まれたことを `gh.calls` に残す。`ci` と `head` のファイルで、CI と PR の head を決める。
/// `ci.ready` があれば、下書きを外したときに `ci` になる。
/// `ci` の終わりに `#UNKNOWN` を付けると、マージできるかを GitHub がまだ調べている(1つのファイルなので、[`swap_ci`] で同時に替わる)
fn fake_github(l: &Launcher, slot: &Path) -> PathBuf {
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let origin = dir.join("origin.git");
    git_in(slot, &["config", &format!("url.{}.insteadOf", origin.display()), "https://github.com/me/proj"]);
    git_in(slot, &["remote", "set-url", "origin", "https://github.com/me/proj"]);
    for (f, text) in [("owner", "me"), ("state", "OPEN"), ("ci", ""), ("no", "7")] {
        std::fs::write(dir.join(f), text).unwrap();
    }
    let script = r#"#!/bin/sh
cd 'DIR'
echo "$1 $2 $3 $4" >> gh.calls
branch=$(cat branch)
[ -e head ] && head=$(cat head) || head=$(git -C origin.git rev-parse --verify --quiet "refs/heads/$branch")
state=$(cat state)
case "$1 $2" in
'api user') cat owner;;
'pr list') [ -e made ] && echo "[{\"url\":\"https://github.com/me/proj/pull/$(cat no)\",\"state\":\"$state\",\"headRefOid\":\"$head\",\"baseRefName\":\"main\",\"isCrossRepository\":false,\"isDraft\":$([ -e draft ] && echo true || echo false)}]" || echo '[]';;
'pr create') while [ -e making ]; do sleep 0.02; done; case "$*" in *--draft*) [ -e nodraft ] && { touch refused; echo 'Draft pull requests are not supported in this repository.' >&2; exit 1; };; esac; for a in "$@"; do last=$a; echo "$a" >> made; done; cat "$last" >> made; case "$*" in *--draft*) touch draft;; esac; echo https://github.com/me/proj/pull/$(cat no);;
'pr ready') case "$*" in *--undo*) touch undo-asked; while [ -e undoing ]; do sleep 0.02; done; [ -e nodraft ] && { echo 'Draft pull requests are not supported in this repository.' >&2; exit 1; }; touch draft;; *) [ -e ci.ready ] && mv ci.ready ci; rm -f draft; echo "$*" >> readied;; esac;;
'pr view') echo "{\"url\":\"https://github.com/me/proj/pull/$(cat no)\",\"state\":\"$state\",\"headRefOid\":\"$head\"}";;
'api graphql') [ -p look ] && cat look > /dev/null; ci=$(cat ci); can=CLEAN; case "$ci" in *'#UNKNOWN') can=UNKNOWN; ci=${ci%'#UNKNOWN'};; esac; echo "{\"data\":{\"repository\":{\"pullRequest\":{\"state\":\"$state\",\"headRefOid\":\"$head\",\"baseRefName\":\"main\",\"isDraft\":$([ -e draft ] && echo true || echo false),\"mergeable\":\"MERGEABLE\",\"mergeStateStatus\":\"$([ -e blocked ] && echo BLOCKED || echo $can)\",\"isMergeQueueEnabled\":$([ -e queue ] && echo true || echo false),\"commits\":{\"nodes\":[{\"commit\":{\"oid\":\"$head\",\"checkSuites\":{\"pageInfo\":{\"hasNextPage\":false},\"nodes\":[]},\"statusCheckRollup\":{\"contexts\":{\"pageInfo\":{\"hasNextPage\":false},\"nodes\":[$ci]}}}}]}}}}}";;
'pr merge') echo "$*" >> merges; while [ -e hold ]; do sleep 0.02; done; [ -e refuse ] && { echo 'no' >&2; exit 1; }; echo MERGED > state;;
'api repos/me/proj/issues/2') echo open;;
'api repos/me/proj/pulls/7') echo "{\"head\":{\"sha\":\"$head\",\"ref\":\"$branch\",\"repo\":{\"full_name\":\"me/proj\"}},\"base\":{\"ref\":\"$(cat base 2>/dev/null || echo main)\",\"repo\":{\"default_branch\":\"main\",\"full_name\":\"me/proj\"}}}";;
'api repos/me/proj/pulls/7/update-branch') echo "$*" >> updates; [ -e clash ] && { echo 'gh: merge conflict between base and head (HTTP 422)' >&2; exit 1; }; [ -e down ] && { rm down; echo 'gh: rate limit (HTTP 403)' >&2; exit 1; }; echo '{}';;
'api repos/me/proj/issues/2/comments'*) if [ "$5" = -X ]; then f=$(echo "$8" | sed 's/^body=@//'); cat "$f" >> comments; echo posted; elif [ -e comments ]; then echo '{"body":"'"$(head -1 comments)"'","html_url":"there","login":"me"}'; fi;;
*) echo "知らない頼み: $*" >&2; exit 1;;
esac
"#;
    std::fs::write(dir.join("gh"), script.replace("DIR", dir.to_str().unwrap())).unwrap();
    std::fs::write(dir.join("branch"), git_in(slot, &["branch", "--show-current"])).unwrap();
    dir
}

fn ci(status: &str, conclusion: &str) -> String {
    format!(
        r#"{{"__typename":"CheckRun","name":"nix","status":"{status}","conclusion":"{conclusion}","isRequired":false}}"#
    )
}

/// CI の結果とマージできるかを、1度に替える。動いている途中の `gh` は、替える前か後のどちらかだけを読む
fn swap_ci(dir: impl AsRef<Path>, text: impl AsRef<str>) {
    swap(&dir, dir.as_ref().join("ci"), text);
}

const PR_STEPS: &str = "id = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\non_fail = \"impl\"\n\
    [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
    [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\", \"checks\"]\non_fail = \"impl\"\n";

const FAST: &[(&str, &str)] =
    &[("GARENNE_GATE_POLL_MS", "50"), ("GARENNE_GATE_GRACE_MS", "300"), ("GARENNE_TASK_POLL_MS", "200")];

/// 本体を殺して、同じ間隔で立て直す
fn restart_fast(l: &mut Launcher) {
    l.crash();
    let mut c = garenne();
    c.envs(FAST.iter().copied());
    l.core.child = Launcher::serve(c, &l.core.dir);
    wait_sock(&l.core.sock());
}

/// PR を出し、CI を待ち、落ちたら直しに戻り、今の head で全部通ったら関門を通る
#[test]
fn a_pr_is_opened_and_waits_at_the_gate_for_its_head() {
    let l = Launcher::with_env(FAST);
    let (id, lead, slot) = task_with(&l, PR_STEPS);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let done = |n: &str| ok(&run(&["task", "flow", "done", n, "--task", &id]));
    let calls = || std::fs::read_to_string(dir.join("gh.calls")).unwrap_or_default();
    let turn = |n: u64| wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
    let asking = |step: &str| {
        wait_flow(&l, &id, |f| f["at"] == step && f["status"]["state"] == "asking" && f["status"]["told"] == true)
    };
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    turn(1);
    done("1");

    // 題と本文は本体が作らない。無ければ、push もせずに聞く
    let f = asking("open-pr");
    assert!(f["status"]["reason"].as_str().unwrap().contains("task pr plan"), "{f}");
    assert!(!git_in(&slot, &["ls-remote", "origin"]).contains("refs/heads/") || !dir.join("made").exists());
    let body = dir.join("body.md");
    std::fs::write(&body, "本文 `x`\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題 $x", "--body-file", body.to_str().unwrap(), "--task", &id]));

    // 持ち主が違えば、push の前に人に聞く
    std::fs::write(dir.join("owner"), "someone").unwrap();
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "push" && f["status"]["told"] == true);
    assert!(!git_in(&slot, &["ls-remote", "origin"]).contains("merge") && !calls().contains("pr create"), "{f}");
    let ask = format!("{id}/flow-{}", f["asked"]);
    assert!(!run(&["answer", &ask, "allow"]).status.success());
    // 許せるのは人だけなので、人の番だと見せる
    let asks: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    assert!(asks[0]["id"] == ask.as_str() && asks[0]["stuck"] == true, "{asks}");
    // 許しを待つものも、文を書くのを待ってから出すので、書くよう頼む
    assert!(ok(&l.cli_as(Some(&lead), &["inbox"])).contains(&format!("garenne task word {ask}")));
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    ok(&run(&["answer", &ask, "allow", "--human", "出して"]));

    // 書いたとおりの題と本文で出し、CI を待つ
    let waiting = |on: &str| {
        wait_flow(&l, &id, |f| {
            let w = f["runs"].as_array().and_then(|r| r.last()?["waits"].as_array()?.last().cloned());
            w.is_some_and(|w| w["on"] == on && w["at_ms"].as_u64() > Some(0))
        })
    };
    waiting("CI(nix)");
    let made = std::fs::read_to_string(dir.join("made")).unwrap();
    assert!(
        made.contains("github.com/me/proj") && made.contains("--title=題 $x") && made.ends_with("本文 `x`\n"),
        "{made}"
    );
    assert!(ok(&l.cli(&["task", "show", &id])).contains("CI(nix)を待っている"));
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "open");

    // CI が落ちたら、わけを添えて直しに戻る
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert_eq!(f["failures"]["gate"], 1);
    assert_eq!(f["pr"], "https://github.com/me/proj/pull/7");
    let runs = f["runs"].as_array().unwrap();
    assert!(runs[runs.len() - 2]["note"].as_str().unwrap().contains("CI が落ちた: nix"), "{f}");
    commit(&slot, "b.txt");
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    done(&f["status"]["run"].to_string());

    // もうある PR に push し、作り直さない。待つあいだに PR の head が動いたら、数えずに直しに戻る
    waiting("CI(nix)");
    assert_eq!(calls().matches("pr create").count(), 1);
    std::fs::write(dir.join("head"), "0123456789").unwrap();
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    let f = wait_flow(&l, &id, |f| {
        f["at"] == "impl" && f["status"]["state"] == "running" || f["status"]["state"] == "done"
    });
    assert_eq!((&f["at"], &f["failures"]["gate"]), (&"impl".into(), &1.into()), "{f}");
    std::fs::remove_file(dir.join("head")).unwrap();
    done(&f["status"]["run"].to_string());
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(f["runs"].as_array().unwrap().last().unwrap()["result"], "passed");
}

/// PR を下書きで出し、その CI が通ってから先へ進み、下書きを外して関門を待つ。直しに戻ったら、下書きに戻してから出し直す
#[test]
fn a_draft_is_lifted_only_after_its_ci() {
    let l = Launcher::with_env(FAST);
    let steps = "id = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"draft-ci\"\nkind = \"script\"\nbuiltin = \"draft-ci\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\"]\non_fail = \"impl\"\n";
    let (id, lead, slot) = task_with(&l, steps);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let draft = || dir.join("draft").exists();
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    let done = |f: &serde_json::Value| {
        ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    };
    let implement = || wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    let waiting = |step: &str| {
        wait_flow(&l, &id, |f| {
            f["at"] == step
                && f["runs"].as_array().and_then(|r| r.last()?["waits"].as_array()?.last().cloned()).is_some()
        })
    };
    done(&implement());
    waiting("draft-ci");
    assert!(draft() && std::fs::read_to_string(dir.join("made")).unwrap().contains("--draft"));
    // 下書きの CI が通ったら、下書きを外す。CI は始まり直す(通ったままだと、落とす前に関門を過ぎて、終わってしまう)
    std::fs::write(dir.join("ci.ready"), ci("IN_PROGRESS", "")).unwrap();
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    wait_flow(&l, &id, |f| f["at"] == "gate");
    assert!(!draft() && dir.join("readied").exists());
    // 関門で落ちて直したら、下書きに戻して出し直す
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    let f = implement();
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    commit(&slot, "b.txt");
    done(&f);
    waiting("draft-ci");
    assert!(draft());
    // 下書きを使えないリポジトリなら、ふつうの PR のまま出し直す
    std::fs::remove_file(dir.join("draft")).unwrap();
    std::fs::write(dir.join("nodraft"), "").unwrap();
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    let f = implement();
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    commit(&slot, "c.txt");
    done(&f);
    waiting("draft-ci");
    assert!(!draft());
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert!(!draft());
}

/// 実機チェックで止まっているあいだに直したら、前の commit の CI を頼りに動かし始めず、直しに戻って出し直す。下書きを使えない
/// リポジトリでも、ふつうの PR で同じように進む
#[test]
fn verifying_waits_for_the_ci_of_what_it_runs() {
    let l = Launcher::with_env(FAST);
    let steps = format!(
        "id = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"draft-ci\"\nkind = \"script\"\nbuiltin = \"draft-ci\"\non_fail = \"impl\"\n\
        [[step]]\n{VERIFY}\
        [[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\"]\non_fail = \"impl\"\n"
    );
    let (id, lead, slot) = task_with(&l, &steps);
    let dir = fake_github(&l, &slot);
    std::fs::write(dir.join("nodraft"), "").unwrap();
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    verify_policy(&l, "verify.md");
    answer_verify(&l, "", &[(1, "unverified", &[])]);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    commit(&slot, "verify.md");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    let implement = || wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    let done = |f: &serde_json::Value| {
        ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    };
    done(&implement());
    wait_flow(&l, &id, |f| f["at"] == "ver" && f["status"]["state"] == "asking");
    assert!(dir.join("refused").exists() && !dir.join("draft").exists());
    // 直してから、同じ段をやり直す
    commit(&slot, "b.txt");
    answer_verify(&l, "", &[(1, "passed", &[])]);
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let f = implement();
    let last = f["runs"].as_array().unwrap().iter().rev().find(|r| r["step"] == "ver").unwrap();
    assert!(last["result"] == "void" && last["verify"].is_null(), "{f}");
    assert!(last["note"].as_str().unwrap().contains("CI がまだ通っていない"), "{f}");
}

/// 下書きに戻しているあいだにやめたら、直したものを push しない
#[test]
fn stopping_while_going_back_to_a_draft_does_not_push() {
    let l = Launcher::with_env(FAST);
    let steps = "id = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\"]\non_fail = \"impl\"\n";
    let (id, lead, slot) = task_with(&l, steps);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    // 下書きを外すと、CI が始まり直す。通ったままだと、落とす前に関門を過ぎて、終わってしまう
    std::fs::write(dir.join("ci.ready"), ci("IN_PROGRESS", "")).unwrap();
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    wait_flow(&l, &id, |f| f["at"] == "gate");
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    let pushed = || {
        let out = git_in(&slot, &["ls-remote", "origin"]);
        out.lines().filter(|l| !l.ends_with("HEAD")).map(String::from).collect::<Vec<_>>()
    };
    let before = pushed();
    assert!(!before.is_empty());
    std::fs::write(dir.join("undoing"), "").unwrap();
    commit(&slot, "b.txt");
    ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !dir.join("undo-asked").exists() {
        assert!(std::time::Instant::now() < until, "下書きに戻そうとしない");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ok(&run(&["task", "flow", "stop", "--task", &id]));
    std::fs::remove_file(dir.join("undoing")).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(pushed(), before);
}

/// 方針が GitHub で見るとした検査は、必須でなくても、下書きで通るまで先に進まない
#[test]
fn a_draft_does_not_go_on_without_the_checks_left_to_github() {
    let l = Launcher::with_env(FAST);
    let steps = "id = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"draft-ci\"\nkind = \"script\"\nbuiltin = \"draft-ci\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\"]\non_fail = \"impl\"\n";
    let (id, lead, slot) = task_with(&l, steps);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let conf = dir.join("config/garenne/policy.toml");
    std::fs::write(&conf, "[[rule]]\npaths = [\"**\"]\nci = [\"test\", \"mac\"]\n").unwrap();
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    let green = ci("COMPLETED", "SUCCESS");
    let test = |conclusion: &str| {
        let both = format!("{green},{}", ci("COMPLETED", conclusion).replace("nix", "test"));
        swap_ci(&dir, both);
    };
    // 必須の検査は通ったが、方針に書いたものが1つも無い
    swap_ci(&dir, &green);
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == 1);
    ok(&run(&["task", "flow", "done", "1", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "draft-ci" && f["status"]["state"] == "asking");
    assert!(f["status"]["reason"].as_str().unwrap().contains("「test」が、PR に無い"), "{f}");
    // GitHub が飛ばした
    test("SKIPPED");
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let asked = f["asked"].clone();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["asked"] != asked);
    assert!(f["at"] == "draft-ci" && f["status"]["reason"].as_str().unwrap().contains("飛ばした"), "{f}");
    // 落ちた
    test("FAILURE");
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert!(dir.join("draft").exists() && !dir.join("readied").exists());
    // 1つ通れば、下書きで流さないものがあっても進む。それは関門が止める
    test("SUCCESS");
    commit(&slot, "b.txt");
    ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "gate" && f["status"]["state"] == "asking");
    assert!(f["status"]["reason"].as_str().unwrap().contains("「mac」が、PR に無い"), "{f}");
    assert!(dir.join("readied").exists());
}

/// 方針が GitHub で見るとした検査は、手元で流さず、関門が、今の head で本当に通ったのを見るまで通さない
#[test]
fn checks_left_to_github_are_seen_at_the_gate() {
    let l = Launcher::with_env(FAST);
    let (id, lead, slot) = task_with(&l, PR_STEPS);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    let conf = dir.join("config/garenne/policy.toml");
    std::fs::write(&conf, "[[rule]]\npaths = [\"**\"]\nci = [\"test\"]\n").unwrap();
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    ok(&run(&["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    // CI が1つも無い。「CI なしで進めるか」でなく、方針に書いた名前のものが無いと言う(よいと答えても進めないので)
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == 1);
    ok(&run(&["task", "flow", "done", "1", "--task", &id]));
    let asking = || wait_flow(&l, &id, |f| f["at"] == "gate" && f["status"]["state"] == "asking");
    let f = asking();
    assert!(f["status"]["reason"].as_str().unwrap().contains("「test」が、PR に無い"), "{f}");
    assert!(f["status"]["consent"].is_null(), "{f}");
    // ほかの検査は通ったが、方針に書いた名前のものが無い。GitHub も同じ検査を待ってマージを止めているが、待ち続けずに言う
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    std::fs::write(dir.join("blocked"), "").unwrap();
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let asked = f["asked"].clone();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["asked"] != asked);
    assert!(f["status"]["reason"].as_str().unwrap().contains("「test」が、PR に無い"), "{f}");
    let checks = f["runs"].as_array().unwrap().iter().find(|r| r["step"] == "checks").unwrap();
    assert_eq!((&checks["result"], &checks["on_ci"][0]), (&"skipped".into(), &"test".into()), "{f}");
    assert!(ok(&l.cli(&["task", "show", &id])).contains("GitHub で見る"));
    std::fs::remove_file(dir.join("blocked")).unwrap();
    // GitHub が飛ばしたものは、通ったと数えない
    let test = |status: &str, conclusion: &str| {
        let both = format!("{},{}", ci("COMPLETED", "SUCCESS"), ci(status, conclusion).replace("nix", "test"));
        swap_ci(&dir, both);
    };
    test("COMPLETED", "SKIPPED");
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let asked = f["asked"].clone();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["asked"] != asked);
    assert!(f["status"]["reason"].as_str().unwrap().contains("飛ばした"), "{f}");
    // 方針から名前が消えたら、見たことにせず、検査の段からやり直す
    std::fs::write(&conf, "").unwrap();
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    std::fs::write(&conf, "[[rule]]\npaths = [\"**\"]\nci = [\"test\"]\n").unwrap();
    // 本当に通れば、関門を通る
    test("COMPLETED", "SUCCESS");
    ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    // 手元で流す検査が別にあっても、GitHub で見る分は隠れない。方針から消えたら、同じくやり直す
    std::fs::write(&conf, "[[rule]]\npaths = [\"**\"]\nchecks = [\"true\"]\nci = [\"test\"]\n").unwrap();
    test("COMPLETED", "SKIPPED");
    commit(&slot, "b.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&run(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    asking();
    assert!(ok(&l.cli(&["task", "show", &id])).contains("GitHub でも見る"));
    std::fs::write(&conf, "[[rule]]\npaths = [\"**\"]\nchecks = [\"true\"]\n").unwrap();
    ok(&run(&["task", "flow", "retry", "--task", &id]));
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
}

/// GitHub の結果を見る段が無いワークフローでは、見ないまま済んだことにしない
#[test]
fn checks_left_to_github_need_someone_to_see_them() {
    let l = Launcher::with_env(FAST);
    // 下書きの CI を待つ段は、方針に書いた名前を見ない
    let steps = "id = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\n\
        [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"draft-ci\"\nkind = \"script\"\nbuiltin = \"draft-ci\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\non_fail = \"impl\"\n";
    let (id, lead, slot) = task_with(&l, steps);
    let conf = fake_github(&l, &slot).join("config/garenne/policy.toml");
    // 手元で流す検査が別にあっても同じ
    for (n, more) in [(1, ""), (3, "checks = [\"true\"]\n")] {
        std::fs::write(&conf, format!("[[rule]]\npaths = [\"**\"]\nci = [\"test\"]\n{more}")).unwrap();
        commit(&slot, &format!("{n}.txt"));
        ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
        wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
        ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &n.to_string(), "--task", &id]));
        let f = wait_flow(&l, &id, |f| f["at"] == "checks" && f["status"]["state"] == "asking");
        assert!(f["status"]["reason"].as_str().unwrap().contains("このワークフローは見ない"), "{f}");
        ok(&l.cli_as(Some(&lead), &["task", "flow", "stop", "--task", &id]));
    }
}

/// 方針が求める承認は、人が自分で答えたときだけ効く。待つあいだに手でマージされたら、答えを待たずに終わる
#[test]
fn approval_at_the_gate_is_only_taken_from_the_human() {
    let mut l = Launcher::with_env(FAST);
    let (id, lead, slot) = task_with(&l, PR_STEPS);
    let dir = fake_github(&l, &slot);
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    let file = |f: &str| {
        std::fs::create_dir_all(slot.join(".garenne")).unwrap();
        commit(&slot, f);
    };
    let start = |l: &Launcher| {
        ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
        let f = wait_flow(l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
        ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
        wait_flow(l, &id, |f| f["status"]["consent"] == "policy" && f["status"]["told"] == true)
    };
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "題", "--body-file", body.to_str().unwrap(), "--task", &id]));
    file(".garenne/x");
    let f = start(&l);
    let ask = format!("{id}/flow-{}", f["asked"]);
    let no = l.cli_as(Some(&lead), &["answer", &ask, "allow", "--human", "承認する"]);
    assert!(!no.status.success() && String::from_utf8_lossy(&no.stderr).contains("自分で答える"), "{no:?}");
    // 本体が落ちても、待ち続ける
    restart_fast(&mut l);
    assert_eq!(task_json(&l, &id)["flow"]["status"]["consent"], "policy");
    ok(&l.cli(&["answer", &ask, "allow"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");

    // 次の commit には、前の承認は効かない
    file(".garenne/y");
    start(&l);
    // 手でマージした人が、直しを足していても
    std::fs::write(dir.join("head"), "0123456789").unwrap();
    std::fs::write(dir.join("state"), "MERGED").unwrap();
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert!(f["runs"].as_array().unwrap().last().unwrap()["note"].as_str().unwrap().contains("もうマージ"), "{f}");
}

/// CI が上限まで落ちても、関門は済んだことにできない(方針の承認まで飛ばさないように)。別のブランチから始めたタスクでは、
/// そのブランチの分の承認も求める。答えを待つあいだに手でマージされたら終わる
#[test]
fn the_gate_cannot_be_waived_and_sees_all_of_the_pr() {
    let l = Launcher::with_env(FAST);
    let steps = format!("{PR_STEPS}max_failures = 1\n");
    let (_, _, first) = task_with(&l, &steps);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(first.join(".garenne")).unwrap();
    commit(&first, ".garenne/x");
    git_in(&first, &["push", "--quiet", "origin", "HEAD:refs/heads/other"]);
    let repo = dir.join("proj");
    let id =
        ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "--base", "other", "続き"])).trim().to_string();
    let t = task_json(&l, &id);
    let (lead, slot) = (t["lead"].as_str().unwrap().to_string(), PathBuf::from(t["worktree"].as_str().unwrap()));
    fake_github(&l, &slot);
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    std::fs::write(dir.join("body.md"), "本文\n").unwrap();
    let run = |args: &[&str]| l.cli_as(Some(&lead), args);
    ok(&run(&["task", "pr", "plan", "題", "--body-file", dir.join("body.md").to_str().unwrap(), "--task", &id]));
    commit(&slot, "a.txt");
    ok(&run(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    ok(&run(&["task", "flow", "done", "1", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["limit"] == true && f["status"]["told"] == true);
    let ask = format!("{id}/flow-{}", f["asked"]);
    assert!(!run(&["answer", &ask, "proceed", "--human", "進めて"]).status.success());

    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    ok(&run(&["answer", &ask, "retry", "--human", "もう一度"]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "policy");
    assert!(f["status"]["reason"].as_str().unwrap().contains(".garenne/x"), "{f}");

    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    ok(&run(&["answer", &format!("{id}/flow-{}", f["asked"]), "retry", "--human", "もう一度"]));
    wait_flow(&l, &id, |f| f["status"]["limit"] == true);
    std::fs::write(dir.join("state"), "MERGED").unwrap();
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 関門からマージ、小さい指摘までの段。レビューは、いつも小さい指摘を1つ返す
fn merge_task(l: &Launcher, setting: &str) -> (String, String, PathBuf) {
    merge_task_after(l, setting, |_, _| {})
}

/// `before` は、ワークフローを始める前にすること(タスクとリード)
fn merge_task_after(l: &Launcher, setting: &str, before: impl Fn(&str, &str)) -> (String, String, PathBuf) {
    let steps = format!(
        "id = \"review\"\nkind = \"review\"\ntier = \"light\"\non_fail = \"impl\"\n\
         [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
         [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\", \"review\"]\non_fail = \"impl\"\n\
         [[step]]\nid = \"merge\"\nkind = \"script\"\nbuiltin = \"merge\"\non_fail = \"impl\"\n\
         [[step]]\nid = \"nits\"\nkind = \"script\"\nbuiltin = \"nits\"\n"
    );
    let (id, lead, slot) = task_with(l, &steps);
    let dir = fake_github(l, &slot);
    answer_review(l, &[("nit", "@me 細かい")]);
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    std::fs::write(dir.join("body.md"), "本文\n").unwrap();
    std::fs::write(dir.join("config/garenne/merge.toml"), setting).unwrap();
    let run = |args: &[&str]| ok(&l.cli_as(Some(&lead), args));
    run(&["task", "pr", "plan", "題", "--body-file", dir.join("body.md").to_str().unwrap(), "--task", &id]);
    commit(&slot, "a.txt");
    before(&id, &lead);
    run(&["task", "flow", "start", "mini", "--task", &id]);
    wait_flow(l, &id, |f| f["status"]["run"] == 1);
    run(&["task", "flow", "done", "1", "--task", &id]);
    (id, lead, dir)
}

fn lines(p: PathBuf) -> usize {
    std::fs::read_to_string(p).map_or(0, |s| s.lines().count())
}

const AUTO: &str = "[repo.\"me/proj\"]\nmerge = \"auto\"\nnits = 2\n";

/// マージしてよいかを聞いたら、人がよいと答える
fn allow_merge(l: &Launcher, id: &str) {
    let f = wait_flow(l, id, |f| f["status"]["consent"] == "merge");
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
}

/// 人が、画面で、言葉を添えずに選ぶ
fn pick_on_screen(l: &Launcher, ask: &str, choice: &str) {
    let r = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "answer", "ask": ask, "choice": choice}));
    assert_eq!(r["ok"], true, "{r}");
}

/// 任せる範囲の表と merge.toml を、どちらも「聞かずに進める」にしても、人がよいと言うまで、本体はマージを頼まない。窓口もリードも、
/// 人の言葉なしでは決められない(だれが伝えられるかの場合分けは access.rs、許しの作り方は permit.rs の試験)
#[test]
fn only_the_human_lets_a_merge_through() {
    let l = Launcher::with_env(FAST);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (id, lead, dir) = merge_task_after(&l, AUTO, |_, _| {
        let dir = std::fs::canonicalize(&l.core.dir).unwrap();
        std::fs::write(dir.join("config/garenne/scope.toml"), "[all]\nmerge = \"go\"\nmerge_other = \"go\"\n").unwrap();
        let v: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["scope", "--json"]))).unwrap();
        ok(&l.cli(&["scope", "accept", v["pending"]["mark"].as_str().unwrap()]));
    });
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    let ask = format!("{id}/flow-{}", f["asked"]);
    for who in [&desk, &lead] {
        assert!(!l.cli_as(Some(who), &["answer", &ask, "allow"]).status.success());
    }
    // やり直しても同じ
    ok(&l.cli_as(Some(&lead), &["answer", &ask, "retry"]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge" && f["asked"].as_u64() > Some(1));
    assert_eq!(lines(dir.join("merges")), 0);
    ok(&l.cli_as(Some(&desk), &["answer", &format!("{id}/flow-{}", f["asked"]), "allow", "--human", "入れて"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
}

/// 人がよいと言ったあとで、マージの前に口を出したら、前の許しではマージしない。質問には、前に答えたことと、ふつうのマージと
/// 違うところを出す
#[test]
fn a_later_word_takes_the_consent_back() {
    let l = Launcher::with_env(FAST);
    let (id, lead, dir) = merge_task(&l, "");
    // 許したあとの確かめが終わらないようにして、そのあいだにやめる
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    swap_ci(&dir, ci("COMPLETED", "FAILURE").replace("nix", "lint") + "," + &ci("IN_PROGRESS", ""));
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    let why = f["status"]["reason"].as_str().unwrap();
    assert!(why.contains("人が「ワークフローをやめる」と答えた") && why.contains("小さい指摘 1 件"), "{why}");
    assert_eq!(lines(dir.join("merges")), 0);
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert!(task_json(&l, &id)["refused_merge"].is_null());
}

/// マージしてよいと答えたあと、CI を待つあいだに人が何かしたら、前の許しではマージせず、もう一度聞く
/// (何をしたら取り消すかの場合分けは recall.rs の試験。ここは、質問への答えとチケットの頼みの、2つのつなぎを見る)
#[test]
fn what_the_human_does_while_waiting_takes_the_consent_back() {
    for what in ["ほかの仕事のタスクリードの質問に答えた", "チケットを取りやめた"] {
        let l = Launcher::with_env(FAST);
        let ticket = std::cell::RefCell::new(String::new());
        let (id, _, dir) = merge_task_after(&l, "", |id, _| {
            let slot = task_json(&l, id)["worktree"].as_str().unwrap().to_string();
            let t = ok(&l.cli_at(Path::new(&slot), None, &["ticket", "add", "題"], &[]));
            *ticket.borrow_mut() = t.split_whitespace().find(|w| w.starts_with("tk-")).unwrap().to_string();
            ok(&l.cli(&["ticket", "give", &ticket.borrow(), "--to", id, "--why", "x"]));
        });
        let ticket = ticket.into_inner();
        let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
        let ask = [
            "ask",
            "このままマージしてよいですか",
            "--option",
            "よい",
            "よいになる",
            "--option",
            "まだマージしない",
            "まだマージしないになる",
            "--background",
            "x",
        ];
        swap_ci(&dir, ci("IN_PROGRESS", ""));
        ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
        wait_flow(&l, &id, |f| f["at"] == "merge" && f["status"]["state"] == "running");
        if what == "チケットを取りやめた" {
            ok(&l.cli(&["ticket", "cancel", &ticket]));
        } else {
            // どの仕事のことかは、本体には分からない
            let repo = task_json(&l, &id)["repo"].as_str().unwrap().to_string();
            let other = ok(&l.cli(&["task", "new", "--cwd", &repo, "別の仕事"])).trim().to_string();
            let lead = task_json(&l, &other)["lead"].as_str().unwrap().to_string();
            pick_on_screen(&l, ok(&l.cli_as(Some(&lead), &ask)).trim(), "2");
        }
        swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
        let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge" && f["asked"].as_u64() > Some(1));
        let why = f["status"]["reason"].as_str().unwrap();
        assert!(why.contains("そのあと、まだマージしてよいとは言っていない"), "{what}: {why}");
        assert_eq!(lines(dir.join("merges")), 0, "{what}");
    }
}

/// チケットを取りやめた直後、取り消しを書く前に本体が落ちても、立て直したあとに前の許しではマージしない
#[test]
fn a_cancel_is_not_lost_when_the_core_dies_right_after_it() {
    let mut l = Launcher::with_env(FAST);
    let ticket = std::cell::RefCell::new(String::new());
    let (id, _, dir) = merge_task_after(&l, "", |id, _| {
        let slot = task_json(&l, id)["worktree"].as_str().unwrap().to_string();
        let t = ok(&l.cli_at(Path::new(&slot), None, &["ticket", "add", "題"], &[]));
        *ticket.borrow_mut() = t.split_whitespace().find(|w| w.starts_with("tk-")).unwrap().to_string();
        ok(&l.cli(&["ticket", "give", &ticket.borrow(), "--to", id, "--why", "x"]));
    });
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["at"] == "merge" && f["status"]["state"] == "running");
    ok(&l.cli(&["ticket", "cancel", &ticket.borrow()]));
    l.crash();
    // 取り消しの行だけを、書く前に落ちた形に戻す
    let log = dir.join("data/tasks").join(&id).join("events.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    let kept: Vec<&str> = text.lines().filter(|l| !l.contains(r#""t":"spoke""#)).collect();
    assert!(kept.len() < text.lines().count(), "{text}");
    std::fs::write(&log, kept.join("\n") + "\n").unwrap();
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    restart_fast(&mut l);
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge" && f["asked"].as_u64() > Some(1));
    assert!(f["status"]["reason"].as_str().unwrap().contains("取りやめた"), "{f}");
    assert_eq!(lines(dir.join("merges")), 0);
    // 見せたあとで、人がよいと言えば進む
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
}

/// 断られた操作では、人の許しは取り消されない
#[test]
fn a_refused_act_keeps_the_consent() {
    let l = Launcher::with_env(FAST);
    let ticket = std::cell::RefCell::new(String::new());
    let (id, lead, dir) = merge_task_after(&l, "", |id, _| {
        let slot = task_json(&l, id)["worktree"].as_str().unwrap().to_string();
        let t = ok(&l.cli_at(Path::new(&slot), None, &["ticket", "add", "題"], &[]));
        *ticket.borrow_mut() = t.split_whitespace().find(|w| w.starts_with("tk-")).unwrap().to_string();
        ok(&l.cli(&["ticket", "give", &ticket.borrow(), "--to", id, "--why", "x"]));
    });
    let ticket = ticket.into_inner();
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    let ask = ["ask", "どちら", "--option", "A", "Aになる", "--option", "B", "Bになる", "--background", "x"];
    let q = ok(&l.cli_as(Some(&lead), &ask)).trim().to_string();
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["at"] == "merge" && f["status"]["state"] == "running");
    for args in [&["ticket", "cancel", &ticket][..], &["answer", &q, "2"], &["answer", &q, "9", "--human", "x"]] {
        assert!(!l.cli_as(Some(&lead), args).status.success(), "{args:?}");
    }
    assert!(task_json(&l, &id)["refused_merge"].is_null());
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
}

/// レビューが「人に聞いたほうがよい」としたわけは、マージの質問に出て、始め直して別の答えが返っても消えない
#[test]
fn what_a_review_raises_reaches_the_human_even_after_a_restart() {
    let l = Launcher::with_env(FAST);
    let answer = |raised: &[&str]| {
        let out = serde_json::json!({"type": "result", "subtype": "success", "is_error": false,
            "structured_output": {"findings": [], "aspects": [], "ask_human": raised}});
        std::fs::write(l.core.dir.join("review.sh"), format!("cat <<'END'\n{out}\nEND\n")).unwrap();
    };
    let (id, lead, _) = merge_task_after(&l, "", |_, _| answer(&["消すと戻せない"]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    // この PR のものと分かっているので、ブランチの名前は添えない
    let why = f["status"]["reason"].as_str().unwrap();
    assert!(why.contains("- 消すと戻せない") && !why.contains("を見たとき"), "{why}");
    answer(&[]);
    ok(&l.cli_as(Some(&lead), &["task", "flow", "stop", "--task", &id]));
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    let why = f["status"]["reason"].as_str().unwrap();
    assert!(why.contains("- 消すと戻せない") && !why.contains("まだ答えていない"), "{why}");
}

/// 承認と一緒にマージも聞く質問にも、マージの質問と同じものを並べる
#[test]
fn approving_and_merging_at_once_shows_the_same_list() {
    let l = Launcher::with_env(FAST);
    let (id, _, dir) = merge_task_after(&l, "", |id, lead| {
        let slot = PathBuf::from(task_json(&l, id)["worktree"].as_str().unwrap());
        std::fs::create_dir_all(slot.join(".github/workflows")).unwrap();
        commit(&slot, ".github/workflows/x.yml");
        let q = ok(&l.cli_as(
            Some(lead),
            &["ask", "どちら", "--option", "A", "Aになる", "--option", "B", "Bになる", "--background", "x"],
        ));
        pick_on_screen(&l, q.trim(), "2");
    });
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "policy");
    let why = f["status"]["reason"].as_str().unwrap();
    for part in ["守りに関わるファイルを変えている: .github/workflows/x.yml", "小さい指摘 1 件", "「どちら」→「B」"]
    {
        assert!(why.contains(part), "{part}: {why}");
    }
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
}

/// 小さい指摘を issue に書くのを、表で人に聞くことにしてあれば、本体が黙って書かない
#[test]
fn nits_are_not_written_when_the_table_says_to_ask() {
    let l = Launcher::with_env(FAST);
    ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let (id, _, _) = merge_task_after(&l, AUTO, |_, _| {
        std::fs::write(dir.join("config/garenne/scope.toml"), "[all]\nnits = \"ask\"\n").unwrap();
        let v: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["scope", "--json"]))).unwrap();
        ok(&l.cli(&["scope", "accept", v["pending"]["mark"].as_str().unwrap()]));
    });
    let f = wait_flow(&l, &id, |f| !f["status"]["consent"].is_null());
    assert!(f["status"]["reason"].as_str().unwrap().contains("書き残されない"), "{f}");
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let last = f["runs"].as_array().unwrap().last().unwrap().clone();
    assert!(last["result"] == "skipped" && last["note"].as_str().unwrap().contains("人に聞くことにしてある"), "{last}");
    assert!(!std::fs::read_to_string(dir.join("gh.calls")).unwrap().contains("comments -f"), "issue に書いた");
}

/// 既定では、マージの前に人に聞く。リードは、人の言葉を伝えて許せない。やめたあとの答えでは動き出さない
#[test]
fn merging_waits_for_the_human() {
    let l = Launcher::with_env(FAST);
    let (id, lead, dir) = merge_task(&l, "");
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge" && f["status"]["told"] == true);
    let ask = format!("{id}/flow-{}", f["asked"]);
    let no = l.cli_as(Some(&lead), &["answer", &ask, "allow", "--human", "マージして"]);
    assert!(!no.status.success() && String::from_utf8_lossy(&no.stderr).contains("メインエージェントだけ"), "{no:?}");
    ok(&l.cli_as(Some(&lead), &["task", "flow", "stop", "--task", &id]));
    assert!(!l.cli(&["answer", &ask, "allow", "--human", "マージして"]).status.success());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(lines(dir.join("merges")), 0);

    // もう一度始めて、人が許せばマージする。設定が無いので、指摘は記録に残すだけ
    ok(&l.cli_as(Some(&lead), &["task", "flow", "start", "mini", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    ok(&l.cli_as(Some(&lead), &["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    let question = ok(&l.cli(&["asks"]));
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    let merges = std::fs::read_to_string(dir.join("merges")).unwrap();
    let head = f["runs"][0]["head"].as_str().unwrap();
    // 聞く前に、何が通ったかを出す
    assert!(question.contains("「流れ」の変更を、マージしてよいですか?"), "{question}");
    assert!(question.contains("通ったもの:レビュー・CI"), "{question}");
    assert_eq!(merges.lines().count(), 1);
    assert!(merges.contains("--merge --match-head-commit ") && merges.trim_end().ends_with(head), "{merges}");
    let last = f["runs"].as_array().unwrap().last().unwrap().clone();
    assert!(last["result"] == "skipped" && last["note"].as_str().unwrap().contains("1 件"), "{last}");
    assert!(!dir.join("comments").exists());
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "merged");
}

/// 上限まで落ちた段は、直したものがコミットしてあれば、窓口が人に聞かずにやり直せる。確かめずに進める・やめるは、できない
#[test]
fn the_desk_retries_a_fixed_step_without_asking_the_human() {
    let l = Launcher::with_env(&[FAST, &[("GARENNE_FIXED_POLL_MS", "200")]].concat());
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (id, lead, slot) = flow_task(&l, "test -f good.txt");
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    for n in ["1", "3"] {
        wait_flow(&l, &id, |f| f["status"]["run"] == n.parse::<u64>().unwrap() && f["at"] == "impl");
        ok(&l.cli(&["task", "flow", "done", n, "--task", &id]));
    }
    let f = wait_flow(&l, &id, |f| f["status"]["limit"] == true);
    let ask = format!("{id}/flow-{}", f["asked"]);
    let refused = |who: &str, choice: &str| {
        let no = l.cli_as(Some(who), &["answer", &ask, choice]);
        assert!(!no.status.success() && String::from_utf8_lossy(&no.stderr).contains("人が決める"), "{no:?}");
    };
    // まだ直していない
    refused(&desk, "retry");
    refused(&desk, "proceed");
    std::fs::write(slot.join("good.txt"), "x").unwrap();
    refused(&desk, "retry");
    // 上げれば人に出し、直してコミットしたら引っ込めて、窓口に聞く
    ok(&l.cli_as(Some(&lead), &["task", "word", &ask, "続けてよいですか?", "起動を速くしました。"]));
    ok(&l.cli_as(Some(&lead), &["task", "raise", &ask, "見立て"]));
    let mut screen = Screen::subscribed(&l.core.dir);
    screen.asks_until("人への質問", |a| a.len() == 1);
    commit(&slot, "good.txt");
    screen.asks_until("引っ込んだ質問", |a| a.is_empty());
    let until = Instant::now() + Duration::from_secs(30);
    while !ok(&l.cli_as(Some(&desk), &["inbox", "--peek"])).contains(&format!("garenne answer {ask} retry`")) {
        assert!(Instant::now() < until, "メインエージェントに聞かない");
        std::thread::sleep(Duration::from_millis(100));
    }
    refused(&lead, "retry");
    refused(&desk, "stop");
    ok(&l.cli_as(Some(&desk), &["answer", &ask, "retry"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 上限まで落ちて止まったところまで進める。質問の ID・タスク・リード・枠
fn stop_at_limit(l: &Launcher) -> (String, String, String, PathBuf) {
    stop_at_limit_with(l, &[])
}

/// 同じく、リードに環境 `env` を渡す
fn stop_at_limit_with(l: &Launcher, env: &[(&str, &str)]) -> (String, String, String, PathBuf) {
    let steps = "id = \"test\"\nkind = \"script\"\nrun = [\"sh\", \"-c\", \"test -f good.txt\"]\non_fail = \"impl\"\nmax_failures = 2\n";
    let (id, lead, slot) = task_in(l, steps, env);
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    for n in ["1", "3"] {
        wait_flow(l, &id, |f| f["status"]["run"] == n.parse::<u64>().unwrap() && f["at"] == "impl");
        ok(&l.cli(&["task", "flow", "done", n, "--task", &id]));
    }
    let f = wait_flow(l, &id, |f| f["status"]["limit"] == true && f["status"]["told"] == true);
    (format!("{id}/flow-{}", f["asked"]), id, lead, slot)
}

fn shown(l: &Launcher) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap()
}

/// 人が選ばずに文で答えても、何も許さず、段も進まない。リードと窓口に言葉が届き、質問は返事を待つあいだ引っ込む
#[test]
fn words_alone_allow_nothing_and_move_nothing() {
    let l = Launcher::with_env(FAST);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (ask, id, lead, _) = stop_at_limit(&l);
    // はじめは、人に出さない
    assert!(shown(&l).is_empty(), "{:?}", shown(&l));
    let raise = |note: &str| {
        ok(&l.cli_as(
            Some(&lead),
            &["task", "word", &ask, "起動が速くなる変更を、続けてよいですか?", "起動を速くしました。"],
        ));
        ok(&l.cli_as(Some(&lead), &["task", "raise", &ask, note]));
    };
    raise("手元では直せない");
    let a = shown(&l);
    let keys: Vec<_> = a[0]["choices"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["retry", "proceed", "stop", "other"]);

    // リードや窓口は、人の言葉として添えなければ送れない。文の無いものも断る
    for who in [&lead, &desk] {
        assert!(!l.cli_as(Some(who), &["answer", &ask, "other", "進めてよい"]).status.success());
    }
    let mut screen = Screen::subscribed(&l.core.dir);
    screen.asks_until("上げた質問", |a| a.len() == 1);
    let before = task_json(&l, &id)["flow"].clone();
    // 許しに読める文でも、文だけなら許しにしない
    let words = "はい、そのまま進めてマージしてよいです";
    let r = screen.ask(serde_json::json!({"op": "answer", "ask": ask, "choice": "other", "text": words}));
    assert_eq!(r["ok"], true, "{r}");
    screen.asks_until("引っ込んだ質問", |a| a.is_empty());
    let t = task_json(&l, &id);
    for k in ["status", "at", "asked", "runs", "consents", "failures"] {
        assert_eq!(t["flow"][k], before[k], "{k}");
    }
    assert!(t["heard"][0]["text"] == words && t["answers"].as_array().unwrap().len() == 1, "{t}");
    for who in [&lead, &desk] {
        let got = ok(&l.cli_as(Some(who), &["inbox", "--peek"]));
        assert!(got.contains(words) && got.contains("許しではない"), "{got}");
    }

    // 出し直すと、伝えた文と、そのあと何があったかが付く。人が選べば、ふつうに進む
    raise("そこは直せないので、進めるか決めてほしい");
    let a = shown(&l);
    let body = a[0]["background"].as_str().unwrap();
    assert!(a[0]["id"] == ask.as_str() && body.contains(&format!("「{words}」と伝えています")), "{body}");
    assert!(body.contains("変更は入っていないが、返事がある") && body.contains("進めるか決めてほしい"), "{body}");
    ok(&l.cli(&["answer", &ask, "proceed", "--human", "進めて"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 画面でないところから文で答えても、リードに届く。伝えた窓口には送り返さない
#[test]
fn words_from_a_terminal_reach_the_lead() {
    let l = Launcher::with_env(FAST);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (ask, id, lead, _) = stop_at_limit(&l);
    let inbox = |who: &str| ok(&l.cli_as(Some(who), &["inbox", "--peek"]));
    ok(&l.cli(&["answer", &ask, "other", "別のやり方で直して"]));
    assert!(inbox(&lead).contains("人の言葉:別のやり方で直して") && inbox(&desk).contains("別のやり方で直して"));
    // 言い換えて伝えても、リードに届くのは人の言葉そのもの
    let relay = ["answer", &ask, "other", "ゆっくりで", "--human", "急がなくてよい"];
    ok(&l.cli_as(Some(&desk), &relay));
    assert!(inbox(&lead).contains("人の言葉:急がなくてよい") && !inbox(&desk).contains("人の言葉:急がなくてよい"));
    assert!(task_json(&l, &id)["answers"].as_array().unwrap().iter().all(|a| a["told"]["to"] == lead.as_str()));
}

/// リードがいなければ、文で答えたことは、窓口が起きる種類の知らせで届く。前の作業に言ったことは、次の作業の質問に付かない
#[test]
fn words_without_a_lead_wake_the_desk() {
    let l = Launcher::with_env(FAST);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (ask, id, lead, _) = stop_at_limit(&l);
    ok(&l.cli(&["stop", &lead]));
    ok(&l.cli(&["answer", &ask, "other", "別のやり方で直して"]));
    let all: Vec<serde_json::Value> = {
        let v: serde_json::Value =
            serde_json::from_str(&ok(&l.cli_as(Some(&desk), &["inbox", "--peek", "--json"]))).unwrap();
        v.as_array().cloned().or_else(|| v["notices"].as_array().cloned()).unwrap()
    };
    let n = all.iter().find(|n| n["body"].as_str().unwrap().contains("人の言葉:別のやり方で直して")).unwrap();
    assert_eq!((&n["kind"], &n["from"]), (&"question".into(), &"human".into()));

    ok(&l.cli(&["answer", &ask, "stop", "--human", "やめて"]));
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let mut last = 0;
    for _ in 0..2 {
        let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"].as_u64().is_some_and(|n| n > last));
        last = f["status"]["run"].as_u64().unwrap();
        ok(&l.cli(&["task", "flow", "done", &last.to_string(), "--task", &id]));
    }
    let f = wait_flow(&l, &id, |f| f["status"]["limit"] == true);
    let ask = format!("{id}/flow-{}", f["asked"]);
    ok(&l.cli_as(Some(&desk), &["task", "word", &ask, "続けてよいですか?", "起動を速くしました。"]));
    ok(&l.cli_as(Some(&desk), &["task", "raise", &ask, "決めてほしい"]));
    let body = shown(&l)[0]["background"].as_str().unwrap().to_string();
    assert!(!body.contains("と伝えています") && body.contains("(やめた)"), "{body}");
}

/// 直したものをコミットしてから上げたものは、直し終えたとみて引っ込めず、人に出す
#[test]
fn what_is_raised_after_a_fix_is_shown_to_the_human() {
    let l = Launcher::with_env(&[FAST, &[("GARENNE_FIXED_POLL_MS", "200")]].concat());
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (ask, id, lead, slot) = stop_at_limit(&l);
    // 中身の変わらない commit は、直したことにしない
    git_in(&slot, &["commit", "--quiet", "--allow-empty", "-m", "空"]);
    assert!(!l.cli_as(Some(&desk), &["answer", &ask, "retry"]).status.success());
    // コミットしていない変更が残っていても、窓口には知らせる
    std::fs::write(slot.join("wip.txt"), "x").unwrap();
    git_in(&slot, &["commit", "--quiet", "--allow-empty", "-m", "まだ空"]);
    std::fs::write(slot.join("half.txt"), "x").unwrap();
    git_in(&slot, &["add", "half.txt"]);
    git_in(&slot, &["commit", "--quiet", "-m", "half"]);
    let until = Instant::now() + Duration::from_secs(30);
    while !ok(&l.cli_as(Some(&desk), &["inbox", "--peek"])).contains("コミットしていない変更が残っている")
    {
        assert!(Instant::now() < until, "メインエージェントに知らせない");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::remove_file(slot.join("wip.txt")).unwrap();
    ok(&l.cli_as(Some(&lead), &["task", "word", &ask, "ここで仕上げてよいですか?", "起動を速くしました。"]));
    ok(&l.cli_as(Some(&lead), &["task", "raise", &ask, "残りは直せない"]));
    assert_eq!(shown(&l).len(), 1);
    // コミットしていない変更が残っていても、出たまま
    std::fs::write(slot.join("wip.txt"), "x").unwrap();
    assert_eq!(shown(&l).len(), 1);
    std::fs::remove_file(slot.join("wip.txt")).unwrap();
    // 人に聞いているものを、窓口が人の言葉なしで消せない
    let no = l.cli_as(Some(&desk), &["answer", &ask, "retry"]);
    assert!(!no.status.success() && String::from_utf8_lossy(&no.stderr).contains("人が決める"), "{no:?}");
    // そのあとさらに直せば、また窓口に聞く
    let asked = || ok(&l.cli_as(Some(&desk), &["inbox", "--peek"])).matches("直したものがコミットされた").count();
    let before = asked();
    commit(&slot, "good.txt");
    assert!(shown(&l).is_empty());
    let until = Instant::now() + Duration::from_secs(30);
    while asked() == before {
        assert!(Instant::now() < until, "足した直しを、メインエージェントに聞かない");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::write(slot.join("wip.txt"), "x").unwrap();
    assert!(shown(&l).is_empty(), "続きを直しかけただけで、また出た");
    std::fs::remove_file(slot.join("wip.txt")).unwrap();
    // 直したあとで上げたものも、そのまま進めると選べる
    ok(&l.cli_as(Some(&lead), &["task", "raise", &ask, "進めてよいか決めてほしい"]));
    let a = shown(&l)[0].take();
    assert!(a["background"].as_str().unwrap().contains("その変更は、まだ確かめていません"), "{a}");
    assert!(a["choices"][1]["label"].as_str().unwrap().contains("止まったあとの変更も、確かめないまま"), "{a}");
    ok(&l.cli(&["answer", &ask, "proceed", "--human", "進めて"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 直したものをコミットしても、やり直しを決める窓口がいなければ、人に聞く
#[test]
fn a_fix_without_a_desk_is_asked_to_the_human() {
    let l = Launcher::with_env(&[FAST, &[("GARENNE_FIXED_POLL_MS", "200")]].concat());
    let (ask, id, _, slot) = stop_at_limit_with(&l, &[("GARENNE_FAKE_IDLE", "1")]);
    let mut screen = Screen::subscribed(&l.core.dir);
    screen.asks_until("まだ出さない", |a| a.is_empty());
    // 人が文で答えたあとの直しでも、同じ
    ok(&l.cli(&["answer", &ask, "other", "別のやり方で直して", "--human", "別のやり方で直して"]));
    std::fs::write(slot.join("wip.txt"), "x").unwrap();
    std::fs::write(slot.join("good.txt"), "x").unwrap();
    git_in(&slot, &["add", "good.txt"]);
    git_in(&slot, &["commit", "--quiet", "-m", "good"]);
    // コミットしていない変更が残っていれば、直している途中とみて、まだ出さない
    std::thread::sleep(Duration::from_millis(800));
    assert!(shown(&l).is_empty());
    std::fs::remove_file(slot.join("wip.txt")).unwrap();
    let a = screen.asks_until("人への質問", |a| a.len() == 1);
    assert!(a[0]["background"].as_str().unwrap().contains("その変更は、まだ確かめていません"), "{}", a[0]);
    // 選んでも断られるものは、並べない
    assert!(a[0]["choices"].as_array().unwrap().iter().all(|c| c["key"] != "proceed"), "{}", a[0]);
    ok(&l.cli(&["answer", &ask, "retry", "--human", "やり直して"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// 本体を立て直しても、だれも動いていない時間は続きから数える(人に出ていたものが、引っ込まない)
#[test]
fn idle_time_goes_on_after_the_core_restarts() {
    let env = &[
        FAST,
        &[
            ("GARENNE_IDLE_ASK_MS", "1500"),
            ("GARENNE_TASK_POLL_MS", "300"),
            ("GARENNE_WORDS_MS", "0"),
            ("GARENNE_ACTED_POLL_MS", "200"),
        ],
    ]
    .concat();
    let mut l = Launcher::with_env(env);
    ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let (_, id, ..) = stop_at_limit(&l);
    let until = Instant::now() + Duration::from_secs(60);
    while shown(&l).is_empty() {
        assert!(Instant::now() < until, "人に出ない");
        std::thread::sleep(Duration::from_millis(100));
    }
    // 続きが書かれるのを待つ
    std::thread::sleep(Duration::from_millis(1000));
    l.crash();
    // 止まっていたあいだは数えない(数え直しもしない)
    std::thread::sleep(Duration::from_millis(500));
    l.restart_with(env);
    assert_eq!(shown(&l).len(), 1);

    // 長く止まっていたあとでも、いきなり人に出さない
    l.crash();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let night = serde_json::json!({ "alive": now - 3_600_000, "downs": [], "tasks": { (id): now - 3_600_000 } });
    std::fs::write(l.core.data().join("acted.json"), night.to_string()).unwrap();
    l.restart_with(env);
    assert!(shown(&l).is_empty());
    // 記録が読めなければ、立ち上がったところから数える
    l.crash();
    std::fs::write(l.core.data().join("acted.json"), "x").unwrap();
    l.restart_with(env);
    assert!(shown(&l).is_empty());
}

/// リードに渡したまま、だれも動かなければ、先に窓口を起こし、それでも動かなければ人に出す
#[test]
fn a_stop_nobody_moves_wakes_the_desk_and_then_the_human() {
    let l = Launcher::with_env(&[FAST, &[("GARENNE_IDLE_ASK_MS", "4000"), ("GARENNE_TASK_POLL_MS", "300")]].concat());
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let mut screen = Screen::subscribed(&l.core.dir);
    // 人に出た時刻。ほかを見ているあいだに遅れないように、別のスレッドで受ける
    let raised = std::thread::spawn(move || {
        screen.asks_until("人への質問", |a| a.len() == 1);
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
    });
    let (ask, ..) = stop_at_limit(&l);
    let want = format!("garenne task raise {ask}");
    let until = Instant::now() + Duration::from_secs(30);
    let nudge = || -> Vec<serde_json::Value> {
        let all: serde_json::Value =
            serde_json::from_str(&ok(&l.cli_as(Some(&desk), &["inbox", "--peek", "--json"]))).unwrap();
        let all = all.as_array().cloned().or_else(|| all["notices"].as_array().cloned()).unwrap_or_default();
        all.into_iter().filter(|n| n["body"].as_str().is_some_and(|b| b.contains(&want))).collect()
    };
    while nudge().is_empty() {
        assert!(Instant::now() < until, "メインエージェントを起こさない");
        std::thread::sleep(Duration::from_millis(100));
    }
    // ふつうの知らせでは起きない
    let n = nudge().remove(0);
    assert_eq!(n["kind"], "question");
    // 起こしてから、間を空けて人に出す(4 秒。サーバーの見回りが遅れた分だけ縮むので、短めに見る)
    let (woke, raised) = (n["at_ms"].as_u64().unwrap(), raised.join().unwrap());
    assert!(raised >= woke + 1000, "メインエージェントより先か、間を空けずに人に出した: {woke} {raised}");
}

/// 同じ仕事でまた止まったら、何回目で、前のものがどうなったかを言う
#[test]
fn a_second_stop_says_what_became_of_the_first() {
    let l = Launcher::with_env(FAST);
    let (ask, id, lead, slot) = stop_at_limit(&l);
    let raise = |ask: &str| {
        ok(&l.cli_as(Some(&lead), &["task", "word", ask, "続けてよいですか?", "起動を速くしました。"]));
        ok(&l.cli_as(Some(&lead), &["task", "raise", ask, "決めてほしい"]));
        shown(&l)[0]["background"].as_str().unwrap().to_string()
    };
    assert!(!raise(&ask).contains("回目です"));
    commit(&slot, "good.txt");
    ok(&l.cli(&["answer", &ask, "retry", "--human", "やり直して"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    std::fs::remove_file(slot.join("good.txt")).unwrap();
    git_in(&slot, &["commit", "--quiet", "-am", "消した"]);
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let mut last = 0;
    for _ in 0..2 {
        let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"].as_u64().is_some_and(|n| n > last));
        last = f["status"]["run"].as_u64().unwrap();
        ok(&l.cli(&["task", "flow", "done", &last.to_string(), "--task", &id]));
    }
    let f = wait_flow(&l, &id, |f| f["status"]["limit"] == true && f["status"]["told"] == true);
    let body = raise(&format!("{id}/flow-{}", f["asked"]));
    assert!(body.contains("この作業で止まったのは2回目です") && body.contains("(直った)"), "{body}");
    assert!(body.contains("終了コード 1") && body.contains("今回も、前と同じところです"), "{body}");
}

/// 人に出す前に、リードが質問の文を書く。書いた文は題と本文の頭に、本体の事実はその下に出る。書かなければ、本体の文で出す
#[test]
fn the_lead_words_a_question_before_the_human_sees_it() {
    let l = Launcher::with_env(&[("GARENNE_WORDS_MS", "20000")]);
    let shown = |l: &Launcher| -> serde_json::Value { serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap() };
    let stop = |l: &Launcher| {
        let (id, lead, _) = flow_task(l, "false");
        ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
        for n in ["1", "3"] {
            wait_flow(l, &id, |f| f["status"]["run"] == n.parse::<u64>().unwrap() && f["at"] == "impl");
            ok(&l.cli(&["task", "flow", "done", n, "--task", &id]));
        }
        wait_flow(l, &id, |f| f["status"]["limit"] == true && f["status"]["told"] == true);
        (format!("{id}/flow-1"), id, lead)
    };
    let (ask, id, lead) = stop(&l);
    assert_eq!(shown(&l).as_array().unwrap().len(), 0);
    let got = ok(&l.cli_as(Some(&lead), &["inbox"]));
    assert!(got.contains(&format!("garenne task word {ask}")) && got.contains("まだ人には出していない"), "{got}");
    // 文を書かずには、人に上げられない
    let raise = || l.cli_as(Some(&lead), &["task", "raise", &ask, "見立て"]);
    assert!(!raise().status.success());

    // 内輪の言葉・長すぎる題は断る
    let word = |q: &str, b: &str| l.cli_as(Some(&lead), &["task", "word", &ask, q, b]);
    for (q, b) in [
        ("ワークフローを進めますか?", "x"),
        ("よいですか?", id.as_str()),
        (&"あ".repeat(101), "x"),
        ("a\nb", "x"),
        ("impl を飛ばしますか?", "x"),
    ] {
        assert!(!word(q, b).status.success(), "{q}");
    }
    // 言葉の検査ができなくても、文は書ける。できなかったことは、書いた側にも、人にも見える
    std::fs::create_dir_all(l.core.dir.join("config/garenne")).unwrap();
    let set = "command = \"/no/such/command\"\nlist = \"/no/such/list\"\n";
    std::fs::write(l.core.dir.join("config/garenne/terms.toml"), set).unwrap();
    let o = word(
        "起動が速くなる変更を、このまま仕上げてよいですか?",
        "起動を速くしました。自動の検査がまだ通っていません。",
    );
    ok(&o);
    let unchecked = "言葉の検査ができなかった(コマンドが無い";
    assert!(String::from_utf8_lossy(&o.stderr).contains(unchecked), "{o:?}");
    ok(&raise());
    let a = shown(&l)[0].take();
    assert_eq!(a["question"], "起動が速くなる変更を、このまま仕上げてよいですか?");
    let body = a["background"].as_str().unwrap();
    assert!(body.starts_with(unchecked) && body.contains("\n\n起動を速くしました。"), "{body}");
    assert!(body.contains("\n\n止まったわけ:"), "{body}");
    assert_eq!(a["choices"][1]["label"], "このまま進める(自動の検査は通っていないまま)");

    // だれも書かず、動きもしなければ、本体の文で出す。画面にも、そのときに流す
    let l = Launcher::with_env(&[
        ("GARENNE_WORDS_MS", "1000"),
        ("GARENNE_IDLE_ASK_MS", "1500"),
        ("GARENNE_TASK_POLL_MS", "300"),
    ]);
    let mut screen = Screen::subscribed(&l.core.dir);
    stop(&l);
    let asks = screen.asks_until("本体の文", |a| a.len() == 1);
    assert!(asks[0]["question"].as_str().unwrap().starts_with("「流れ」の変更で、"), "{asks:?}");
}

/// リードに任せる止まり方でも、知らせる先がいなくなれば人に出す(どこで見ても、同じように見せる)
#[test]
fn a_stop_nobody_can_fix_is_shown_to_the_human() {
    let l = Launcher::with_env(FAST);
    // 段のコマンドが、コミットしていないファイルを残す
    let (id, lead, _) = flow_task(&l, "echo x > made.txt");
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["status"]["told"] == true);
    let quiet = "まだ人に出していない";
    let show = || ok(&l.cli(&["task", "show", &id]));
    assert!(ok(&l.cli(&["asks", "--json"])).trim() == "[]" && show().contains(quiet), "{}", show());
    // 付けた条件があれば、知らせる先がいなくなっても、済むまでは出さない
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    ok(&l.cli(&["task", "hold", "add", "スクショの確認", "--task", &id]));
    // 上げても、条件が済むまでは出ない。返事と、あとから受け取った窓口への知らせに、そう書く
    ok(&l.cli_as(Some(&lead), &["task", "word", &format!("{id}/flow-1"), "続けてよいですか?", "起動を速くしました。"]));
    let o = l.cli_as(Some(&lead), &["task", "raise", &format!("{id}/flow-1"), "見立て"]);
    assert!(o.status.success() && String::from_utf8_lossy(&o.stderr).contains("済むまで人には出ない"), "{o:?}");
    ok(&l.cli(&["stop", &lead]));
    let until = Instant::now() + Duration::from_secs(30);
    let told = loop {
        let got = ok(&l.cli_as(Some(&desk), &["inbox", "--peek"]));
        if got.contains("/flow-") {
            break got;
        }
        assert!(Instant::now() < until, "メインエージェントに知らせ直さない");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(told.contains("もう上げてある") && told.contains("人の画面には出さない"), "{told}");
    assert!(!told.contains("task raise"), "{told}");
    ok(&l.cli(&["stop", &desk]));
    assert_eq!(ok(&l.cli(&["asks", "--json"])).trim(), "[]");
    ok(&l.cli(&["task", "hold", "done", "1", "--task", &id]));
    let until = Instant::now() + Duration::from_secs(30);
    while !ok(&l.cli(&["asks", "--json"])).contains("/flow-") {
        assert!(Instant::now() < until, "人に出ない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!show().contains(quiet), "{}", show());
}

/// 待つことが残っていれば、CI が緑になっても、マージの質問を人に出さない。済んだら出し、また増えたら引っ込める
#[test]
fn a_question_is_shown_only_when_nothing_is_waited_for() {
    let mut l = Launcher::with_env(FAST);
    let (id, lead, dir) = merge_task_after(&l, "", |id, lead| {
        assert_eq!(ok(&l.cli_as(Some(lead), &["task", "hold", "add", "スクショの確認", "--task", id])).trim(), "1");
    });
    let asking = |f: &serde_json::Value| f["status"]["consent"] == "merge" && f["status"]["told"] == true;
    let f = wait_flow(&l, &id, asking);
    let ask = format!("{id}/flow-{}", f["asked"]);
    let json = |l: &Launcher| serde_json::from_str::<serde_json::Value>(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    let hidden = |l: &Launcher| {
        assert_eq!(json(l), serde_json::json!([]));
        let mut screen = Screen::subscribed(&l.core.dir);
        screen.asks_until("質問の無い一覧", |a| a.is_empty());
        let mut screen = Screen::subscribed(&l.core.dir);
        // 止まっているわけは、仕事のほうに見える
        screen.until("tasks", "待っているもの", |t| t[0]["flow"]["waiting"] == "スクショの確認");
        let all = ok(&l.cli(&["asks"]));
        assert!(all.contains("まだ人に出していないこと") && all.contains(&ask), "{all}");
    };
    hidden(&l);
    let got = ok(&l.cli_as(Some(&lead), &["inbox"]));
    assert!(got.contains("人の画面には出さない") && got.contains("task hold done"), "{got}");
    // 本体を立て直しても、条件は残る
    restart_fast(&mut l);
    hidden(&l);
    // 付けた側が、代わりに進めることはできない
    assert!(!l.cli_as(Some(&lead), &["answer", &ask, "allow", "--human", "よい"]).status.success());

    // 済ませると、確かめた結果を添えて、そのとき出る
    let hold = |args: &[&str]| l.cli_as(Some(&lead), &[&["task", "hold"], args, &["--task", &id]].concat());
    let mut screen = Screen::subscribed(&l.core.dir);
    ok(&hold(&["done", "1", "--note", "崩れは無い\n/tmp/shot.png"]));
    assert!(!hold(&["done", "1"]).status.success() && !hold(&["done", "9"]).status.success());
    let asks = screen.asks_until("マージの質問", |a| a.len() == 1);
    let background = asks[0]["background"].as_str().unwrap();
    assert!(
        asks[0]["id"] == ask.as_str() && background.contains("スクショの確認:\n崩れは無い\n/tmp/shot.png"),
        "{asks:?}"
    );
    // 出したあとに条件が増えたら、引っ込める
    ok(&hold(&["add", "別の画面の確認"]));
    screen.asks_until("引っ込んだ一覧", |a| a.is_empty());
    ok(&hold(&["done", "2"]));
    screen.asks_until("また出た質問", |a| a.len() == 1);
    // commit が進んだら、前の commit についての質問は引っ込め、段を流し直す
    commit(Path::new(task_json(&l, &id)["worktree"].as_str().unwrap()), "b.txt");
    screen.asks_until("古くなった質問が消える", |a| a.is_empty());
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert_eq!(lines(dir.join("merges")), 0);
    // 新しい commit の質問に、前の commit で確かめた結果が、そのまま付かない
    ok(&l.cli(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let asks = screen.asks_until("新しい commit の質問", |a| a.len() == 1);
    assert!(asks[0]["background"].as_str().unwrap().contains("今の commit では確かめていない"), "{asks:?}");
}

/// 聞かずにマージする設定でも、待つことが残っていれば進めない。人は、待っているものにも自分で答えられる。長く待てば窓口に知らせる
#[test]
fn a_waited_merge_is_not_automatic_and_the_desk_hears_of_long_waits() {
    let l = Launcher::with_env(&[FAST, &[("GARENNE_HOLD_LONG_MS", "300")]].concat());
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let (id, _, dir) = merge_task_after(&l, AUTO, |id, _| {
        // 始める前に済ませた結果も、同じ commit なら質問に添える
        ok(&l.cli(&["task", "hold", "add", "下見", "--task", id]));
        ok(&l.cli(&["task", "hold", "done", "1", "--note", "先に見た", "--task", id]));
        ok(&l.cli(&["task", "hold", "add", "スクショの確認", "--task", id]));
        // まだ何も聞いていないあいだは、長く待っても知らせない
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!ok(&l.cli_as(Some(&desk), &["inbox", "--peek"])).contains("分待っている"));
    });
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge" && f["status"]["told"] == true);
    assert_eq!(lines(dir.join("merges")), 0);
    let all = ok(&l.cli(&["asks"]));
    assert!(all.contains("先に見た") && !all.contains("今の commit では確かめていない"), "{all}");
    let until = Instant::now() + Duration::from_secs(30);
    while !ok(&l.cli_as(Some(&desk), &["inbox", "--peek"])).contains("「スクショの確認」を") {
        assert!(Instant::now() < until, "メインエージェントに知らせない");
        std::thread::sleep(Duration::from_millis(100));
    }
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
}

/// マージを頼んだまま本体が落ちたら、マージされていれば頼み直さずに終わる。小さい指摘は1度だけ書く
#[test]
fn a_merge_is_not_asked_twice_after_the_core_dies() {
    let mut l = Launcher::with_env(FAST);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::write(dir.join("hold"), "").unwrap();
    let (id, lead, _) = merge_task(&l, AUTO);
    allow_merge(&l, &id);
    let sent = |l: &Launcher| wait_flow(l, &id, |f| f["sent"].is_array() && lines(dir.join("merges")) == 1);
    sent(&l);
    // 頼んでいるあいだは、やめられない
    assert!(!l.cli_as(Some(&lead), &["task", "flow", "stop", "--task", &id]).status.success());
    l.crash();
    std::fs::write(dir.join("state"), "MERGED").unwrap();
    // 残った gh を終わらせる
    std::fs::remove_file(dir.join("hold")).unwrap();
    restart_fast(&mut l);
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 1);
    let c = std::fs::read_to_string(dir.join("comments")).unwrap();
    assert!(c.matches("- [ ] ").count() == 1 && !c.contains("@me") && c.contains("/a.txt#L1"), "{c}");
}

/// 返事を聞けず、マージもされていなければ、前によいと言っていても、頼み直す前に人に聞く
#[test]
fn an_unanswered_merge_is_asked_about_before_it_is_sent_again() {
    let mut l = Launcher::with_env(FAST);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::write(dir.join("hold"), "").unwrap();
    std::fs::write(dir.join("refuse"), "").unwrap();
    let (id, _, _) = merge_task(&l, AUTO);
    allow_merge(&l, &id);
    wait_flow(&l, &id, |f| f["sent"].is_array() && lines(dir.join("merges")) == 1);
    l.crash();
    // 残った gh を終わらせる
    std::fs::remove_file(dir.join("hold")).unwrap();
    restart_fast(&mut l);
    let resend = |n: usize| {
        let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "resend");
        assert_eq!(lines(dir.join("merges")), n, "{f}");
        format!("{id}/flow-{}", f["asked"])
    };
    let ask = resend(1);
    // 許しは、その1回だけ。断られたら、また聞く
    ok(&l.cli(&["answer", &ask, "allow", "--human", "もう一度"]));
    wait_flow(&l, &id, |f| f["status"]["consent"] == "resend" && f["asked"].as_u64() > Some(2));
    let ask = resend(2);
    std::fs::remove_file(dir.join("refuse")).unwrap();
    ok(&l.cli(&["answer", &ask, "allow", "--human", "もう一度"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
    assert_eq!(lines(dir.join("merges")), 3);
}

/// 許したあとに PR が出し直されたら、前の許しではマージしない。順番待ちを使うリポジトリでは、頼まない
#[test]
fn consent_to_merge_is_for_one_pr() {
    let mut l = Launcher::with_env(FAST);
    let (id, _, dir) = merge_task(&l, "");
    let f = wait_flow(&l, &id, |f| f["status"]["consent"] == "merge");
    l.crash();
    // 7 番は閉じて、同じ commit の 8 番が開いている
    std::fs::write(dir.join("no"), "8").unwrap();
    let script = std::fs::read_to_string(dir.join("gh")).unwrap();
    let script = script.replace("'api graphql') ", "'api graphql') case \"$*\" in *n=7*) state=CLOSED;; esac; ");
    std::fs::write(dir.join("gh"), script).unwrap();
    restart_fast(&mut l);
    ok(&l.cli(&["answer", &format!("{id}/flow-{}", f["asked"]), "allow"]));
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert_eq!(lines(dir.join("merges")), 0, "{f}");

    std::fs::write(dir.join("queue"), "").unwrap();
    ok(&l.cli(&["task", "flow", "done", &f["status"]["run"].to_string(), "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["at"] == "merge" && f["status"]["state"] == "asking");
    assert!(f["status"]["reason"].as_str().unwrap().contains("merge queue"), "{f}");
    assert_eq!((lines(dir.join("merges")), &f["consents"]), (0, &serde_json::Value::Null));
}

/// 手を止めたリードが、何を待っているかを残す
#[test]
fn what_a_lead_waits_for_is_recorded() {
    let l = Launcher::with_env(&[("GARENNE_WAITS_POLL_MS", "100")]);
    let (id, lead, slot) = task_in(&l, PR_STEPS, &[("GARENNE_FAKE_IDLE", "1")]);
    let dir = fake_github(&l, &slot);
    commit(&slot, "a.txt");
    git_in(&slot, &["push", "--quiet", "origin", "HEAD"]);
    git_in(&slot, &["config", "--remove-section", &format!("url.{}", dir.join("origin.git").display())]);
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "題", "--task", &id]));
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "1", "7", "--task", &id]));
    let lines = || -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(l.core.data().join("waits.jsonl")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).filter(|v: &serde_json::Value| v["task"] == id).collect()
    };
    let last = |k: &str, want: serde_json::Value| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while lines().iter().rfind(|v| v["t"] == "waiting").map(|v| v[k].clone()) != Some(want.clone()) {
            assert!(std::time::Instant::now() < deadline, "{k} が {want} にならない: {:?}\n{}", lines(), l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let waits = |on| last("on", on);
    waits(serde_json::json!(["ci"]));
    // CI が通れば、GitHub がマージできるかを調べているあいだも、マージを待っている。まだマージできるとは書かない
    let passed = ci("COMPLETED", "SUCCESS");
    swap_ci(&dir, &format!("{passed}#UNKNOWN"));
    waits(serde_json::json!(["merge"]));
    assert!(lines().iter().all(|v| v["t"] != "ready"), "{:?}", lines());
    swap_ci(&dir, &passed);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while lines().iter().all(|v| v["t"] != "ready") {
        assert!(std::time::Instant::now() < deadline, "マージできると書かない: {:?}", lines());
        std::thread::sleep(Duration::from_millis(50));
    }
    waits(serde_json::json!(["merge"]));
    let ready: Vec<_> = lines().into_iter().filter(|v| v["t"] == "ready").collect();
    assert_eq!((ready.len(), &ready[0]["n"]), (1, &1.into()));
    let q = ok(&l.cli_as(
        Some(&lead),
        &["ask", "どちら", "--option", "a", "aになる", "--option", "b", "bになる", "--background", "x"],
    ));
    waits(serde_json::json!(["merge", "human"]));
    ok(&l.cli_as(Some(&lead), &["ask", "--withdraw", q.trim()]));
    waits(serde_json::json!(["merge"]));
    // 渡せるチケットが、同じリポジトリにあったか
    let repo = task_json(&l, &id)["repo"].as_str().unwrap().to_string();
    ok(&l.cli(&["ticket", "add", "次", "--cwd", &repo]));
    last("next", "here".into());
    assert!(ok(&l.cli(&["stats"])).contains("待っていたもの:マージ"));
}

/// CI を待つリードは、同じリポジトリの未着手のチケットを、もう1つのタスクとして自分で始められる。CI が終われば知らせが届く
#[test]
fn a_waiting_lead_takes_one_more_ticket() {
    let l = Launcher::with_env(&[("GARENNE_WAITS_POLL_MS", "100")]);
    let (a, lead, slot) = task_in(&l, PR_STEPS, &[("GARENNE_FAKE_IDLE", "1")]);
    let repo = task_json(&l, &a)["repo"].as_str().unwrap().to_string();
    let add = |title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", &repo])).trim().to_string();
    let (first, second) = (add("Beta"), add("Gamma"));
    let take = |id: &str| l.cli_at(&slot, Some(&lead), &["ticket", "take", id, "--why", "CI を待つあいだ"], &[]);
    let refused = |o: std::process::Output, why: &str| {
        assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains(why), "{o:?}");
    };
    // リードでないもの・候補は断る
    refused(l.cli(&["ticket", "take", &first, "--why", "x"]), "タスクリードだけ");
    let idea = ok(&l.cli_at(&slot, Some(&lead), &["ticket", "add", "候補", "--cwd", &repo], &[])).trim().to_string();
    refused(take(&idea), "未着手のチケットだけ");
    // 窓口が書いたものも、人の言葉が無ければ候補なので断る
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let from_desk =
        ok(&l.cli_as(Some(&desk), &["ticket", "add", "メインエージェントの案", "--cwd", &repo])).trim().to_string();
    refused(take(&from_desk), "未着手のチケットだけ");
    // リードは増えないので、上限には自分を数えず、列の待ちと負荷も見ない。メモリに余裕が無ければ断る
    std::fs::write(l.core.dir.join("config/garenne/tickets.toml"), "max_leads = 1\n[room]\ngap_minutes = 0\n").unwrap();
    let mac = l.core.dir.join("mac.json");
    let roomy = std::fs::read_to_string(&mac).unwrap();
    let busy = roomy.replace("\"load\":", "\"load\":99, \"was\":");
    std::fs::write(&mac, busy.replace("\"free\":", "\"free\":3, \"had\":")).unwrap();
    let o = take(&first);
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!said.contains("負荷") && !said.contains("タスクリードを始めない"), "{said}");
    refused(o, "いまは2つ目を始めない:空きメモリが 3%");
    std::fs::write(&mac, busy).unwrap();
    // 重い処理を1つ流し、2つ待たせる
    let gate = l.core.dir.join("gate");
    let hold = l.core.dir.join("hold.sh");
    std::fs::write(&hold, format!("for i in $(seq 1200); do [ -e '{}' ] && exit; sleep 0.05; done\n", gate.display()))
        .unwrap();
    let hold = hold.to_str().unwrap();
    let jobs: Vec<_> = (0..3).map(|_| crate::queue::queue_run(&l, None, &["--", "sh", hold])).collect();
    let cmd = format!("sh {hold}");
    crate::queue::wait_queue(&l, &[&cmd], &[&cmd, &cmd]);
    refused(l.cli_as(Some(&desk), &["ticket", "start", &first, "--why", "x"]), "重い処理が 2 つ待っている");
    let seen = ok(&l.cli_as(Some(&lead), &["ticket", "leads"]));
    assert!(seen.contains("始めない:重い処理が 2 つ") && seen.contains("列と負荷では断らない"), "{seen}");
    let branch = git_in(&slot, &["branch", "--show-current"]);

    let o = take(&first);
    let b = ok(&o).trim().to_string();
    let t = task_json(&l, &b);
    let other = std::path::PathBuf::from(t["worktree"].as_str().unwrap());
    assert_eq!((t["lead"].as_str(), t["title"].as_str(), t["parent"].is_null()), (Some(&*lead), Some("Beta"), true));
    std::fs::write(&gate, "").unwrap();
    jobs.into_iter().for_each(|mut j| assert!(j.wait().unwrap().success()));
    std::fs::write(&mac, roomy).unwrap();
    // あとで見直せるように、2つ目として始めたことと、そのときの列の待ちを残す
    let kept = std::fs::read_to_string(l.core.data().join("starts.jsonl")).unwrap();
    let of = |t: &str| {
        kept.lines().filter(|l| l.contains(&format!("\"t\":\"{t}\"")) && l.contains("\"taken\":true")).count()
    };
    assert!((of("started"), of("passed")) == (1, 1) && kept.contains("\"heavy_waiting\":2"), "{kept}");
    assert!(other != slot && String::from_utf8_lossy(&o.stderr).contains(other.to_str().unwrap()), "{o:?}");
    // 元のタスクのフォルダとブランチには触らない
    assert_eq!(git_in(&slot, &["branch", "--show-current"]), branch);
    let all: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["ticket", "list", "--json"]))).unwrap();
    let k = all.as_array().unwrap().iter().find(|k| k["id"] == first.as_str()).unwrap().clone();
    assert_eq!(k["state"], "assigned", "{k}");
    // 3つ目は持てない。新しいタスクのコマンドは、そのフォルダで決まる
    refused(take(&second), "2 つ持っている");
    // あとから戻しにくい頼みは、フォルダだけでは決めない。ID を指せば、シェルが元のフォルダに戻っているときに断れる
    for args in
        [&["task", "clean"][..], &["task", "done"], &["task", "pr", "link", "1", "7"], &["task", "flow", "stop"]]
    {
        refused(l.cli_at(&other, Some(&lead), args, &[]), "タスクの ID を指す");
    }
    refused(l.cli_at(&slot, Some(&lead), &["task", "done", &b], &[]), "取り違え");
    let o = l.cli_at(&other, Some(&lead), &["task", "pr", "plan", "--last", "B の PR"], &[]);
    ok(&o);
    // どちらとして扱ったかを出す(シェルが元のフォルダに戻っていても、気付けるように)
    assert!(String::from_utf8_lossy(&o.stderr).contains("「Beta」のこととして扱った"), "{o:?}");
    let o = l.cli_at(&slot, Some(&lead), &["ask", "x", "--option", "a", "aになる", "--option", "b", "bになる"], &[]);
    assert!(String::from_utf8_lossy(&o.stderr).contains(&format!("タスク {a}「")), "{o:?}");
    assert_eq!(task_json(&l, &b)["prs"][0]["title"], "B の PR");

    // 元のタスクの PR の CI が終わると、リードに届く
    let dir = fake_github(&l, &slot);
    commit(&slot, "a.txt");
    git_in(&slot, &["push", "--quiet", "origin", "HEAD"]);
    git_in(&slot, &["config", "--remove-section", &format!("url.{}", dir.join("origin.git").display())]);
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    ok(&l.cli_at(&slot, Some(&lead), &["task", "pr", "plan", "--last", "題"], &[]));
    ok(&l.cli_at(&slot, Some(&lead), &["task", "pr", "link", "1", "7", "--task", &a], &[]));
    let until = Instant::now() + Duration::from_secs(30);
    let waiting = || std::fs::read_to_string(l.core.data().join("waits.jsonl")).unwrap_or_default().contains("\"ci\"");
    while !waiting() {
        assert!(Instant::now() < until, "CI を待っているとみなさない\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    let told = || {
        let got = ok(&l.cli(&["inbox", "--peek", "--json", "--session", &lead]));
        let got: serde_json::Value = serde_json::from_str(&got).unwrap();
        got.as_array().unwrap().iter().filter(|n| n["body"].as_str().unwrap().contains("の CI が通った")).count()
    };
    while told() == 0 {
        assert!(Instant::now() < until, "CI が終わったと届かない\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(told(), 1);
    // 本体が立て直っても、知らせ直さない。新しい commit の CI は、動いているところを見ていなくても知らせる
    let mut l = l;
    l.crash();
    l.restart_with(&[("GARENNE_WAITS_POLL_MS", "100")]);
    let told = |l: &Launcher, what: &str| {
        let got = ok(&l.cli(&["inbox", "--peek", "--json", "--session", &lead]));
        let got: serde_json::Value = serde_json::from_str(&got).unwrap();
        got.as_array().unwrap().iter().filter(|n| n["body"].as_str().unwrap().contains(what)).count()
    };
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(told(&l, "の CI が通った"), 1);
    swap_ci(&dir, ci("COMPLETED", "FAILURE"));
    let until = Instant::now() + Duration::from_secs(30);
    let failed = |l: &Launcher, n: usize| {
        while told(l, "の CI が落ちた") < n {
            assert!(Instant::now() < until, "CI が落ちたと届かない\n{}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    failed(&l, 1);
    // 同じ commit で流し直して、また落ちたら、動いているところを見ていなくても、また知らせる
    let again = ci("COMPLETED", "FAILURE").replace("\"status\"", "\"startedAt\":\"2026-01-02T00:00:00Z\",\"status\"");
    swap_ci(&dir, again);
    failed(&l, 2);
    // 片方を片付けて1つに戻っても、残りの PR のことは、前と同じに知らせる
    let run = |cwd: &std::path::Path, args: &[&str]| l.cli_at(cwd, Some(&lead), args, &[]);
    ok(&run(&other, &["task", "pr", "drop", "1", "--task", &b]));
    ok(&run(&other, &["task", "clean", &b]));
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    let until = Instant::now() + Duration::from_secs(30);
    while told(&l, "の CI が通った") < 2 {
        assert!(Instant::now() < until, "1つに戻ってからの CI が届かない\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // もう1つ、また始められる
    ok(&run(&slot, &["ticket", "take", &second, "--why", "x"]));

    // CI の終わりは、落ちたことも、同じ回は1度だけ残る
    let ends = |l: &Launcher| -> Vec<String> {
        let text = std::fs::read_to_string(l.core.data().join("waits.jsonl")).unwrap();
        let rows = text.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        rows.filter(|v| v["t"] == "ci_ended").map(|v| v["end"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(ends(&l), ["passed", "failed", "failed", "passed"]);
    // 動いているのを見たあと、次に見る前に CI が通ってマージされても、終わりが残る
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    std::thread::sleep(Duration::from_secs(2));
    let at = |t: &str| ci("COMPLETED", "SUCCESS").replace("\"status\"", &format!("\"startedAt\":\"{t}\",\"status\""));
    swap_ci(&dir, at("2026-01-03T00:00:00Z"));
    std::fs::write(dir.join("state"), "MERGED").unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while ends(&l).len() < 5 {
        assert!(Instant::now() < until, "マージされた PR の CI の終わりが残らない\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ends(&l)[4..], ["passed"]);
}

/// 積んだ PR には、下の PR が全部マージされたら、本体が取り込みを GitHub に1度だけ頼み、リードに知らせる
#[test]
fn a_stacked_pr_is_updated_when_everything_below_is_merged() {
    for clash in [false, true] {
        let mut l = Launcher::with_env(&[("GARENNE_WAITS_POLL_MS", "100")]);
        let (id, lead, slot) = task_in(&l, PR_STEPS, &[("GARENNE_FAKE_IDLE", "1")]);
        let dir = fake_github(&l, &slot);
        commit(&slot, "a.txt");
        git_in(&slot, &["push", "--quiet", "origin", "HEAD"]);
        let head = git_in(&slot, &["rev-parse", "HEAD"]);
        git_in(&slot, &["config", "--remove-section", &format!("url.{}", dir.join("origin.git").display())]);
        if clash {
            std::fs::write(dir.join("clash"), "").unwrap();
        }
        let run = |args: &[&str]| l.cli_at(&slot, Some(&lead), args, &[]);
        let link = |n: &str, pr: &str, state: &str| {
            std::fs::write(dir.join("no"), pr).unwrap();
            std::fs::write(dir.join("state"), state).unwrap();
            ok(&run(&["task", "pr", "link", n, pr]));
        };
        ok(&run(&["task", "pr", "plan", "いちばん下"]));
        ok(&run(&["task", "pr", "plan", "下", "--on", "1"]));
        ok(&run(&["task", "pr", "plan", "上"]));
        // あとから積んだと書いてもよい。輪にはできない
        ok(&run(&["task", "pr", "stack", "3", "--on", "2"]));
        assert!(!run(&["task", "pr", "stack", "1", "--on", "3"]).status.success());
        assert!(!run(&["task", "pr", "plan", "迷子", "--on", "9"]).status.success());
        link("2", "5", "MERGED");
        link("3", "7", "OPEN");
        let updates = || std::fs::read_to_string(dir.join("updates")).unwrap_or_default();
        // すぐ下がマージされていても、その下が残っているうちは頼まない
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(updates(), "");
        // 向き先が下のブランチのうちは、待っていると1度だけ知らせて待つ。混んでいて断られたら、頼み直す
        std::fs::write(dir.join("base"), "lower").unwrap();
        std::fs::write(dir.join("down"), "").unwrap();
        link("1", "6", "MERGED");
        std::fs::write(dir.join("no"), "7").unwrap();
        std::fs::write(dir.join("state"), "OPEN").unwrap();

        let told = |l: &Launcher| {
            let got = ok(&l.cli(&["inbox", "--peek", "--json", "--session", &lead]));
            let got: serde_json::Value = serde_json::from_str(&got).unwrap();
            let all = got.as_array().unwrap().iter().map(|n| n["body"].as_str().unwrap().to_string());
            all.filter(|b| b.contains("積んだ PR 3")).collect::<Vec<_>>()
        };
        let until = Instant::now() + Duration::from_secs(30);
        while told(&l).is_empty() {
            assert!(Instant::now() < until, "{id}: 知らせが来ない\n{}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(told(&l)[0].contains("向き先が lower"), "{:?}", told(&l));
        std::fs::remove_file(dir.join("base")).unwrap();
        while told(&l).len() < 2 {
            assert!(Instant::now() < until, "{id}: 取り込みの知らせが来ない\n{}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
        let want = if clash { "向き先とぶつかる" } else { "GitHub に頼んだ" };
        assert!(told(&l)[1].contains(want), "{:?}", told(&l));
        // 知らせは、済んだと覚えるより先に届くので、覚えるまで待つ
        let file = l.core.data().join("pr-told.json");
        let kept = || -> serde_json::Map<String, serde_json::Value> {
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap()
        };
        let key = kept().keys().find(|k| k.contains("stack:")).unwrap().replace("telling ", "");
        let settled = |l: &Launcher| {
            let until = Instant::now() + Duration::from_secs(60);
            while kept().get(&key).is_none_or(|m| m != "told") {
                assert!(Instant::now() < until, "{id}: 知らせたと覚えない\n{}", l.log());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        settled(&l);
        // 立て直しても、頼み直さない
        l.crash();
        if !clash {
            // 届いてから覚えるまでのあいだに落ちたときの記録に戻しても、同じ知らせを重ねない
            let inbox = std::fs::read_to_string(l.core.data().join(format!("inbox/{lead}.jsonl"))).unwrap();
            let mut all = inbox.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok());
            let last = all.rfind(|n| n["body"].as_str().is_some_and(|b| b.contains("GitHub に頼んだ"))).unwrap();
            let at = last["once"].as_str().unwrap().split_once(' ').unwrap().0;
            let mut was = kept();
            let branch = git_in(&slot, &["branch", "--show-current"]);
            was.insert(key.clone(), format!("asked:{branch}").into());
            was.insert(format!("telling {key}"), format!("{at} told\n{}", last["body"].as_str().unwrap()).into());
            std::fs::write(&file, serde_json::to_vec(&was).unwrap()).unwrap();
        }
        l.restart_with(&[("GARENNE_WAITS_POLL_MS", "100")]);
        settled(&l);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!((told(&l).len(), updates().lines().count()), (2, if clash { 1 } else { 2 }), "{}", updates());
        assert!(updates().contains(&format!("expected_head_sha={head}")), "{}", updates());
    }
}

/// PR を出したあとで積んだと書いても、下が残っているうちは、関門を通さない
#[test]
fn the_gate_does_not_pass_a_pr_stacked_on_an_open_one() {
    let l = Launcher::with_env(FAST);
    let (id, lead, slot) = task_with(&l, PR_STEPS);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| ok(&l.cli_as(Some(&lead), args));
    commit(&slot, "a.txt");
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    run(&["task", "pr", "plan", "上", "--body-file", body.to_str().unwrap(), "--task", &id]);
    run(&["task", "flow", "start", "mini", "--task", &id]);
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    run(&["task", "flow", "done", "1", "--task", &id]);
    wait_flow(&l, &id, |f| f["at"] == "gate" && f["status"]["state"] == "running" && f["pr"].is_string());
    run(&["task", "pr", "plan", "下", "--task", &id]);
    run(&["task", "pr", "stack", "1", "--on", "2", "--task", &id]);
    swap_ci(&dir, ci("COMPLETED", "SUCCESS"));
    let f = wait_flow(&l, &id, |f| f["at"] == "gate" && f["status"]["state"] == "asking");
    assert!(f["status"]["reason"].as_str().unwrap().contains("下がまだマージされていない"), "{f}");
    // 積んだことを外せば、通る
    run(&["task", "pr", "stack", "1", "--none", "--task", &id]);
    run(&["task", "flow", "retry", "--task", &id]);
    wait_flow(&l, &id, |f| f["status"]["state"] == "done");
}

/// PR を作っているあいだに、同じチケットの予定が足されても、題と本文を使った予定に結び付ける
#[test]
fn a_pr_is_linked_to_the_plan_it_was_made_from() {
    let l = Launcher::with_env(FAST);
    let (id, lead, slot) = task_with(&l, PR_STEPS);
    let dir = fake_github(&l, &slot);
    let run = |args: &[&str]| ok(&l.cli_as(Some(&lead), args));
    commit(&slot, "a.txt");
    let body = dir.join("body.md");
    std::fs::write(&body, "本文\n").unwrap();
    run(&["task", "pr", "plan", "先の題", "--body-file", body.to_str().unwrap(), "--task", &id]);
    let repo = dir.join("proj");
    let ticket = ok(&l.cli(&["ticket", "add", "Beta", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    ok(&l.cli(&["ticket", "give", &ticket, "--to", &id, "--why", "x"]));
    swap_ci(&dir, ci("IN_PROGRESS", ""));
    std::fs::write(dir.join("making"), "").unwrap();
    run(&["task", "flow", "start", "mini", "--task", &id]);
    let f = wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["state"] == "running");
    assert_eq!(f["ticket"], ticket.as_str());
    run(&["task", "flow", "done", "1", "--task", &id]);
    let until = Instant::now() + Duration::from_secs(60);
    while !std::fs::read_to_string(dir.join("gh.calls")).unwrap_or_default().contains("pr create") {
        assert!(Instant::now() < until, "PR を作り始めない\n{}", l.log());
        std::thread::sleep(Duration::from_millis(20));
    }
    run(&["task", "pr", "plan", "--last", "あとの題", "--ticket", &ticket, "--task", &id]);
    std::fs::remove_file(dir.join("making")).unwrap();
    wait_flow(&l, &id, |f| f["at"] == "gate");
    let prs = task_json(&l, &id)["prs"].take();
    assert_eq!((&prs[0]["state"], &prs[1]["state"]), (&"open".into(), &"not_created".into()), "{prs}");
}
