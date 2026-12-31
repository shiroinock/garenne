//! PTY を開く。
//!
//! macOS は、別々のプロセスが同時に PTY を開くと、たまに `/dev/ptmx` を開くのを断る。少し待てば開けるので、
//! その断られ方のときだけ開き直す。

use std::path::Path;
use std::time::Duration;

/// 開き直したときの様子(1回で開けたら、知らせない)
pub(crate) struct Retried {
    /// 何回目で開けたか(開けなかったら、何回開こうとしたか)
    pub tries: u32,
    pub ok: bool,
}

/// 開くのは、最初の1回も入れて、全部でこの回数まで
pub(crate) const MAX_TRIES: u32 = 7;

/// はじめに空ける長さ。断られるたびに倍にする(1+2+4+8+16+32 = 63 ミリ秒)
///
/// 時間で決めるわけ:macOS は、いつなら開けるかを知らせない。断るのは、ほかのプロセスが開くのとちょうど重なったとき
/// だけなので、少しずらせば足りる。続けて重なっても、待つ長さを倍にして散らす。PTY を使い切ったときも同じ番号で断られ、待っても
/// 開かないので、合計は、始めるのが遅れたと感じない長さに抑える。
const FIRST_PAUSE: Duration = Duration::from_millis(1);

/// 開き直す番号。6(ENXIO)は GitHub の macOS の CI で、-6 はこの Mac で、同時に開いたときに出た。同じ原因かは確かめていない
const REFUSED: [i32; 2] = [6, -6];

/// 同時に開いて断られたか。portable-pty は文しか返さないので、文の中の番号を見る
fn refused(e: &anyhow::Error) -> bool {
    let text = e.to_string();
    let code = text.split_once("Os { code: ").and_then(|(_, rest)| rest.split_once(','));
    code.and_then(|(n, _)| n.parse().ok()).is_some_and(|n: i32| REFUSED.contains(&n))
}

/// PTY を開く。同時に開いて断られたときだけ、`pause` で間を空けて開き直し、終わったら `note` で知らせる
pub(crate) fn open<T>(
    mut once: impl FnMut() -> anyhow::Result<T>,
    mut pause: impl FnMut(Duration),
    note: impl FnOnce(Retried),
) -> anyhow::Result<T> {
    let (mut tries, mut wait) = (1, FIRST_PAUSE);
    let res = loop {
        match once() {
            Err(e) if tries < MAX_TRIES && refused(&e) => {
                pause(wait);
                wait *= 2;
                tries += 1;
            }
            res => break res,
        }
    };
    if tries > 1 {
        note(Retried { tries, ok: res.is_ok() });
    }
    res
}

/// 開き直したことを、PTY ホストの記録のファイル(ソケットの隣の `<ソケット>.restore.jsonl`)に足す。書けなくても、
/// することは変えない
pub(crate) fn record(path: &Path, r: &Retried) {
    crate::screen::append(path, serde_json::json!({ "event": "pty_open", "tries": r.tries, "ok": r.ok }));
}

