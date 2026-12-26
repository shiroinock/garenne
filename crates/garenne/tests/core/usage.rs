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
