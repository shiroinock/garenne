//! `codex app-server` とのやり取り。標準入出力で、JSON を1行に1つずつ送り合う。
//!
//! 使うのは experimental のメソッドなので、Codex の更新で変わることがある(0.180.0 で確かめた)。
//! 変わったら、直すのはここと `usage/codex.rs`。

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// 受け取る答えの合計の上限。超えたら、途中で切れて読めないものとして扱う
const MAX_ANSWERS: u64 = 4 << 20;

/// 起動した app-server。捨てると、プロセスごと止める
pub struct AppServer {
    child: Child,
    stdin: ChildStdin,
    answers: Receiver<Value>,
    until: Instant,
    next: u64,
}

impl AppServer {
    /// `cmd`(app-server を始める引数まで入ったもの)を起動し、`initialize` を送る(答えは待たない。断られたら、次の [`AppServer::ask`] がエラーになる)。
    /// `wait` は、捨てるまでの全部のやり取りの期限
    pub fn open(mut cmd: Command, wait: Duration) -> Result<AppServer, String> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("codex を実行できない: {}", e.kind()))?;
        let (stdin, stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        let (tx, answers) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout.take(MAX_ANSWERS)).lines().map_while(Result::ok) {
                // id の無いものは通知なので、読み飛ばす
                let Some(v) = serde_json::from_str::<Value>(&l).ok().filter(|v| v["id"].is_u64()) else { continue };
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        let mut s = AppServer { child, stdin, answers, until: Instant::now() + wait, next: 2 };
        let client = json!({ "name": "garenne", "title": "garenne", "version": env!("CARGO_PKG_VERSION") });
        let hello = json!({ "clientInfo": client, "capabilities": { "experimentalApi": true } });
        s.send(&json!({ "id": 1, "method": "initialize", "params": hello }))?;
        s.send(&json!({ "method": "initialized" }))?;
        Ok(s)
    }

    /// `method` を呼び、`result` を返す。`params` が null なら付けない
    pub fn ask(&mut self, method: &str, params: Value) -> Result<Value, String> {
        // 期限のあとは送らない(相手が読まないまま送り続けると、書き込みが戻らなくなる)
        if Instant::now() >= self.until {
            return Err(format!("codex app-server の期限が過ぎたので、{method} を送らない"));
        }
        let id = self.next;
        self.next += 1;
        let mut call = json!({ "id": id, "method": method });
        if !params.is_null() {
            call["params"] = params;
        }
        self.send(&call)?;
        loop {
            let left = self.until.saturating_duration_since(Instant::now());
            let mut v =
                self.answers.recv_timeout(left).map_err(|_| format!("codex app-server が {method} に答えない"))?;
            if v["id"] != id || v.get("method").is_some() {
                continue;
            }
            if let Some(e) = v.get("error") {
                let why = e["message"].as_str().unwrap_or("わけが書かれていない");
                return Err(format!("codex app-server の {method} が失敗した: {why}"));
            }
            return Ok(v["result"].take());
        }
    }

    fn send(&mut self, v: &Value) -> Result<(), String> {
        let sent = self.stdin.write_all(format!("{v}\n").as_bytes());
        sent.map_err(|e| format!("codex app-server に送れない: {}", e.kind()))
    }
}

impl Drop for AppServer {
    fn drop(&mut self) {
        crate::runner::kill_group(self.child.id());
        let _ = self.child.wait();
    }
}

/// Codex のキューにある文
#[derive(Debug, PartialEq, Eq)]
pub struct Queued {
    pub id: String,
    /// 文だけのものなら、その文(画像などが付いたものは None)
    pub text: Option<String>,
}

impl AppServer {
    /// 会話 `thread` のキューにある文の全部
    pub fn queued(&mut self, thread: &str) -> Result<Vec<Queued>, String> {
        let (mut out, mut cursor) = (Vec::new(), Value::Null);
        loop {
            let page = self.ask("thread/queue/list", json!({ "threadId": thread, "cursor": cursor }))?;
            let data = page["data"].as_array().ok_or("codex app-server の thread/queue/list の答えに data が無い")?;
            out.extend(data.iter().filter_map(queued));
            match &page["nextCursor"] {
                Value::Null => return Ok(out),
                // 同じ所を読み続けない
                next if *next == cursor => return Err("codex app-server の thread/queue/list が進まない".into()),
                next => cursor = next.clone(),
            }
        }
    }

    /// 会話 `thread` のキューから `id` を消す。もう無ければ何もしない
    pub fn unqueue(&mut self, thread: &str, id: &str) -> Result<(), String> {
        self.ask("thread/queue/delete", json!({ "threadId": thread, "queuedSubmissionId": id })).map(drop)
    }
}

fn queued(v: &Value) -> Option<Queued> {
    let text = match v["input"].as_array().map(Vec::as_slice) {
        Some([one]) if one["type"] == "text" => one["text"].as_str().map(String::from),
        _ => None,
    };
    Some(Queued { id: v["id"].as_str()?.to_string(), text })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1行読むたびに `answers` の1つを返す、app-server のダミー(`initialized` には空の行を返す)
    fn dummy(answers: &[&str]) -> Result<AppServer, String> {
        let hello = [r#"{"id":1,"result":{}}"#, ""];
        let script: String =
            hello.iter().chain(answers).map(|a| format!("read -r l; printf '%s\\n' '{a}'\n")).collect();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &script]);
        AppServer::open(cmd, Duration::from_secs(20))
    }

    #[test]
    fn every_page_of_the_queue_is_read() {
        let mut s = dummy(&[
            r#"{"method":"remoteControl/status/changed","params":{}}
{"id":2,"result":{"data":[{"id":"q1","input":[{"type":"text","text":"a"}]}],"nextCursor":"1"}}"#,
            r#"{"id":3,"result":{"data":[{"id":"q2","input":[{"type":"text","text":"b"},{"type":"image","url":"x"}]}],"nextCursor":null}}"#,
        ])
        .unwrap();
        let want = [Queued { id: "q1".into(), text: Some("a".into()) }, Queued { id: "q2".into(), text: None }];
        assert_eq!(s.queued("t").unwrap(), want);
    }

    #[test]
    fn a_page_that_does_not_advance_is_an_error() {
        let page = |id: u32| format!(r#"{{"id":{id},"result":{{"data":[],"nextCursor":"1"}}}}"#);
        assert!(dummy(&[&page(2), &page(3)]).unwrap().queued("t").unwrap_err().contains("進まない"));
    }

    #[test]
    fn a_refused_or_missing_answer_is_an_error() {
        let refused = r#"{"error":{"code":-32603,"message":"no rollout found"},"id":2}"#;
        assert!(dummy(&[refused]).unwrap().unqueue("t", "q1").unwrap_err().contains("no rollout found"));
        // 答えずに終わったら、期限を待たない
        let began = Instant::now();
        assert!(dummy(&[]).unwrap().queued("t").is_err());
        assert!(began.elapsed() < Duration::from_secs(15));
    }
}