// 実際の PTY は開かず、本当に待つこともしない。開いた回数・順番・待つ長さは、渡したクロージャで数える
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// GitHub の CI(macOS)の記録に残っていた断られ方
    const REFUSED_CI: &str =
        r#"failed to openpty: Os { code: 6, kind: Uncategorized, message: "Device not configured" }"#;
    /// 同じことが、別の番号で返る Mac での断られ方
    const REFUSED_MAC: &str =
        r#"failed to openpty: Os { code: -6, kind: Uncategorized, message: "Unknown error: -6" }"#;

    /// portable-pty が、OS のエラーの番号から作る文(番号の後ろの文は、OS で違う)
    fn os(code: i32) -> String {
        format!("failed to openpty: {:?}", std::io::Error::from_raw_os_error(code))
    }

    /// 1回の `open` で起きたこと
    struct Seen {
        /// 呼ばれた順(`once`・`pause`・`note`)
        order: Vec<&'static str>,
        pauses: Vec<Duration>,
        notes: Vec<(u32, bool)>,
        got: anyhow::Result<u32>,
    }

    impl Seen {
        /// 返ったエラーの文(外側に足された文があれば、それも出る)
        fn error(&self) -> String {
            format!("{:#}", self.got.as_ref().expect_err("エラーが返るはず"))
        }
    }

    /// n 回目に開いた結果を `nth(n)` にして、`open` を呼ぶ。`Err` の文は、そのままエラーになる
    fn run(nth: impl Fn(u32) -> Result<u32, String>) -> Seen {
        let order = RefCell::new(vec![]);
        let (mut n, mut pauses, mut notes) = (0, vec![], vec![]);
        let got = open(
            || {
                n += 1;
                assert!(n <= 100, "開き直すのが止まらない");
                order.borrow_mut().push("once");
                nth(n).map_err(anyhow::Error::msg)
            },
            |d| {
                order.borrow_mut().push("pause");
                pauses.push(d);
            },
            |r| {
                order.borrow_mut().push("note");
                notes.push((r.tries, r.ok));
            },
        );
        Seen { order: order.into_inner(), pauses, notes, got }
    }

    /// `tries` 回開いて、最後に知らせたときの順番(間を空けるのは、開くのと開くのの間だけ)
    fn retried_order(tries: u32) -> Vec<&'static str> {
        let mut v = vec!["once"];
        for _ in 1..tries {
            v.extend(["pause", "once"]);
        }
        v.push("note");
        v
    }

    /// 約束1。開き直さない今の動きでも成功する(開き直しを足したあとも、変わらないことを見る)
    #[test]
    fn opening_at_once_neither_waits_nor_notes() {
        let s = run(|n| Ok(n * 10));
        assert_eq!(s.order, ["once"]);
        assert_eq!(s.got.unwrap(), 10);
    }

    /// 約束2。2回目からあと、最後の回までのどこで開けても、その値を返し、何回目だったかを1回だけ知らせる
    #[test]
    fn a_refused_open_is_tried_again_after_a_pause() {
        for refused in [REFUSED_CI.to_owned(), REFUSED_MAC.to_owned(), os(6), os(-6)] {
            // MAX_TRIES が小さすぎるときも、少なくとも 2 回目と 3 回目は見る
            for at in 2..=MAX_TRIES.max(3) {
                let s = run(|n| if n < at { Err(refused.clone()) } else { Ok(n * 10) });
                assert_eq!(s.order, retried_order(at), "{at} 回目で開ける: {refused}");
                assert_eq!(s.notes, [(at, true)], "{refused}");
                assert!(s.pauses.iter().all(|d| !d.is_zero()), "待つ長さが 0: {:?}", s.pauses);
                assert_eq!(s.got.unwrap(), at * 10, "{refused}");
            }
        }
    }

    /// 約束3。最後の回だけ文を変えて、返るのが最後のエラーで、文も変わらないことを見る
    #[test]
    fn it_gives_up_after_max_tries_with_the_last_error() {
        for (before, last) in [(REFUSED_CI, REFUSED_MAC), (REFUSED_MAC, REFUSED_CI)] {
            let s = run(|n| Err(if n < MAX_TRIES { before } else { last }.to_owned()));
            assert_eq!(s.order, retried_order(MAX_TRIES));
            assert_eq!(s.notes, [(MAX_TRIES, false)]);
            assert_eq!(s.error(), last);
        }
    }

    /// 開き直さないエラーの文
    fn others() -> Vec<String> {
        // 24 は Too many open files。ほかは「6」を含む別の番号
        let mut v: Vec<String> = [24, 16, 60, 66, -66, 26, 106, -16, -60].map(os).into();
        // 番号の無い文
        v.extend(["failed to openpty", "Device not configured", "Unknown error: -6", "6", ""].map(str::to_owned));
        v
    }

    /// 約束4の前半。開き直さない今の動きでも成功する(開き直しを足したあとも、ほかのエラーでは開き直さないことを見る)
    #[test]
    fn other_errors_are_returned_at_once() {
        for other in others() {
            let s = run(|_| Err(other.clone()));
            assert_eq!(s.order, ["once"], "{other}");
            assert_eq!(s.error(), other);
        }
    }

    /// 約束4の後半。知らせる `tries` の数は約束に無いので、`ok` だけを見る
    #[test]
    fn another_error_while_retrying_stops_it() {
        for other in others() {
            let s = run(|n| Err(if n == 1 { REFUSED_CI.to_owned() } else { other.clone() }));
            assert_eq!(s.order, retried_order(2), "{other}");
            // 回数は、そこまでに開こうとした数
            assert_eq!(s.notes, [(2, false)], "{other}");
            assert_eq!(s.error(), other);
        }
    }

    /// 約束5。いちばん長く待つのは、最後まで断られたとき
    #[test]
    fn all_the_waiting_fits_in_a_tenth_of_a_second() {
        let tries = MAX_TRIES;
        assert!((3..=10).contains(&tries), "MAX_TRIES が 3 以上 10 以下でない: {tries}");
        for refused in [REFUSED_CI, REFUSED_MAC] {
            let s = run(|_| Err(refused.to_owned()));
            let total: Duration = s.pauses.iter().sum();
            assert!(total <= Duration::from_millis(100), "待ちすぎ: {total:?}({:?})", s.pauses);
        }
    }

    /// テストごとの一時フォルダ(終わったら消す)
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("garenne-pty-open-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn now_ms() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
    }

    /// 約束6。ファイルが無ければ作り、あれば前からある行を残して、1回に1行ずつ足す
    #[test]
    fn a_retry_is_added_to_the_records_as_one_line() {
        let dir = Dir::new("record");
        let path = dir.0.join("pty.sock.restore.jsonl");
        let old = "{\"event\":\"attach\",\"ms\":3,\"at_ms\":1,\"session\":\"1-1\"}\n";
        for before in [None, Some(old)] {
            let _ = std::fs::remove_file(&path);
            if let Some(b) = before {
                std::fs::write(&path, b).unwrap();
            }
            let from = now_ms();
            record(&path, &Retried { tries: 2, ok: true });
            record(&path, &Retried { tries: 5, ok: false });
            let to = now_ms();

            let all = std::fs::read_to_string(&path).expect("記録のファイルが無い");
            let added = all.strip_prefix(before.unwrap_or("")).expect("前からある行が変わった");
            assert!(added.ends_with('\n'), "行が改行で終わっていない: {added:?}");
            let mut lines: Vec<serde_json::Value> =
                added.lines().map(|l| serde_json::from_str(l).expect("1行が1つの JSON でない")).collect();
            for l in &mut lines {
                let at = l.as_object_mut().unwrap().remove("at_ms").and_then(|v| v.as_u64()).expect("at_ms が無い");
                assert!((from..=to).contains(&at), "at_ms が書いた時刻(ミリ秒)でない: {at}");
            }
            let want = [
                serde_json::json!({ "event": "pty_open", "tries": 2, "ok": true }),
                serde_json::json!({ "event": "pty_open", "tries": 5, "ok": false }),
            ];
            assert_eq!(lines, want);
        }
    }

    /// 約束6の「書けなくても落ちない」。何も書かない仮の中身でも成功する(書くようにしたあとに、panic しないことを見る)
    #[test]
    fn records_that_cannot_be_written_do_not_panic() {
        let dir = Dir::new("unwritable");
        // フォルダには書けない。親のフォルダが無いファイルは作れない
        record(&dir.0, &Retried { tries: 2, ok: true });
        record(&dir.0.join("none/pty.sock.restore.jsonl"), &Retried { tries: 2, ok: true });
    }
}
