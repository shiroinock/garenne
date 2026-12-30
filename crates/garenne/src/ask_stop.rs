//! 窓口の返事が、項目の決まった質問(`garenne ask permit`)を通さずに人に許しを聞いていないかを、書き終えたところで見る
//! (Claude Code の Stop の hook)。
//!
//! 許しを聞くときは、いま困っていることと、答えごとに起きることが、その1通に書いてあるようにするため。決めるのは [`judge`] だけで、
//! AI には聞かない。分からないとき(本体に聞けない・入力が読めない・もう1度書き直させたあと)は、止めずに通す。人への返事が出なく
//! なるほうが困る。

use crate::proto::Op;
use crate::store::{append_json, now_ms};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// 本体の答えと、入力を待つ長さ
const WAIT: Duration = Duration::from_secs(1);
pub(crate) const FILE: &str = "ask-stops.jsonl";

/// 返事に見つけたもの
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// 決まった形の全文が入っていた、許しの質問の数
    pub formed: usize,
    /// 形を通さずに、許しを聞いているところの数
    pub loose: usize,
}

/// 返事 `text` を見る。`permits` は、答えを待っている許しの質問の全文。全文がそのまま入っていれば除き、残りに許しを聞く文が
/// あれば、形を通していないとみなす
pub fn judge(text: &str, permits: &[String]) -> Found {
    let mut rest = lines(text);
    let mut formed = 0;
    for p in permits {
        let p = lines(p);
        if rest.contains(&p) {
            formed += 1;
            // 例としてもう1度載せていても、残さないように全部除く。改行を残すのは、前後の行がつながらないように
            rest = rest.replace(&p, "\n");
        }
    }
    Found { formed, loose: asks(&unquoted(&own_words(&rest))) }
}

/// 行の終わりの空白と、改行の書き方の違いは見ない。前後の改行は、行の途中から当たらないようにするため
fn lines(s: &str) -> String {
    format!("\n{}\n", s.trim_matches('\n').lines().map(str::trim_end).collect::<Vec<_>>().join("\n"))
}

