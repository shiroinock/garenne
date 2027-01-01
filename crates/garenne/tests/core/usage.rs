//! Claude と Codex の使用量

use crate::harness::*;
use std::time::{Duration, Instant};

/// 本体の PATH の頭に置いた `name` の振りを、使用量を答えるものに替える
fn fake(l: &Launcher, name: &str, script: &str) {
    let p = l.core.dir.join("core-bin").join(name);
    let tmp = p.with_extension("new");
    std::fs::write(&tmp, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(tmp, p).unwrap();
}

/// 画面に届く使用量が `pred` に合うまで待つ
fn usage_until(s: &mut Screen, what: &str, pred: impl Fn(&serde_json::Value, &serde_json::Value) -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let m = s.line();
        let of = |name: &str| {
            let all = m["usage"].as_array().into_iter().flatten();
            all.into_iter().find(|u| u["agent"] == name).cloned().unwrap_or_default()
        };
        if pred(&of("claude"), &of("codex")) {
            return;
        }
        assert!(Instant::now() < until, "{what}: {m}");
    }
}

#[test]
fn usage_is_asked_shown_and_recorded() {
    let l = Launcher::with_env(&[("GARENNE_USAGE_POLL_MS", "300")]);
    let mut s = Screen::subscribed(&l.core.dir);
    // はじめの振りは答えない。0% でなく、取れなかったわけを流す
    usage_until(&mut s, "取れないわけ", |c, x| {
        c["why"].is_string() && c["at_ms"].is_null() && c["windows"] == serde_json::json!([]) && x["why"].is_string()
    });
    let args = l.core.dir.join("usage.args");
    fake(
        &l,
        "claude",
        &format!(
            "printf '%s|' \"$@\" > '{}'; echo \"key=$ANTHROPIC_API_KEY tz=$TZ\" >> '{}'\n\
             printf '%s' '{{\"result\":\"Current week (all models): 13% used · resets Jan 1, 2100 at 2pm (UTC)\"}}'",
            args.display(),
            args.display()
        ),
    );
    // 頼みを3行とも受け取ってから答え、そのあと自分では終わらない。残高などは記録に残さない
    fake(
        &l,
        "codex",
        "read a; read b; read c\necho '{\"id\":1,\"result\":{}}'; echo '{\"method\":\"x\"}'\n\
         echo '{\"id\":2,\"result\":{\"rateLimits\":{\"primary\":{\"usedPercent\":6,\"windowDurationMins\":10080,\"resetsAt\":4102495200},\"credits\":{\"balance\":\"secret-balance\"}}}}'\n\
         exec sleep 600",
    );
    usage_until(&mut s, "数字", |c, x| {
        let ok = |u: &serde_json::Value, used: u32| {
            u["windows"][0]["name"] == "週"
                && u["windows"][0]["used"] == used
                && u["windows"][0]["resets_ms"] == 4_102_495_200_000u64
                && u["why"].is_null()
        };
        ok(c, 13) && ok(x, 6)
    });
    let args = std::fs::read_to_string(args).unwrap();
    assert!(args.contains("--no-session-persistence|") && args.contains("key= tz=UTC"), "{args}");
    // また取れなくなっても、前の数字と、それを取った時刻は残る
    fake(&l, "claude", "exit 1");
    usage_until(&mut s, "前の数字", |c, _| {
        c["why"].is_string() && c["windows"][0]["used"] == 13 && c["at_ms"].is_u64()
    });
    let kept = std::fs::read_to_string(l.core.data().join("usage.jsonl")).unwrap();
    assert!(!kept.contains("secret-balance") && kept.lines().count() == 5, "{kept}");
    let stats: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["stats", "--json"]))).unwrap();
    assert_eq!(stats["now"]["usage"][0]["peak"], 13, "{stats}");
}

