//! チケットをクラウドのセッションに出すかの決まりと、頼む文。
//!
//! 出すかは [`decide`] だけが決める。外に触らない計算で、同じ入力なら同じ答えになる(AI には判断させない)。仕事が要るものと、
//! クラウドが持つものは、`places` の言葉で比べる。クラウドのセッションは、本体からは立てない(窓口が、[`prompt`] の文で立てる)。

use crate::places::{self, By, Need, Offer, Ran, Space};
use crate::ticket::{State, Ticket};
use anyhow::Context;
use serde::{Deserialize, Serialize};

/// 記録に残す、実行先の名前
pub const CLOUD: &str = "cloud";

/// どこでできるか
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(extend("x-other" = true))]
pub enum Where {
    /// この Mac が要る(画面・Xcode・人のファイルなど)
    Mac,
    /// どこでもできる(Linux で試せる)
    Anywhere,
    /// 決まっていない。どちらかだと思わない(知らない値も、こう読む)
    #[default]
    #[serde(other)]
    Undecided,
}

impl Where {
    pub fn label(self) -> &'static str {
        match self {
            Where::Mac => "この Mac が要る",
            Where::Anywhere => "どこでも",
            Where::Undecided => "決まっていない",
        }
    }

    pub fn undecided(&self) -> bool {
        *self == Where::Undecided
    }
}

/// `cloud.toml`(無ければ既定で動く)。`tickets.toml` に足すと、知らない項目を断る前の版の本体が、`tickets.toml` ごと読めなくなる
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// クラウドに出しておく数の上限(0 なら出さない)
    pub max: usize,
    /// 未依頼のまま、これだけ過ぎたら、もう1度知らせる(分)
    pub remind_minutes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max: 3, remind_minutes: 30 }
    }
}

impl Limits {
    pub fn load() -> anyhow::Result<Limits> {
        let Some(p) = crate::config_dir().map(|d| d.join("cloud.toml")) else { return Ok(Limits::default()) };
        let what = || format!("{} が読めない", p.display());
        let Some(text) = crate::read_setting(&p).with_context(what)? else { return Ok(Limits::default()) };
        toml::from_str(&text).with_context(what)
    }

    pub fn remind_ms(&self) -> u64 {
        self.remind_minutes.saturating_mul(60_000)
    }
}

/// クラウドに出さないわけの種類(あとで数える)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(extend("x-other" = true))]
pub enum StayKind {
    /// 着手してよいと人が言っていないか、もう未着手でない
    NotAllowed,
    /// 先に済ませるものが残っている
    Waiting,
    /// 人か窓口が、手元に戻した
    Returned,
    /// この Mac が要る
    NeedsMac,
    /// 公開かどうかを確かめられない
    Unverified,
    /// 公開のリポジトリでない
    Private,
    /// どこでできるかが決まっていない
    Undecided,
    /// 上限まで出している
    Full,
    /// 知らない種類(新しい版が書いた)
    #[serde(other)]
    Unknown,
}

/// 出さないと決めたわけ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Stay {
    pub kind: StayKind,
    pub why: String,
}

/// クラウドに出すと決めたこと。セッションの番号(`ran.sent`)が無いあいだは「クラウドに未依頼」。頼む文を渡したあとは、セッションが
/// もう立っているかもしれないので、番号が無くても、書くか戻すまで取りやめない
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Out {
    #[serde(flatten)]
    pub ran: Ran,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 頼む文を、最後に渡した時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_ms: Option<u64>,
}

impl Out {
    /// まだ何も出していない(頼む文も渡していない)か
    pub fn turn(&self) -> bool {
        self.ran.sent.is_none() && self.handed_ms.is_none()
    }

    /// 未依頼になった時刻
    pub fn since(&self) -> u64 {
        self.ran.at_ms.unwrap_or(0)
    }
}

/// 記録に残す、クラウドに出すことについての出来事(時刻は、記録の行にある)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "did", rename_all = "snake_case")]
pub enum Did {
    /// 出すと決めた(未依頼になった)
    Turn { ran: Ran },
    /// 出さないと決めた
    Stay { stay: Stay },
    /// 窓口か人に、頼む文を渡した
    Handed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// 始めてよいという人の言葉
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// 窓口か人が、セッションを立てて書いた
    Sent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        session: String,
        branch: String,
        /// 始めてよいという人の言葉
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// 取りやめた
    Back {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        why: String,
        /// 手元に戻すと人か窓口が決めた(どこでできるかを付け直すまで、また未依頼にしない)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
        /// 手放したセッション(本体からは止められない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
}

/// 公開のリポジトリなら、いまの origin。確かめられなければ、そのわけ
pub type Public = Result<Option<crate::github::Hub>, String>;

/// 振り分けに使うもの
pub struct Look<'a> {
    pub ticket: &'a Ticket,
    /// 先に済ませるもののうち、残っているもの
    pub waiting: Vec<String>,
    /// 公開のリポジトリか。確かめられなければ、そのわけ
    pub public: Result<bool, String>,
    /// クラウドに出してある数(未依頼のものも、場所を取っているとみなして数える)
    pub out: usize,
    pub max: usize,
}

