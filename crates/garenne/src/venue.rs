//! 実行先:列に入る処理(検査・組み立て・試し)と、看板の仕事を、どこで動かすか。
//!
//! 要ることと、実行先のできることを突き合わせ、満たすものの中から、空いているところを選ぶ。選ぶのは外に触らない計算だけで、
//! 同じ入力なら同じ答えになる。満たすものが無ければ、わけを返して待つ(要ることを勝手に緩めない)。

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// 実行先
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Venue {
    /// 手元の Mac
    Here,
    /// 検査専用の別の Mac
    Far,
    /// Claude のクラウド
    Cloud,
    /// GitHub の検査
    Github,
}

impl Venue {
    pub fn label(self) -> &'static str {
        match self {
            Venue::Here => "この Mac",
            Venue::Far => "Mac mini",
            Venue::Cloud => "クラウド",
            Venue::Github => "GitHub の検査",
        }
    }
}

/// 要ることと、できること。同じ言葉で書いて突き合わせる
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    Macos,
    Linux,
    Xcode,
    /// 画面に窓を出す
    Screen,
    /// 新しい実行ファイルを作って動かす(手元の Mac では、macOS の「検証中」の窓が人の画面に出る)
    Build,
    /// 人のファイル・人のアプリ・署名・手元の秘密(1Password など)に触れる
    HumanFiles,
    /// 非公開のものを読む
    Private,
    /// Claude のログイン
    Claude,
    /// Codex のログイン
    Codex,
}

impl Need {
    fn label(self) -> &'static str {
        match self {
            Need::Macos => "macOS",
            Need::Linux => "Linux",
            Need::Xcode => "Xcode",
            Need::Screen => "画面",
            Need::Build => "新しい実行ファイルを作って動かす場所",
            Need::HumanFiles => "この Mac のファイルや秘密",
            Need::Private => "非公開のもの",
            Need::Claude => "Claude のログイン",
            Need::Codex => "Codex のログイン",
        }
    }
}

/// いま空いているか。文は、人に見せるわけ
#[derive(Clone, Debug, PartialEq)]
pub enum Space {
    Free,
    /// 待てば空く
    Busy(String),
    /// だれかが直すまで使えない
    Down(String),
}

/// 実行先の、いまの様子
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub at: Venue,
    pub can: BTreeSet<Need>,
    pub space: Space,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// おまかせ
    Auto,
    Human,
}

/// 決めたこと
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub at: Venue,
    pub by: By,
    pub why: String,
    /// 選ばなかった先と、そのわけ
    pub not: Vec<(Venue, String)>,
}

/// 決まらない
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    /// 待てば空く。偽なら、だれかが直すか選び直すまで進まない(できる先が無い・使えない)
    pub passing: bool,
    pub why: String,
    pub not: Vec<(Venue, String)>,
}

/// どこで動かしたか。列の記録とチケットの記録の両方に、同じ形で入れる(無ければ、手元の Mac)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ran {
    pub at: Venue,
    pub by: By,
    pub why: String,
    /// 決めた時刻(まわりの行に時刻があれば無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    /// 向こうでの番号(頼みの番号・セッション・実行の番号)。決めてから送り出すまでのあいだは無い
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// 流した中身の、git の tree の番号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
}

