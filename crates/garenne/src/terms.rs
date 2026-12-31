//! 使わないと決めた言葉(docs/terms.toml)が、人への質問に無いかを見る。
//!
//! 同じ表を、差分で足した行には scripts/terms.py が使う。言葉の数え方は、両方で同じにする。

use crate::proto::{Op, TaskAct};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;

/// ビルドのときに入れる
const TABLE: &str = include_str!("../../../docs/terms.toml");

/// 「」の中を見ないのは、この長さ(字)まで。長いものは、引用でなく自分の文とみなす
const QUOTE: usize = 20;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Table {
    term: Vec<Term>,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Term {
    avoid: String,
    instead: String,
    /// 当たっても直さない場合
    ok: Vec<String>,
    /// 数える所を絞る(無ければ、どこでも数える)
    kind: Option<Kind>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// 1つの言葉として使ったときだけ(前が漢字・カタカナでなく、後ろに助詞・句読点・行の終わりが続くとき)
    Alone,
    /// 名詞として使ったときだけ(後ろに助詞・句読点・行の終わりが続くとき)
    Noun,
}

fn parse(text: &str) -> Result<Vec<Term>> {
    let table: Table = toml::from_str(text).context("用語の表を読めない")?;
    ensure!(!table.term.is_empty(), "用語の表が空");
    let mut seen = BTreeSet::new();
    for t in &table.term {
        ensure!(!t.avoid.trim().is_empty() && !t.instead.trim().is_empty(), "用語の表に、空の言葉がある");
        ensure!(t.ok.iter().all(|o| o.contains(&t.avoid)), "用語の表の「{}」の ok に、その言葉が入っていない", t.avoid);
        ensure!(seen.insert(&t.avoid), "用語の表に「{}」が2回ある", t.avoid);
    }
    Ok(table.term)
}

/// 重なるものも含めた、出てくる所(バイト)
fn places<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
    text.char_indices().map(|(i, _)| i).filter(move |i| text[*i..].starts_with(word)).map(move |i| (i, i + word.len()))
}

/// 1文字目だけでは見分けられない助詞。scripts/terms.py と同じ
const PARTICLES: [&str; 5] = ["まで", "しか", "より", "ごと", "くらい"];

/// 漢字かカタカナ(前にあれば、別の言葉の途中)
fn joined(c: char) -> bool {
    matches!(c, '一'..='龠' | '々' | 'ァ'..='ヶ' | 'ー')
}

fn katakana(c: char) -> bool {
    matches!(c, 'ァ'..='ヴ' | 'ー')
}

impl Term {
    fn is_in(&self, text: &str) -> bool {
        let fine: Vec<_> = self.ok.iter().flat_map(|o| places(text, o)).collect();
        let whole = self.avoid.chars().all(katakana);
        places(text, &self.avoid).any(|(a, b)| {
            let inside = fine.iter().any(|(x, y)| *x <= a && b <= *y);
            let part = whole && (text[..a].ends_with(katakana) || text[b..].starts_with(katakana));
            // 後ろに来てよい、ひらがなの助詞。文字でないもの(句読点・空白・行の終わり)は、どれもよい
            let next = |particles: &str| {
                PARTICLES.iter().any(|p| text[b..].starts_with(p))
                    || text[b..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric() && !joined(c) || particles.contains(c))
            };
            let used = match self.kind {
                None => true,
                Some(Kind::Alone) => !text[..a].ends_with(joined) && next("のをがにはでともへやかよだな"),
                // 「や・か・よ・だ・な」は、動詞の続き(〜しやすい・〜しながら)と見分けられない
                Some(Kind::Noun) => next("をがはのにでともへ"),
            };
            !inside && !part && used
        })
    }
}

/// バッククォートの中と、「」で引用した短い言葉を除く。閉じていないものは残す(書き忘れで、あとの文を見落とさないように)
fn own_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(['`', '「']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (open, end) = if rest.starts_with('`') {
            let n = rest.len() - rest.trim_start_matches('`').len();
            (n, closing(&rest[n..], n).map(|e| n + e))
        } else {
            let n = '「'.len_utf8();
            let inner = rest[n..].split(['「', '」', '\n']).next().unwrap_or_default();
            let closed = rest[n + inner.len()..].starts_with('」') && inner.chars().count() <= QUOTE;
            (n, closed.then(|| n + inner.len() + '」'.len_utf8()))
        };
        // 前後の文字がつながって、別の言葉にならないように
        out.push(' ');
        rest = &rest[end.unwrap_or(open)..];
    }
    out + rest
}

/// `n` 個のバッククォートで閉じる所の終わり。3つより少なければ、同じ行の中だけを見る
fn closing(text: &str, n: usize) -> Option<usize> {
    let text = if n < 3 { text.split('\n').next().unwrap_or_default() } else { text };
    let mut at = 0;
    while let Some(i) = text[at..].find('`') {
        let run = text[at + i..].len() - text[at + i..].trim_start_matches('`').len();
        at += i + run;
        if run == n {
            return Some(at);
        }
    }
    None
}