/// クラウドに出すか。出さないなら、そのわけ(いくつもあれば、上限よりも、待っても変わらないものを先に出す)
pub fn decide(l: &Look) -> Result<Ran, Stay> {
    let stay = |kind, why: String| Err(Stay { kind, why });
    let t = l.ticket;
    if t.state != State::Todo || !t.allowed() {
        return stay(StayKind::NotAllowed, "着手してよいと人が言った未着手のものでない".into());
    }
    if !l.waiting.is_empty() {
        return stay(StayKind::Waiting, format!("先に済ませるものが残っている: {}", l.waiting.join("・")));
    }
    if t.returned {
        return stay(StayKind::Returned, "人かメインエージェントが手元に戻した".into());
    }
    let need = |word: &str, value: &str| Need { word: word.into(), value: value.into() };
    let (kind, needs) = match (t.place, &l.public) {
        (Where::Mac, _) => (StayKind::NeedsMac, vec![need("os", "macos")]),
        (_, Err(why)) => return stay(StayKind::Unverified, format!("公開のリポジトリか確かめられない({why})")),
        (_, Ok(true)) => (StayKind::Private, vec![need("data", "public")]),
        (_, Ok(false)) => (StayKind::Private, vec![need("data", "private")]),
    };
    let space = match l.out < l.max {
        true => Space::Free,
        false => Space::Busy(format!("クラウドに頼むものが {} 件あり、上限({} 件)に達している", l.out, l.max)),
    };
    let facts = [("os", "linux"), ("data", "public")].map(|(k, v)| (k.to_string(), v.to_string())).into();
    let hold = match places::choose(&needs, &[Offer { name: CLOUD.into(), facts, space }], None) {
        // 待てば空くのでないなら、クラウドではできない
        Err(h) if !h.passing => return stay(kind, h.not.into_iter().map(|n| n.1).collect::<Vec<_>>().join("・")),
        got => got.err(),
    };
    if t.place.undecided() {
        return stay(StayKind::Undecided, "どこでできるかが決まっていない".into());
    }
    if let Some(h) = hold {
        return stay(StayKind::Full, h.not.into_iter().map(|n| n.1).collect::<Vec<_>>().join("・"));
    }
    Ok(Ran {
        at: CLOUD.into(),
        by: By::Auto,
        why: "公開のリポジトリの、どこでもできる未着手のもので、クラウドに出せる数に空きがある".into(),
        at_ms: None,
        sent: None,
        tree: None,
    })
}

/// クラウドのセッションに頼む文。`repo` は GitHub の `持ち主/名前`、`branch` は使わせるブランチ
pub fn prompt(t: &Ticket, repo: &str, branch: &str) -> String {
    let mut s = format!("リポジトリ {repo} で、次の仕事をしてください(チケット {})。\n\n# {}\n", t.id, t.title);
    if let Some(c) = &t.change {
        s.push_str(&format!("\n済むと変わること: {c}\n"));
    }
    if let Some(b) = &t.body {
        s.push_str(&format!("\n{b}\n"));
    }
    s.push_str(&format!(
        "\n# いつも守る決まり\n\n\
         - はじめに、専用のブランチ {branch} を既定のブランチから切り、空のコミットを1つ作って push できることを確かめる。push できなければ、そこで止めて、わけを最後の返事に書く。\n\
         - 既定のブランチ(main)へ直接 push しない。force push はしない。\n\
         - 作るのは、下書きの PR まで。マージしない。\n\
         - 確かめていないことを、確かめたと書かない。確かめられなかったことは、そう書く。\n\
         - .github・.garenne・docs/SECURITY.md は変えない。\n\
         - リポジトリの決まり(AGENTS.md・CLAUDE.md)があれば、先に読んで従う。\n"
    ));
    s
}

