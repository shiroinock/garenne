//! セッションごとの端末の状態。別のプロセス(garenne-vt)に出力を流しておき、つなぎ直したときに、履歴とモードを
//! 書き出させる。無い・落ちた・答えないときは、最近の出力の流し直しに戻る(セッションは止めない)。

use crate::proto::{self, VT_DATA, VT_RESIZE, VT_RESTORE};
use crate::server::{Output, Session};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

/// garenne-vt がこれより遅れたら、PTY の読み取りを待たせる(最近の出力から押し出される前に追いつかせる)
const MAX_LAG: u64 = (crate::server::REPLAY_BYTES / 2) as u64;
/// 待たせているあいだに、これだけ何も進まなければ、固まったとみなして止める
const STUCK: Duration = Duration::from_secs(5);
/// つなぐときに、書き出しを待つ長さ
const RESTORE_WAIT: Duration = Duration::from_secs(5);

/// 書き出したもの。`at` は、続きの出力の位置
#[derive(Clone)]
pub(crate) struct Restored {
    pub bytes: Arc<Vec<u8>>,
    pub rows: u32,
    pub at: u64,
}

/// `Output` の鍵の中に置く、garenne-vt に流すものの帳面
pub(crate) struct Feed {
    /// 流し直しに戻ったわけ。動いていれば None
    off: Option<&'static str>,
    /// ここまで流した
    fed: u64,
    /// 今の大きさ
    size: (u16, u16),
    /// まだ流していない、大きさの変化(出力のどの位置で変わったか)
    resizes: VecDeque<(u64, u16, u16)>,
    /// 書き出しの頼み(この位置まで流してから答える)
    asks: VecDeque<(u64, oneshot::Sender<Restored>)>,
    /// 終わったセッションの、最後の状態
    last: Option<Restored>,
    /// 前に誰かがつないだ
    seen: bool,
}

impl Feed {
    pub fn new(on: bool, cols: u16, rows: u16) -> Self {
        Self {
            off: (!on).then_some("off"),
            fed: 0,
            size: (cols, rows),
            resizes: VecDeque::from([(0, cols, rows)]),
            asks: VecDeque::new(),
            last: None,
            seen: false,
        }
    }

    /// 大きさが変わった。PTY の大きさを変える前に呼ぶ(変わったあとの出力が、前の大きさで読まれないように)
    pub fn resized(&mut self, at: u64, cols: u16, rows: u16) {
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            if self.off.is_none() && self.last.is_none() {
                self.resizes.push_back((at, cols, rows));
            }
        }
    }

    fn stop(&mut self, why: &'static str) {
        self.off.get_or_insert(why);
        self.resizes.clear();
        // 頼みの口を落とす(待っている側は、流し直しに戻る)
        self.asks.clear();
    }
}

/// garenne-vt の実行ファイル:`GARENNE_VT`(`off` なら使わない)、無ければ持ち手の隣
pub(crate) fn find() -> Option<PathBuf> {
    match std::env::var_os("GARENNE_VT") {
        Some(v) if v == "off" => None,
        Some(v) if !v.is_empty() => Some(v.into()),
        _ => std::env::current_exe().ok()?.parent().map(|d| d.join("garenne-vt")).filter(|p| p.is_file()),
    }
}

/// 出力を足したあとに呼ぶ。garenne-vt が遅れすぎていたら、追いつくまで待つ
pub(crate) fn wait_for_room(s: &Session) {
    let mut out = s.out.lock().unwrap();
    while out.feed.off.is_none() && out.closed_at.is_none() && out.end() - out.feed.fed > MAX_LAG {
        let before = out.feed.fed;
        let (o, t) = s.wake.wait_timeout_while(out, STUCK, |o| o.feed.fed == before && o.feed.off.is_none()).unwrap();
        out = o;
        if t.timed_out() {
            out.feed.stop("stuck");
            if let Some(c) = s.vt.lock().unwrap().as_mut() {
                let _ = c.kill();
            }
        }
    }
}

/// つなぐ相手に送る、今の状態。戻せなければ、そのわけ
pub(crate) async fn restore(s: &Session) -> Result<Restored, &'static str> {
    let rx = {
        let mut out = s.out.lock().unwrap();
        // 初めてつなぐときは、出力を頭からそのまま流す。立ち上がったプログラムの、端末への問い合わせ(使えるキーボードの
        // 形や背景の色など)に、つないだ端末が答えられるように
        if !std::mem::replace(&mut out.feed.seen, true) && out.start == 0 {
            return Err("first");
        }
        if let Some(why) = out.feed.off {
            return Err(why);
        }
        if let Some(last) = &out.feed.last {
            return Ok(last.clone());
        }
        let (tx, rx) = oneshot::channel();
        let end = out.end();
        out.feed.asks.push_back((end, tx));
        s.wake.notify_all();
        rx
    };
    match tokio::time::timeout(RESTORE_WAIT, rx).await {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(_)) => Err("died"),
        Err(_) => Err("timeout"),
    }
}

enum Step {
    Data(Vec<u8>),
    Resize(u16, u16),
    Restore(oneshot::Sender<Restored>),
    /// 出力の終わりまで流した
    End,
}