/// `needs` を満たす先から選ぶ。`offers` は、選びたい順。`human` は人が指した先(空きによらずそこに決める。できないことや、使えない
/// ことがあれば、ほかへは回さずに待つ)
pub fn choose(needs: &BTreeSet<Need>, offers: &[Offer], human: Option<Venue>) -> Result<Chosen, Hold> {
    let mut not = Vec::new();
    let mut free = None;
    let mut busy = Vec::new();
    for o in offers {
        if human.is_some_and(|h| h != o.at) {
            not.push((o.at, "ほかを指した".to_string()));
            continue;
        }
        let lacks: Vec<_> = needs.difference(&o.can).map(|n| n.label()).collect();
        if !lacks.is_empty() {
            not.push((o.at, format!("{}が無いか、使えない", lacks.join("・"))));
            continue;
        }
        match &o.space {
            Space::Down(why) => not.push((o.at, why.clone())),
            Space::Busy(why) if human.is_none() => {
                busy.push(o.at);
                not.push((o.at, why.clone()));
            }
            _ if free.is_none() => free = Some(o.at),
            _ => not.push((o.at, "先に選ぶところが空いている".into())),
        }
    }
    if let Some(at) = free {
        let (by, why) = match human {
            Some(_) => (By::Human, "人が指した".into()),
            None => (By::Auto, "要ることを満たし、空いている".into()),
        };
        return Ok(Chosen { at, by, why, not });
    }
    let tell = |v: &(Venue, String)| format!("{}:{}", v.0.label(), v.1);
    let why = match human {
        // 指していない先のわけは、並べない
        Some(h) => not.iter().find(|n| n.0 == h).map_or_else(|| format!("{}は、用意していない", h.label()), tell),
        None if not.is_empty() => "動かせるところが、まだ無い".into(),
        None => not.iter().map(tell).collect::<Vec<_>>().join("。"),
    };
    Err(Hold { passing: !busy.is_empty(), why, not })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Need::*;
    use Venue::*;

    fn offer(at: Venue, can: &[Need], space: Space) -> Offer {
        Offer { at, can: can.iter().copied().collect(), space }
    }

    fn needs(n: &[Need]) -> BTreeSet<Need> {
        n.iter().copied().collect()
    }

    #[test]
    fn work_goes_only_where_it_can_be_done() {
        let busy = || Space::Busy("1つ動いている".into());
        let down = || Space::Down("つながらない".into());
        // 別の Mac を用意したあとの、手元の Mac(新しい実行ファイルは作らない)
        let all = |far: Space| {
            [offer(Here, &[Macos, Xcode, Screen, HumanFiles], Space::Free), offer(Far, &[Macos, Xcode, Build], far)]
        };
        let at = |n: &[Need], far: Space, human| choose(&needs(n), &all(far), human).map(|c| (c.at, c.by));

        assert_eq!(at(&[Macos], Space::Free, None), Ok((Here, By::Auto)));
        assert_eq!(at(&[Build], Space::Free, None), Ok((Far, By::Auto)));
        // 使えなくても、できないところへは回さない。待てば空くのかが分かる
        let hold = |r: Result<_, Hold>| r.unwrap_err();
        let h = hold(at(&[Build], busy(), None));
        assert!(h.passing && h.why.contains("Mac mini:1つ動いている") && h.why.contains("この Mac:"), "{h:?}");
        assert!(!hold(at(&[Build], down(), None)).passing);
        assert!(!hold(at(&[Build, Screen], Space::Free, None)).passing);
        assert_eq!(hold(choose(&needs(&[]), &[], None)).why, "動かせるところが、まだ無い");

        // 人が指したら、混んでいてもそこに決める。できないこと・使えないことは、わけを出して待つ
        assert_eq!(at(&[Build], busy(), Some(Far)), Ok((Far, By::Human)));
        let h = hold(at(&[Build], Space::Free, Some(Here)));
        assert!(!h.passing && h.why.starts_with("この Mac:") && !h.why.contains("Mac mini"), "{h:?}");
        assert!(!hold(at(&[Macos], down(), Some(Far))).passing);
        assert!(hold(at(&[], Space::Free, Some(Cloud))).why.contains("用意していない"));
    }

    #[test]
    fn a_record_without_a_number_is_not_sent_yet() {
        let r = Ran { at: Cloud, by: By::Auto, why: "空き".into(), at_ms: None, sent: None, tree: None };
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(text, r#"{"at":"cloud","by":"auto","why":"空き"}"#);
        let sent = r#"{"at":"far","by":"human","why":"x","at_ms":5,"ref":"ab","tree":"t"}"#;
        let r: Ran = serde_json::from_str(sent).unwrap();
        assert_eq!(
            (r.sent.as_deref(), r.tree.as_deref(), serde_json::to_string(&r).unwrap().as_str()),
            (Some("ab"), Some("t"), sent)
        );
    }
}