/// コードの囲み・引用の行・表の行を除く
fn own_words(text: &str) -> String {
    let mut out = String::new();
    // 開いている囲みの印と、その長さ
    let mut fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let l = line.trim_start();
        let mark = l.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |m| l.chars().take_while(|c| *c == m).count());
        match (fence, mark) {
            (Some((m, n)), Some(c)) if c == m && run >= n && l[run..].trim().is_empty() => fence = None,
            (Some(_), _) => {}
            // 開く行のあとの言葉に ` があれば、囲みではなく、1行の中のコード
            (None, Some(m)) if run >= 3 && !(m == '`' && l[run..].contains('`')) => fence = Some((m, run)),
            _ if l.starts_with(['>', '|']) => {}
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// 「」の中を除く。段落の中で閉じていないものは、そのまま残す(書き忘れで、あとの質問を見落とさないように)
fn unquoted(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('「') {
        out.push_str(&rest[..i]);
        let (mut depth, mut end) = (0usize, None);
        let part = rest[i..].split("\n\n").next().unwrap_or_default();
        for (at, c) in part.char_indices() {
            match c {
                '「' => depth += 1,
                '」' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                end = Some(at + c.len_utf8());
                break;
            }
        }
        // 除いた跡で、前後の語がつながらないように
        out.push('□');
        rest = &rest[i + end.unwrap_or('「'.len_utf8())..];
    }
    out + rest
}

/// 許しを聞いている数:(て|で)(も)?(よい|いい|良い)(です|でしょう)か(半角か全角の ?)
pub(crate) fn asks(text: &str) -> usize {
    let one = |t: &str| {
        let t = t.strip_prefix(['て', 'で'])?;
        let t = t.strip_prefix('も').unwrap_or(t);
        let t = ["よい", "いい", "良い"].iter().find_map(|w| t.strip_prefix(w))?;
        let t = ["です", "でしょう"].iter().find_map(|w| t.strip_prefix(w))?;
        t.strip_prefix('か').map(|t| t.starts_with(['?', '\u{ff1f}']))
    };
    text.char_indices().filter(|(i, _)| one(&text[*i..]) == Some(true)).count()
}

/// 止めたときに、書き足してもらう文。前の返事は人の画面に残るので、全部は書き直させない(ほかの hook が同じ返事に直しを求めて
/// いても、食い違わないように)
pub fn lacking(f: Found, waiting: usize) -> String {
    let how = match waiting {
        0 => "ask_permission のツールか `garenne ask permit` で聞き(項目は `garenne ask permit --help`)、出た文の全部を、変えずに書き足す。"
            .to_string(),
        n => format!(
            "答えを待っている許しの質問が {n} つある。同じことを聞くなら、`garenne ask permit --show <質問の ID>`(ID は `garenne asks`)で出し直した文の全部を、変えずに\
             書き足す。別のことなら、ask_permission のツールか `garenne ask permit` で聞いて、出た文の全部を書き足す。"
        ),
    };
    format!(
        "人に許しを聞いているところが {} つ、項目の決まった質問を通していない。前に出した説明や表は、もう流れて見えないので、\
         短くした質問だけでは、人は決められない。{how}\n\
         許しでなく、選んでもらうことなら `garenne ask` で聞く。聞かずに進めてよいものかもしれないので、`garenne scope` も見る\
         (聞くのをやめるなら、答えが要らないことを書き足す)。\n\
         前の返事は画面に残っているので、繰り返さない。",
        f.loose
    )
}

/// 1つの返事を、どうしたか
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Did {
    /// 許しを聞いていない
    Plain,
    /// 決まった形で聞いている
    Fine,
    /// 止めて、書き直させた
    Stopped,
    /// 書き直して、形を通した(聞くのをやめたものも)
    Fixed,
    /// 書き直しても通していないが、通した
    LetGo,
    /// 入力が読めないので、見ずに通した
    Unseen,
    /// 本体に聞けないので、見ずに通した。役も分からないので、窓口でないものも入る
    NoCore,
}

#[derive(Serialize, Deserialize, Clone, Debug, schemars::JsonSchema)]
pub struct Line {
    pub v: u32,
    pub at_ms: u64,
    pub session: String,
    pub did: Did,
    /// Stop の hook(ほかのものも)が続けさせた返事か
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub formed: usize,
    #[serde(default)]
    pub loose: usize,
}

const LINE_VERSION: u32 = 1;

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// いまのやりとり(人の頼みから、返事が終わるまで)で、この仕組みがもう止めたか。Claude Code の `stop_hook_active` は、ほかの hook が
/// 続けさせたときにも真になるので、それだけでは決めない
/// 返すのは、すぐ前の返事を止めたのなら `Some(true)`、もっと前なら `Some(false)`、止めていなければ `None`
fn sent_back(log: &[u8], session: &str) -> Option<bool> {
    let lines = log.split(|b| *b == b'\n').rev().filter_map(|l| serde_json::from_slice::<Line>(l).ok());
    for (i, l) in lines.filter(|l| l.session == session && l.did != Did::Unseen).enumerate() {
        if l.did == Did::Stopped {
            return Some(i == 0);
        }
        // やりとりの、はじめの返事まで戻った
        if !l.more {
            break;
        }
    }
    None
}

/// 見つけたものと、もう止めたか([`sent_back`])から、どうするかを決める
pub fn decide(f: Found, sent: Option<bool>) -> Did {
    match (f.loose, sent) {
        (1.., None) => Did::Stopped,
        (1.., Some(_)) => Did::LetGo,
        // 直ったと数えるのは、止めたすぐあとの返事だけ
        (0, Some(true)) => Did::Fixed,
        (0, _) if f.formed == 0 => Did::Plain,
        (0, _) => Did::Fine,
    }
}

/// hook の入力(使うところだけ)
#[derive(Deserialize)]
struct Input {
    last_assistant_message: String,
    #[serde(default)]
    stop_hook_active: bool,
}

/// Stop の hook。返すのは、標準出力に書く JSON(止めないなら無し)。窓口でないと分かれば、何もせず、何も残さない
pub async fn hook(sock: &Path, data: &Path, session: &str, raw: Option<String>) -> Option<String> {
    let input = raw.and_then(|r| serde_json::from_str::<Input>(&r).ok());
    let more = input.as_ref().is_some_and(|i| i.stop_hook_active);
    let path = data.join(FILE);
    // 途中で切れた行が残っていれば直す(続けて書くと、どちらも読めなくなる)
    let log = crate::store::read_repaired(&path);
    let keep = |did, f: Option<Found>| {
        let (formed, loose) = f.map_or((0, 0), |f| (f.formed, f.loose));
        let line = Line { v: LINE_VERSION, at_ms: now_ms(), session: session.into(), did, more, formed, loose };
        append_json(&path, &line).is_ok()
    };
    let ask = crate::client::request_as(sock, Some(session.into()), Op::AskRules);
    let Ok(Ok((res, _))) = tokio::time::timeout(WAIT, ask).await else {
        keep(Did::NoCore, None);
        return None;
    };
    if res.role != Some(crate::session::Role::Desk) {
        return None;
    }
    let Some(input) = input else {
        keep(Did::Unseen, None);
        return None;
    };
    let found = judge(&input.last_assistant_message, &res.permits);
    // 記録を読めなければ、もう止めたかが分からないので、止めたことにする
    let sent = match log {
        _ if !more => None,
        Ok(l) => sent_back(&l.unwrap_or_default(), session),
        Err(_) => Some(true),
    };
    let did = decide(found, sent);
    // 止めたことを残せなければ、次も止めてしまうので、止めない
    (keep(did, Some(found)) && did == Did::Stopped)
        .then(|| serde_json::json!({ "decision": "block", "reason": lacking(found, res.permits.len()) }).to_string())
}

/// 標準入力を読む。閉じなくても、`WAIT` であきらめる
pub fn input() -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut raw = String::new();
        let got = std::io::Read::read_to_string(&mut std::io::Read::take(std::io::stdin(), 8 << 20), &mut raw);
        let _ = tx.send(got.is_ok().then_some(raw));
    });
    rx.recv_timeout(WAIT).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "- 対象:古い枝\n- すること:枝を消す\n- 聞く理由:消すこと\n\n枝を消す。進めてよいですか?(いいよ/だめ/文で答える)";
    const B: &str = "- 対象:公開\n- すること:公開する\n\n公開する。進めてよいですか?(いいよ/だめ/文で答える)";

    #[test]
    fn a_reply_asks_only_in_the_fixed_form() {
        let short = "枝を消す。進めてよいですか?(いいよ/だめ/文で答える)";
        let less = A.replace("- 聞く理由:消すこと\n", "");
        // 開いている質問・返事・決まった形の数・形を通していない数
        let cases: Vec<(&str, &[&str], String, usize, usize)> = vec![
            ("聞いていない", &[], "終わりました。".into(), 0, 0),
            ("聞いていないが、開いた質問はある", &[A], "終わりました。".into(), 0, 0),
            ("全文が入っている", &[A], format!("お願いがあります。\n\n{A}\n\n急ぎません。"), 1, 0),
            ("行の終わりの空白と改行の違い", &[A], A.replace('\n', "  \r\n"), 1, 0),
            ("例としてコードに載せたうえで、全文も貼る", &[A], format!("```\n{A}\n```\n\n{A}"), 1, 0),
            ("問いの1行だけ", &[A], format!("前の件です。{short}"), 0, 1),
            ("項目が1つ抜けている", &[A], less, 0, 1),
            ("質問が開いていない(もう答えた)", &[], A.into(), 0, 1),
            ("2つとも全文", &[A, B], format!("{A}\n\n{B}"), 2, 0),
            ("2つのうち片方だけ全文", &[A, B], format!("{A}\n\n公開してもいいですか?"), 1, 1),
            ("全文のほかに、もう1つ聞いている", &[A], format!("{A}\n\nついでに出しても良いでしょうか?"), 1, 1),
            ("全角の ?", &[], "消してよいですか\u{ff1f}".into(), 0, 1),
            ("「」の中", &[], "リードが「消してもよいですか?」と聞いていました。".into(), 0, 0),
            ("入れ子の「」", &[], "「前に「消してよいですか?」と聞いた」とのことです。".into(), 0, 0),
            ("閉じ忘れの「のあと", &[], "「仮の名前のままです。\n\n消してもよいですか?".into(), 0, 1),
            ("引用", &[], "> 消してもよいですか?\n\n済みました。".into(), 0, 0),
            ("表", &[], "| 問い | 答え |\n|---|---|\n| 消してもよいですか? | はい |".into(), 0, 0),
            ("コード", &[], "```text\n消してもよいですか?\n```\n済みました。".into(), 0, 0),
            ("長い囲みの中の短い囲み", &[], "````\n```\n消してもよいですか?\n```\n````\n".into(), 0, 0),
            ("1行のコードのあと", &[], "```x``` のことです。\n消してもよいですか?".into(), 0, 1),
            ("言い回しが違う(見つけない)", &[], "進めますか?もらえますか?".into(), 0, 0),
            ("問いでない", &[], "これでよいです。いつでもよいですか".into(), 0, 0),
        ];
        for (what, open, text, formed, loose) in cases {
            let open: Vec<String> = open.iter().map(|s| s.to_string()).collect();
            assert_eq!(judge(&text, &open), Found { formed, loose }, "{what}");
        }
    }

    #[test]
    fn one_exchange_is_sent_back_once_even_beside_other_hooks() {
        use Did::*;
        // 前の返事(古いものから。止めたか、続けさせた返事か)と、もう止めたとみなすか
        let cases: &[(&[(Did, bool)], bool)] = &[
            (&[], false),
            (&[(Plain, false)], false),
            (&[(Stopped, false)], true),
            (&[(Stopped, false), (LetGo, true)], true),
            // 直ったあとに、ほかの hook が続けさせた
            (&[(Stopped, false), (Fixed, true)], true),
            (&[(Stopped, false), (NoCore, true)], true),
            (&[(Plain, false), (Stopped, true), (Fixed, true)], true),
            // 前のやりとりで止めたもの
            (&[(Stopped, false), (Fixed, true), (Plain, false)], false),
        ];
        for (before, want) in cases {
            let mut log = Vec::new();
            for (did, more) in *before {
                for (session, did) in [("me", *did), ("other", Stopped)] {
                    let l = Line {
                        v: LINE_VERSION,
                        at_ms: 1,
                        session: session.into(),
                        did,
                        more: *more,
                        formed: 0,
                        loose: 0,
                    };
                    log.extend(serde_json::to_vec(&l).unwrap());
                    log.push(b'\n');
                }
            }
            assert_eq!(sent_back(&log, "me").is_some(), *want, "{before:?}");
        }
    }

    #[test]
    fn a_reply_is_sent_back_only_once() {
        let f = |formed, loose| Found { formed, loose };
        for (f, sent, did) in [
            (f(0, 0), None, Did::Plain),
            (f(1, 0), None, Did::Fine),
            (f(1, 1), None, Did::Stopped),
            (f(0, 1), Some(true), Did::LetGo),
            (f(0, 1), Some(false), Did::LetGo),
            (f(1, 0), Some(true), Did::Fixed),
            (f(0, 0), Some(true), Did::Fixed),
            (f(1, 0), Some(false), Did::Fine),
            (f(0, 0), Some(false), Did::Plain),
        ] {
            assert_eq!(decide(f, sent), did, "{f:?} {sent:?}");
        }
    }
}