/// 期限の近いリセットは、メインエージェントに1度だけ知らせる。使う操作はしない
#[test]
fn a_reset_about_to_expire_unused_is_told() {
    let l = Launcher::with_env(&[("GARENNE_USAGE_POLL_MS", "300")]);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let answer = |credits: serde_json::Value| {
        let limits =
            serde_json::json!({"primary": {"usedPercent": 6, "windowDurationMins": 10080, "resetsAt": now + 400_000}});
        let result = serde_json::json!({"rateLimits": limits,
            "rateLimitResetCredits": {"availableCount": credits.as_array().unwrap().len(), "credits": credits}});
        let script = format!(
            "echo \"$*\" >> '{}'; read a; read b; read c; echo \"$c\" >> '{}'\necho '{}'\nexec sleep 600",
            l.core.dir.join("codex.asked").display(),
            l.core.dir.join("codex.asked").display(),
            serde_json::json!({"id": 2, "result": result})
        );
        answering(&l, "codex", "*app-server*", &script);
    };
    let credit = |id: &str, at: u64| serde_json::json!({"id": id, "grantedAt": now, "expiresAt": at, "status": "available", "resetType": "codexRateLimits"});
    let mut s = Screen::subscribed(&l.core.dir);
    let told = || {
        let text = ok(&l.cli(&["inbox", "--peek", "--session", &desk]));
        text.matches("に期限が切れる").count()
    };
    // まだ先のものは知らせない
    answer(serde_json::json!([credit("a", now + 30 * 86400)]));
    usage_until(&mut s, "ためたリセット", |_, x| x["banked"]["count"] == 1);
    assert_eq!(told(), 0);
    answer(serde_json::json!([credit("a", now + 30 * 86400), credit("b", now + 86400)]));
    usage_until(&mut s, "期限の近いもの", |_, x| x["banked"]["count"] == 2);
    let until = Instant::now() + Duration::from_secs(20);
    while told() == 0 {
        assert!(Instant::now() < until, "知らせない");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(told(), 1);
    // 期限の近いものが増えたら、先のものが切れるのを待たずに、また知らせる
    answer(serde_json::json!([credit("a", now + 30 * 86400), credit("b", now + 86400), credit("c", now + 90000)]));
    let until = Instant::now() + Duration::from_secs(20);
    while told() < 2 {
        assert!(Instant::now() < until, "増えた分を知らせない");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 同じ期限のものや、先に期限の来るものが増えても、増えた分だけを知らせる
    let more = [credit("b", now + 86400), credit("c", now + 90000), credit("d", now + 90000), credit("e", now + 80000)];
    answer(serde_json::json!(more));
    let until = Instant::now() + Duration::from_secs(20);
    while told() < 4 {
        assert!(Instant::now() < until, "同じ期限の分か、先の分を知らせない: {}", told());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(told(), 4);
    let asked = std::fs::read_to_string(l.core.dir.join("codex.asked")).unwrap();
    assert!(
        asked.contains("account/rateLimits/read") && !asked.contains("consume") && !asked.contains("redeem"),
        "{asked}"
    );
}

/// 使用量を聞かれたときだけ `answer` を流し、ほかは元の振りに任せる
fn answering(l: &Launcher, name: &str, when: &str, answer: &str) {
    let dir = l.core.dir.join("core-bin");
    let orig = l.core.dir.join(format!("{name}.orig"));
    if !orig.exists() {
        copy_exe(&dir.join(name), &orig);
    }
    fake(l, name, &format!("case \"$*\" in {when}) {answer};; esac\nexec '{}' \"$@\"", orig.display()));
}

#[test]
fn a_tier_goes_to_the_agent_with_more_room() {
    let l = Launcher::with_env(&[("GARENNE_USAGE_POLL_MS", "300")]);
    let text = r#"default = "p"
[profile.p]
light = [{ agent = "claude", model = "c" }, { agent = "codex", model = "gpt-6-x" }]
review.light = [{ agent = "claude", model = "r" }, { agent = "codex", model = "gpt-6-x" }]
standard = { agent = "claude", model = "c" }
heavy = { agent = "claude", model = "c" }
"#;
    std::fs::create_dir_all(l.core.dir.join("config/garenne")).unwrap();
    std::fs::write(l.core.dir.join("config/garenne/profiles.toml"), text).unwrap();
    // 立てたセッションの、記録に残ったもの
    let started = |args: &[&str]| {
        let id = ok(&l.cli(&[&["start", "--role", "none"], args].concat())).trim().to_string();
        let log = std::fs::read_to_string(l.core.data().join("sessions.jsonl")).unwrap();
        let line = log.lines().find(|r| r.contains(&format!("\"{id}\"")) && r.contains("\"pick\"")).unwrap();
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let find = |v: &serde_json::Value| v.as_object().unwrap().values().find(|x| x["pick"].is_object()).cloned();
        if v["pick"].is_object() { v } else { find(&v).unwrap() }
    };
    // 数字がまだ無いので、先頭
    let s = started(&["--tier", "light"]);
    assert_eq!((&s["agent"], &s["pick"]["why"]["by"]), (&"claude".into(), &"first".into()), "{s}");
    assert!(s["pick"]["rooms"][0]["why"].is_string(), "{s}");

    // 週の半ばで、Claude は使いすぎ、Codex は余っている
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let resets = (now / 86400 + 3) * 86400 + 14 * 3600;
    let day = format!(
        "$(LC_ALL=C date -u -d @{resets} '+%b %-d, %Y' 2>/dev/null || LC_ALL=C date -u -r {resets} '+%b %-d, %Y')"
    );
    answering(
        &l,
        "claude",
        "*/usage*",
        &format!(
            "echo \"{{\\\"result\\\":\\\"Current week (all models): 90% used · resets {day} at 2pm (UTC)\\\"}}\"; exit 0"
        ),
    );
    answering(
        &l,
        "codex",
        "*app-server*",
        &format!(
            "read a; read b; read c; echo '{{\"id\":1,\"result\":{{}}}}'; \
             echo '{{\"id\":2,\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":10,\"windowDurationMins\":10080,\"resetsAt\":{resets}}}}}}}}}'; exec sleep 600"
        ),
    );
    let mut s = Screen::subscribed(&l.core.dir);
    usage_until(&mut s, "数字", |c, x| c["windows"][0]["used"] == 90 && x["windows"][0]["used"] == 10);
    let got = started(&["--tier", "light"]);
    assert_eq!((&got["agent"], &got["pick"]["model"]), (&"codex".into(), &"gpt-6-x".into()), "{got}");
    assert_eq!(got["pick"]["why"]["by"], "room", "{got}");
    assert!(got["pick"]["rooms"][0]["behind"].as_i64().unwrap() < 0, "{got}");
    assert!(got["pick"]["rooms"][1]["per_day"].as_u64().unwrap() > 20, "{got}");
    // 窓口がいなければ、役を指さずに立てたものが窓口になる。それも枠で替えない
    let id = ok(&l.cli(&["start", "--tier", "light"])).trim().to_string();
    let views = l.sessions();
    let desk = views.iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!((&desk["role"], &desk["agent"]), (&"desk".into(), &"claude".into()), "{desk}");
    // 窓口がいれば、役の無いものとして枠で選ぶ
    let id = ok(&l.cli(&["start", "--tier", "light"])).trim().to_string();
    assert!(l.sessions().iter().any(|s| s["id"] == id.as_str() && s["agent"] == "codex" && s["role"].is_null()));
    // レビューの役(Claude Code でしか立てられない)とリードは、枠で替えない
    for role in ["review", "lead"] {
        let id = ok(&l.cli(&["start", "--tier", "light", "--role", role])).trim().to_string();
        assert!(l.sessions().iter().any(|s| s["id"] == id.as_str() && s["agent"] == "claude"), "{role}");
    }
    // 枠が途中で戻されて、ほとんど使っていない
    let later = now + 7 * 86400 - 5 * 3600;
    answering(
        &l,
        "codex",
        "*app-server*",
        &format!(
            "read a; read b; read c; echo '{{\"id\":1,\"result\":{{}}}}'; \
             echo '{{\"id\":2,\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":1,\"windowDurationMins\":10080,\"resetsAt\":{later}}}}}}}}}'; exec sleep 600"
        ),
    );
    usage_until(&mut s, "戻った枠", |_, x| x["windows"][0]["used"] == 1);
    let got = started(&["--tier", "light"]);
    assert_eq!((&got["agent"], &got["pick"]["rooms"][1]["fresh"]), (&"codex".into(), &true.into()), "{got}");
    // 候補が1つの段階と、名指しは替えない
    assert_eq!(started(&["--tier", "standard"])["agent"], "claude");
    assert_eq!(started(&["claude"])["pick"]["why"]["by"], "named");
}