/// 人への質問なら、使わないと決めた言葉が無いかを見る。送る側と、サーバーの両方で見る(どちらかが前のバージョンでも、見落とさない)
pub fn check_op(op: &Op) -> Result<()> {
    match op {
        Op::Ask { question, background, detail, blocks, choices, effects, .. } => check_question(
            [("質問", question.as_str())]
                .into_iter()
                .chain(choices.iter().map(|c| ("選択肢", c.as_str())))
                .chain(effects.iter().map(|e| ("効果", e.as_str())))
                .chain(detail.iter().map(|d| ("くわしいこと", d.as_str())))
                .chain(background.iter().map(|b| ("背景", b.as_str())))
                .chain(blocks.iter().map(|b| ("止まるもの", b.as_str()))),
        ),
        Op::AskPermit { draft, .. } => check_question(draft.texts()),
        // ワークフローが止まったことを人に聞く文(`garenne task word`)
        Op::TaskAct { act: TaskAct::Word { question, body, .. }, .. } => {
            check_question([("質問", question.as_str()), ("説明", body.as_str())])
        }
        _ => Ok(()),
    }
}

/// 人への質問の文(名前と中身の並び)に使わない言葉があれば、代わりの言葉を示して断る
pub fn check_question<'a>(parts: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<()> {
    // 表が壊れていれば、見ないまま送らずに断る
    let terms = parse(TABLE)?;
    let mut bad = Vec::new();
    for (name, text) in parts {
        let text = own_words(text);
        let hits = terms.iter().filter(|t| t.is_in(&text));
        bad.extend(hits.map(|t| format!("- {name}の「{}」→ {}", t.avoid, t.instead)));
    }
    if bad.is_empty() {
        return Ok(());
    }
    bail!(
        "質問を出していない。使わないと決めた言葉がある(docs/terms.toml):\n{}\n書き直して、もう一度聞く。言葉そのものを指すなら、「」({QUOTE} 字まで)かバッククォートで囲む",
        bad.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // このファイルも scripts/terms.py の検査を通るよう、使わない言葉は文字の番号で書く
    const BRANCH: &str = "\u{679d}";
    const LEAD: &str = "\u{30ea}\u{30fc}\u{30c9}";

    fn bad(text: &str) -> bool {
        check_question([("質問", text)]).is_err()
    }

    #[test]
    fn every_term_in_the_bundled_table_is_found_and_its_exceptions_are_not() {
        for t in parse(TABLE).unwrap() {
            let e = check_question([("選択肢", format!("これは、{}の話", t.avoid).as_str())]).unwrap_err().to_string();
            assert!(e.contains("選択肢の") && e.contains(&t.avoid) && e.contains(&t.instead), "{e}");
            for o in &t.ok {
                assert!(!bad(o), "{o}");
            }
        }
        // カタカナ語の中は数えない
        assert!(!bad(&format!("タスク{LEAD}・ス{LEAD}・ス{LEAD}ー")) && bad(&format!("この{LEAD}に")));
        assert!(bad(&format!("{BRANCH}分かれした{BRANCH}")));
    }

    #[test]
    fn a_narrowed_term_is_found_only_where_it_stands_as_a_word() {
        let (version, fix) = ("\u{7248}", "\u{76f4}\u{3057}");
        for text in [
            format!("前の{version}に戻す"),
            format!("新しい{version}"),
            format!("{version}\nを"),
            format!("{fix}を頼む"),
            format!("どの{version}?"),
            format!("古い{version} "),
            format!("この{version}から"),
            format!("前の{version}まで戻す"),
            format!("この{version}しか無い"),
            format!("古い{version}\r\n"),
        ] {
            assert!(bad(&text), "{text}");
        }
        for text in [
            format!("出{version}の話"),
            format!("{version}権の話"),
            format!("{fix}て送る"),
            format!("やり{fix}を頼む"),
            format!("{fix}ながら"),
            format!("{fix}やすい"),
        ] {
            assert!(!bad(&text), "{text}");
        }
    }

    #[test]
    fn only_short_quotes_and_closed_code_are_left_out() {
        let b = BRANCH;
        let long = "あ".repeat(QUOTE);
        for text in [
            format!("「{b}」と呼ぶ"),
            format!("「「{b}」」"),
            format!("`git {b}`"),
            format!("``a`{b}``"),
            format!("```\n{b}\n```\n"),
        ] {
            assert!(!bad(&text), "{text}");
        }
        for text in [
            format!("「{long}{b}」"),
            format!("「{b}"),
            format!("「a\n{b}」"),
            format!("`{b}"),
            format!("`a\n{b}`"),
            format!("`a`{b}`b`"),
            format!("「a」{b}「b」"),
        ] {
            assert!(bad(&text), "{text}");
        }
    }

    #[test]
    fn a_broken_table_is_refused() {
        let good = "avoid = \"a\"\ninstead = \"b\"\nok = []\n";
        assert!(parse(&format!("[[term]]\n{good}")).is_ok());
        for text in [
            String::new(),
            "term = []".into(),
            "[[term]]\navoid = \"a\"\ninstead = \"b\"\n".into(),
            format!("[[term]]\n{good}more = 1\n"),
            format!("[[term]]\n{good}kind = \"any\"\n"),
            "[[term]]\navoid = \"\"\ninstead = \"b\"\nok = []\n".into(),
            "[[term]]\navoid = \"a\"\ninstead = \"b\"\nok = [\"c\"]\n".into(),
            format!("[[term]]\n{good}[[term]]\n{good}"),
        ] {
            assert!(parse(&text).is_err(), "{text}");
        }
    }
}