/// garenne-vt を立て、終わりまで出力を流す。専用のスレッドで動かす
pub(crate) fn feed(s: &Session, exe: &Path) {
    let res = (|| {
        let mut child = Command::new(exe)
            .arg(proto::VT_VERSION.to_string())
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("{} を立てられない", exe.display()))?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        *s.vt.lock().unwrap() = Some(child);
        talk(s, stdin, stdout)
    })();
    // 入力は talk が閉じたので、ふつうはすぐ終わる。失敗したときは、固まっていても残さない
    let status = s.vt.lock().unwrap().take().and_then(|mut c: Child| {
        if res.is_err() {
            let _ = c.kill();
        }
        c.wait().ok()
    });
    let (fed, why) = {
        let mut out = s.out.lock().unwrap();
        if res.is_err() {
            out.feed.stop("died");
        }
        (out.feed.fed, out.feed.off)
    };
    s.wake.notify_all();
    if let Err(e) = &res {
        eprintln!("garenne-pty: 端末の状態を覚えるのをやめた(セッションは動いている): {e:#}({status:?})");
    }
    record(s, serde_json::json!({ "event": "vt_end", "ok": res.is_ok(), "why": why, "fed_bytes": fed }));
}

fn talk(s: &Session, mut to: impl Write, mut from: impl Read) -> Result<()> {
    loop {
        match next(s) {
            Step::Data(bytes) => {
                to.write_all(&proto::encode_frame(VT_DATA, &bytes))?;
                s.out.lock().unwrap().feed.fed += bytes.len() as u64;
                s.wake.notify_all();
            }
            Step::Resize(c, r) => to.write_all(&proto::encode_frame(VT_RESIZE, &proto::resize_payload(c, r)))?,
            Step::Restore(tx) => {
                let r = dump(s, &mut to, &mut from)?;
                let _ = tx.send(r);
            }
            Step::End => {
                let r = dump(s, &mut to, &mut from)?;
                let mut out = s.out.lock().unwrap();
                for (_, tx) in out.feed.asks.drain(..) {
                    let _ = tx.send(r.clone());
                }
                out.feed.last = Some(r);
                return Ok(());
            }
        }
    }
}

/// 次にすること。無ければ、できるまで待つ
fn next(s: &Session) -> Step {
    let mut out = s.out.lock().unwrap();
    loop {
        let fed = out.feed.fed;
        if out.feed.resizes.front().is_some_and(|r| r.0 <= fed) {
            let (_, c, r) = out.feed.resizes.pop_front().unwrap();
            return Step::Resize(c, r);
        }
        if out.feed.asks.front().is_some_and(|a| a.0 <= fed) {
            return Step::Restore(out.feed.asks.pop_front().unwrap().1);
        }
        if out.closed_at.is_some_and(|c| fed >= c) {
            return Step::End;
        }
        let to = out.feed.resizes.front().map_or(out.end(), |r| r.0).min(fed + crate::server::CHUNK as u64);
        if to > fed {
            return Step::Data(out.range(fed, to));
        }
        out = s.wake.wait(out).unwrap();
    }
}

fn dump(s: &Session, to: &mut impl Write, from: &mut impl Read) -> Result<Restored> {
    to.write_all(&proto::encode_frame(VT_RESTORE, &[]))?;
    let mut head = [0u8; 8];
    from.read_exact(&mut head).context("garenne-vt が答えずに終わった")?;
    let word = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let mut bytes = vec![0; word(0) as usize];
    from.read_exact(&mut bytes)?;
    // 流すのはこのスレッドだけなので、頼んだときの位置のまま
    let at = s.out.lock().unwrap().feed.fed;
    Ok(Restored { bytes: Arc::new(bytes), rows: word(4), at })
}

/// つないだときの記録
pub(crate) fn record_attach(s: &Session, res: &Result<Restored, &'static str>, took: Duration) {
    let (cols, rows) = s.out.lock().unwrap().feed.size;
    let mut v = serde_json::json!({ "event": "attach", "ms": took.as_millis() as u64, "cols": cols, "rows": rows });
    match res {
        Ok(r) => {
            v["how"] = "screen".into();
            v["bytes"] = r.bytes.len().into();
            v["lines"] = r.rows.into();
        }
        Err(why) => {
            v["how"] = "replay".into();
            v["why"] = (*why).into();
            v["bytes"] = s.out.lock().unwrap().recent_len().into();
        }
    }
    record(s, v);
}

/// ソケットの隣の記録(1行に1つの JSON)に足す。中身の文字は書かない。書けなくても、セッションは続ける
fn record(s: &Session, mut v: serde_json::Value) {
    use std::os::unix::fs::OpenOptionsExt;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    v["at_ms"] = at.into();
    v["session"] = s.id.as_str().into();
    let res = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&s.records)
        .and_then(|mut f| f.write_all(format!("{v}\n").as_bytes()));
    if let Err(e) = res {
        eprintln!("garenne-pty: 記録に書けない({}): {e}", s.records.display());
    }
}

impl Output {
    fn recent_len(&self) -> usize {
        self.recent.len()
    }
}