/// `text` の中の、手元のパスに見えるもの(クラウドのセッションには無い)
pub fn local_paths(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    // 空白のほか、文の中の区切り(引用符・かっこ・句読点)で切る
    let end = |c: char| c.is_whitespace() || "\"'`<>()[]{}「」『』()、。,,;;".contains(c);
    for (i, _) in text.match_indices(['/', '~']) {
        let rest = &text[i..];
        // `https://example.com/Users/…` のような、ほかの道の途中のものは除く
        let head = text[..i].chars().next_back().is_none_or(|c| !(c.is_ascii_alphanumeric() || "/._-~".contains(c)));
        if head && ["/Users/", "/home/", "/Volumes/", "/private/", "~/"].iter().any(|p| rest.starts_with(p)) {
            let path = &rest[..rest.find(end).unwrap_or(rest.len())];
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 人が書いた未着手のチケット(`more` を足す)
    fn ticket(more: serde_json::Value) -> Ticket {
        let mut v = json!({ "id": "tk-a", "title": "題", "repo": "/r", "state": "todo", "place": "anywhere" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn only_work_that_meets_everything_goes_to_the_cloud() {
        use StayKind::*;
        let (yes, no, unknown) = (|| Ok(true), || Ok(false), || Err("gh が無い".to_string()));
        let waits = || vec!["tk-b".to_string()];
        let place = |p: &str| json!({ "place": p });
        let gone = json!({ "by": "claude-dddddd" });
        // (足す欄, 残っている先のもの, 公開か, 出してある数, 上限, 出さないわけ)
        for (more, waiting, public, out, max, want) in [
            (json!({}), vec![], yes(), 0, 3, None),
            (json!({}), vec![], yes(), 2, 3, None),
            // どれか1つでも欠ければ、出さない
            (json!({ "state": "candidate" }), vec![], yes(), 0, 3, Some(NotAllowed)),
            (json!({ "state": "assigned" }), vec![], yes(), 0, 3, Some(NotAllowed)),
            (json!({ "state": "done" }), vec![], yes(), 0, 3, Some(NotAllowed)),
            (gone, vec![], yes(), 0, 3, Some(NotAllowed)),
            (json!({}), waits(), yes(), 0, 3, Some(Waiting)),
            (json!({ "returned": true }), vec![], yes(), 0, 3, Some(Returned)),
            (place("mac"), vec![], yes(), 0, 3, Some(NeedsMac)),
            (json!({}), vec![], no(), 0, 3, Some(Private)),
            (json!({}), vec![], unknown(), 0, 3, Some(Unverified)),
            (place("undecided"), vec![], yes(), 0, 3, Some(Undecided)),
            // 知らない値は、決まっていないとみなす
            (place("moon"), vec![], yes(), 0, 3, Some(Undecided)),
            (json!({}), vec![], yes(), 3, 3, Some(Full)),
            (json!({}), vec![], yes(), 0, 0, Some(Full)),
            // いくつも欠けるなら、待っても変わらないものを先に出す。非公開なら、どこでできるかを聞かない
            (place("mac"), vec![], unknown(), 3, 3, Some(NeedsMac)),
            (place("undecided"), vec![], no(), 3, 3, Some(Private)),
            (place("undecided"), vec![], unknown(), 0, 3, Some(Unverified)),
            (json!({}), vec![], no(), 3, 3, Some(Private)),
            (place("undecided"), vec![], yes(), 3, 3, Some(Undecided)),
        ] {
            let t = ticket(more.clone());
            let look = Look { ticket: &t, waiting, public, out, max };
            let got = decide(&look);
            assert_eq!(got.as_ref().err().map(|s| s.kind), want, "{more} {:?} {out}/{max}", look.public);
            assert!(got.as_ref().err().is_none_or(|s| !s.why.is_empty()), "{got:?}");
            // 同じ入力なら、同じ答え
            assert_eq!(got, decide(&look));
        }
    }

    #[test]
    fn the_prompt_carries_the_rules_and_local_paths_are_found() {
        let t = ticket(json!({ "body": "説明の文", "change": "速くなる" }));
        let p = prompt(&t, "o/r", "o/cloud-tk-a");
        for part in [
            "o/r",
            "題",
            "説明の文",
            "速くなる",
            "ブランチ o/cloud-tk-a",
            "空のコミット",
            "直接 push しない",
            "force push はしない",
            "下書きの PR まで",
            "マージしない",
            "確かめたと書かない",
            ".github・.garenne・docs/SECURITY.md",
        ] {
            assert!(p.contains(part), "{part}: {p}");
        }
        assert_eq!(
            local_paths("「/Users/me/a b」と ~/x.md、/Users/me/a を見る(/Volumes/D/y)"),
            ["/Users/me/a", "~/x.md", "/Volumes/D/y"]
        );
        assert!(local_paths("https://example.com/Users/x と src/home/a.rs と crates/a と a~/b").is_empty());
    }
}
