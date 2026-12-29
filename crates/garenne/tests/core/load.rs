//! Mac の重さの記録

use crate::harness::*;
use std::time::{Duration, Instant};

#[test]
fn load_is_recorded_and_read_back() {
    let l = Launcher::with_env(&[("GARENNE_LOAD_POLL_MS", "200")]);
    let until = Instant::now() + Duration::from_secs(60);
    let lines = loop {
        let got = ok(&l.cli(&["load", "--json"]));
        let got: Vec<serde_json::Value> = got.lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        if got.len() >= 3 {
            break got;
        }
        assert!(Instant::now() < until, "{got:?}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(lines[0]["cpu"].is_null() && lines[2]["cpu"].is_u64(), "{lines:?}");
    assert!(lines.iter().all(|s| s["cores"].as_u64() > Some(0) && s["load"].is_f64()), "{lines:?}");
    // `ps` は sandbox の中で使えないことがあるので、上位は、あったときだけ見る
    for t in lines.iter().flat_map(|s| s["tops"].as_array().into_iter().flatten()) {
        assert!(t["kind"].is_string() && t["cpu"].is_u64(), "{t}");
    }
    assert!(ok(&l.cli(&["load"])).contains("負荷 "));
}
