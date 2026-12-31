//! 人が手で作った設定が、使わないまま残っているとき

use crate::harness::*;
use std::time::{Duration, Instant};

/// 設定を外すと点検に出て、窓口に1回だけ知らせ、全部片付けると消える。使っているあいだは出ない
#[test]
fn a_removed_setting_is_shown_until_everything_is_cleaned_up() {
    let l = Launcher::with_env(&[("GARENNE_SETUP_POLL_MS", "50"), ("GARENNE_SETUP_GRACE_MS", "0")]);
    let (data, config) = (l.core.data(), l.core.dir.join("config/garenne"));
    std::fs::create_dir_all(&config).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let inbox = || ok(&l.cli_as(Some(&desk), &["inbox", "--peek"]));
    let left = || {
        let r: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["doctor", "--json"]))).unwrap();
        r["setups"].as_array().unwrap().clone()
    };
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(60);
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // 登録した端末があり、設定もそろっている
    let joined = r#"{"v":1,"at_ms":1,"t":"joined","device":{"id":"d1","name":"n","node":"x","hash":"hidden-hash"}}"#;
    std::fs::write(data.join("phone.jsonl"), format!("{joined}\n")).unwrap();
    std::fs::write(config.join("push.env.tpl"), "GARENNE_APNS_KEY=op://v/i/k\nGARENNE_APNS_KEY_ID=hidden-id\n")
        .unwrap();
    std::fs::write(config.join("push.toml.tmp"), "op = \"/opt/op-for-notice\"\n").unwrap();
    std::fs::rename(config.join("push.toml.tmp"), config.join("push.toml")).unwrap();
    let kept = || std::fs::read_to_string(data.join("setup.json")).unwrap_or_default();
    wait("設定を覚えない", &|| kept().contains("push.toml") && kept().contains("\"unused_ms\": null"));
    assert!(left().is_empty() && ok(&l.cli(&["setup"])).contains("設定してある"));
    assert!(ok(&l.cli(&["doctor"])).contains("使っていないのに残っている設定: 0 件"));
    let before = inbox().matches("使っていないまま残っている").count();

    std::fs::rename(config.join("push.toml"), config.join("push.toml.off")).unwrap();
    wait("メインエージェントに知らせない", &|| {
        inbox().matches("使っていないまま残っている").count() > before
    });
    wait("知らせ終えたと書かない", &|| kept().contains("\"told\": true"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(inbox().matches("使っていないまま残っている").count(), before + 1);
    assert_eq!(left()[0]["files"].as_array().unwrap().len(), 2);

    // 残すと決めたら、片付けるものとしては出さない。やめれば、また出る
    let said = ok(&l.cli(&["setup", "keep", "push", "いまは止めている。のちに使う"]));
    assert!(said.contains("残す(いまは止めている。のちに使う)") && !said.contains("apple-key"), "{said}");
    assert!(ok(&l.cli(&["doctor"])).contains("残っている設定: 0 件(ほかに、残すと決めたものが 1 件)"));
    ok(&l.cli(&["setup", "drop", "push"]));
    assert!(ok(&l.cli(&["doctor"])).contains("残っている設定: 1 件\n"));

    // 見せるだけでは消さず、ファイルが残っているうちは、済んだことにしない
    assert!(!l.cli(&["setup", "done", "push", "apple-key"]).status.success());
    let shown = ok(&l.cli(&["setup", "remove", "push"]));
    assert!(shown.contains("push.toml.off") && config.join("push.toml.off").exists(), "{shown}");
    std::fs::write(data.join("push.json"), "{}").unwrap();
    for e in std::fs::read_dir(&config).unwrap().map(|e| e.unwrap()) {
        if !e.file_name().to_string_lossy().starts_with("push.") {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    std::fs::write(config.join("other.toml"), "").unwrap();
    ok(&l.cli(&["setup", "remove", "push", "--yes"]));
    // 通知のものだけを消し、ほかの設定には触らない
    let rest: Vec<_> = std::fs::read_dir(&config).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(rest, ["other.toml"]);
    assert!(!data.join("push.json").exists(), "{:?}", std::fs::read_to_string(data.join("push.json")));

    let keys: Vec<String> =
        left()[0]["left"].as_array().unwrap().iter().map(|m| m["key"].as_str().unwrap().to_string()).collect();
    assert!(!l.cli(&["setup", "done", "push", "x"]).status.success());
    assert!(!l.cli(&["setup", "done", "push", &keys[1]]).status.success(), "順番を飛ばせない");
    for (i, k) in keys.iter().enumerate() {
        assert_eq!(left()[0]["left"].as_array().unwrap().len(), keys.len() - i);
        // 設定を消したあとも、どこを片付けるかは分かる。値は残さない
        assert!(
            kept().contains("op://v/i") && kept().contains("/opt/op-for-notice") && !kept().contains("hidden"),
            "{}",
            kept()
        );
        ok(&l.cli(&["setup", "done", "push", k]));
    }
    assert!(left().is_empty() && ok(&l.cli(&["setup"])).contains("無い"));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(kept().trim(), "{}");
}
