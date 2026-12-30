//! 人に許しを聞く、項目の決まった質問(`garenne ask permit`)。
//!
//! 欠けた項目があれば送らない。PR の題・head・検査・変えたファイルは、聞く側に書かせず、GitHub から取る。PR への許しは、聞いたときの
//! head だけのもので、動いたら取り下げる。マージの段の許し([`crate::permit`])は、ここでは作らない。

use crate::github::{PrCard, one_line as other_line};
use crate::question::one_line;
use crate::scope::{Kind, Level, RULES, Table};
use crate::ticket::Ticket;
use serde::{Deserialize, Serialize};

/// 選べる答え(と、文で答える [`crate::ask::OTHER`])
pub const YES: &str = "yes";
pub const NO: &str = "no";

/// 見せるファイルの数の上限
const MAX_FILES: usize = 8;

/// 聞く側が書いたもの(まだ確かめていない)
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Draft {
    pub target: String,
    pub what: String,
    /// 任せる範囲の表の、決まりの名前
    pub reasons: Vec<String>,
    pub yes: String,
    pub no: String,
    pub silence: String,
    pub change: String,
    pub harm: String,
}

/// 項目の名前と、CLI の書き方
const ITEMS: [(&str, &str); 8] = [
    ("対象", "--target <PR の URL・チケットの ID・文>"),
    ("すること", "--do <1行>"),
    ("聞く理由", "--reason <決まりの名前>"),
    ("「いいよ」なら起きること", "--if-yes <1行>"),
    ("「だめ」なら起きること", "--if-no <1行>"),
    ("答えが無いまま", "--silence wait か --silence <取り下げる時刻>"),
    ("変わること", "--change <1行>"),
    ("悪くなること", "--harm <1行。無ければ「無い」>"),
];

/// 何についての許しか
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Target {
    Pr(Pr),
    Ticket { id: String, title: String },
    Text { text: String },
}

/// GitHub から取った、PR の様子
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Pr {
    pub url: String,
    pub title: String,
    pub head: String,
    pub draft: bool,
    /// 通った検査の数と、落ちたもの・終わっていないもの・飛ばされた必須のもの
    pub passed: usize,
    pub failed: Vec<String>,
    pub waiting: Vec<String>,
    pub skipped: Vec<String>,
    /// 変えたファイルの数と、はじめのいくつか・守りに関わるもの
    pub files: usize,
    pub some: Vec<String>,
    pub guards: Vec<String>,
}

impl Pr {
    pub fn new(c: &PrCard) -> Pr {
        let of = |f: &dyn Fn(&&crate::github::Check) -> bool| {
            c.seen.checks.iter().filter(f).map(|x| other_line(&x.name)).collect::<Vec<_>>()
        };
        let skipped = of(&|x| x.required && x.skipped);
        let mut waiting = of(&|x| x.ok.is_none());
        if waiting.is_empty() && c.seen.running > 0 {
            waiting.push(format!("流れているワークフロー {} つ", c.seen.running));
        }
        Pr {
            url: c.url.clone(),
            title: other_line(&c.title),
            head: c.seen.head.clone(),
            draft: c.seen.draft,
            passed: c.seen.checks.iter().filter(|x| x.ok == Some(true) && !x.skipped).count(),
            failed: of(&|x| x.ok == Some(false)),
            waiting,
            skipped,
            files: c.files.len(),
            some: c.files.iter().take(MAX_FILES).map(|f| other_line(f)).collect(),
            guards: c
                .files
                .iter()
                .chain(&c.before)
                .filter(|f| crate::permit::guards(f))
                .map(|f| other_line(f))
                .collect(),
        }
    }

    /// 本体が見て分かる、「注意の要るマージ」に当たるところ
    fn careful(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.guards.is_empty() {
            out.push(format!("守りに関わるファイル({})を変えている", some(&self.guards)));
        }
        if !self.failed.is_empty() {
            out.push(format!("落ちた検査({})がある", some(&self.failed)));
        }
        if !self.waiting.is_empty() {
            out.push(format!("終わっていない検査({})がある", some(&self.waiting)));
        }
        if !self.skipped.is_empty() {
            out.push(format!("必須の検査({})が、流されずに飛ばされた", some(&self.skipped)));
        }
        if self.passed == 0 && self.failed.is_empty() && self.waiting.is_empty() {
            out.push("通った検査が無い".into());
        }
        out
    }

    /// 「注意の要るマージ」に当たるのに、選んだ決まりに入っていないなら、そのわけ。`level` は、いまの表でのその決まり
    pub fn unsaid(&self, reasons: &[Kind], level: Level) -> Option<String> {
        let merge = reasons.iter().any(|k| !NOT_MERGE.contains(k)) && !reasons.contains(&Kind::MergeOther);
        Some(self.careful()).filter(|f| merge && level == Level::Ask && !f.is_empty()).map(|f| f.join("、"))
    }

    fn checks(&self) -> String {
        let mut out = vec![format!("{} つ通った", self.passed)];
        for (what, l) in
            [("落ちた", &self.failed), ("終わっていない", &self.waiting), ("必須なのに飛ばされた", &self.skipped)]
        {
            if !l.is_empty() {
                out.push(format!("{what}: {}", some(l)));
            }
        }
        out.join("。")
    }
}

fn some(l: &[String]) -> String {
    let left = l.len().saturating_sub(MAX_FILES);
    let more = if left > 0 { format!(" ほか {left}") } else { String::new() };
    l.iter().take(MAX_FILES).cloned().collect::<Vec<_>>().join("・") + &more
}

/// 確かめ終えた、人に見せるもの
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Form {
    pub target: Target,
    pub what: String,
    pub reasons: Vec<Kind>,
    pub yes: String,
    pub no: String,
    /// 答えが無ければ、取り下げる時刻(無ければ待ち続ける)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    pub change: String,
    pub harm: String,
}

/// 決まりを、設定の名前か、人に見せる短い名前から引く
fn kind(name: &str) -> Option<Kind> {
    RULES.iter().find(|r| r.name == name.trim() || r.kind.name() == name.trim()).map(|r| r.kind)
}

/// PR のマージでないことの許しにも使う決まり(これだけなら、「注意の要るマージ」を求めない。当たるところは、文にいつも出す)
const NOT_MERGE: [Kind; 5] = [Kind::PrMeta, Kind::Post, Kind::Request, Kind::Tickets, Kind::Publish];
/// PR にしか当たらない決まり
const ONLY_PR: [Kind; 3] = [Kind::Merge, Kind::MergeOther, Kind::PrMeta];

impl Draft {
    /// 人が読む文と、その項目の名前(決まりの名前と、答えが無いときの決め方は、選ぶものなので入れない)
    pub fn texts(&self) -> [(&'static str, &str); 6] {
        let all = [&self.target, &self.what, &self.yes, &self.no, &self.change, &self.harm];
        let names = [0, 1, 3, 4, 6, 7].map(|i: usize| ITEMS[i].0);
        std::array::from_fn(|i| (names[i], all[i].as_str()))
    }

    /// PR の URL か
    pub fn pr(&self) -> Option<&str> {
        Some(self.target.trim()).filter(|t| t.starts_with("https://") && t.contains("/pull/") && !t.contains(' '))
    }

    /// 欠けた項目(全部を一度に返す)
    pub fn missing(&self) -> Vec<String> {
        let empty = [
            self.target.trim().is_empty(),
            self.what.trim().is_empty(),
            self.reasons.iter().all(|r| r.trim().is_empty()),
            self.yes.trim().is_empty(),
            self.no.trim().is_empty(),
            self.silence.trim().is_empty(),
            self.change.trim().is_empty(),
            self.harm.trim().is_empty(),
        ];
        let lacks = ITEMS.iter().zip(empty).filter(|(_, e)| *e);
        lacks.map(|((name, how), _)| format!("「{name}」が無い({how})")).collect()
    }

    /// 確かめる。だめなら、直すところの全部を返す。`repo` は対象の PR の `owner/repo`、`now` は今の時刻
    pub fn check(&self, target: Target, table: &Table, repo: Option<&str>, now: u64) -> Result<Form, Vec<String>> {
        let mut why = self.missing();
        let mut line = |s: &str, name: &str| {
            let got = one_line(s, &format!("「{name}」"));
            match got {
                Ok(s) => crate::visible_line(&s),
                Err(_) if s.trim().is_empty() => String::new(),
                Err(e) => {
                    why.push(format!("{e:#}"));
                    String::new()
                }
            }
        };
        let what = line(&self.what, ITEMS[1].0);
        let (yes, no) = (line(&self.yes, ITEMS[3].0), line(&self.no, ITEMS[4].0));
        let (change, harm) = (line(&self.change, ITEMS[6].0), line(&self.harm, ITEMS[7].0));
        // リポジトリが分からなければ、いちばん慎重なもの
        let level = |k| repo.map_or_else(|| table.careful(k), |r| table.level(k, Some(r)));
        let usable: Vec<&str> = RULES.iter().filter(|r| level(r.kind) == Level::Ask).map(|r| r.name).collect();
        let mut reasons: Vec<Kind> = Vec::new();
        for r in self.reasons.iter().filter(|r| !r.trim().is_empty()) {
            match kind(r) {
                Some(k) if level(k) != Level::Ask => why.push(format!(
                    "「{}」は、任せる範囲の表では「{}」なので、聞く理由にならない。聞かずに進めてよいものかもしれない(`garenne scope`)",
                    k.rule().name,
                    level(k).label()
                )),
                Some(k) if ONLY_PR.contains(&k) && !matches!(target, Target::Pr(_)) => {
                    why.push(format!("「{}」は、対象が PR のときだけ選べる(--target に PR の URL)", k.rule().name));
                }
                Some(k) if !reasons.contains(&k) => reasons.push(k),
                Some(_) => {}
                None => why.push(format!(
                    "「{}」という決まりは無い。自由な文では受け付けない。選べるのは:{}",
                    crate::visible_line(r.trim()),
                    usable.join("、")
                )),
            }
        }
        if let Target::Pr(p) = &target
            && let Some(found) = p.unsaid(&reasons, level(Kind::MergeOther))
        {
            why.push(format!("この PR は、{found}。聞く理由に「{}」も選ぶ", Kind::MergeOther.rule().name));
        }
        let until_ms = match self.silence.trim() {
            "" | "wait" => None,
            t => {
                let at = crate::routine::parse_time(t, now);
                if at.is_none() {
                    why.push(format!(
                        "「{}」の書き方が違う:{}。wait(待ち続ける)か、これからの時刻(18:00 か 2027-01-02 09:00)",
                        ITEMS[5].0,
                        crate::visible_line(t)
                    ));
                }
                at
            }
        };
        if why.is_empty() { Ok(Form { target, what, reasons, yes, no, until_ms, change, harm }) } else { Err(why) }
    }

    /// PR でない対象
    pub fn plain(&self, tickets: impl Fn(&str) -> Option<Ticket>) -> Result<Target, String> {
        let t = self.target.trim();
        if t.starts_with("tk-") && !t.contains(char::is_whitespace) {
            let k = tickets(t).ok_or_else(|| format!("「対象」のチケット {} が無い", crate::visible_line(t)))?;
            return Ok(Target::Ticket { id: k.id.clone(), title: crate::visible_line(&k.title) });
        }
        if t.starts_with("https://github.com/") && t.contains("/pull/") {
            return Err("「対象」が PR なら、URL だけを書く".into());
        }
        let text =
            if t.is_empty() { Ok(String::new()) } else { one_line(t, "「対象」").map_err(|e| format!("{e:#}")) };
        Ok(Target::Text { text: crate::visible_line(&text?) })
    }
}

impl Form {
    pub fn pr(&self) -> Option<&Pr> {
        match &self.target {
            Target::Pr(p) => Some(p),
            _ => None,
        }
    }

    /// 同じ対象に、同じことを聞いているか
    pub fn same(&self, o: &Form) -> bool {
        let at = match (self.pr(), o.pr()) {
            (Some(a), Some(b)) => a.url == b.url,
            _ => self.target == o.target,
        };
        at && self.what == o.what
    }

    pub fn question(&self) -> String {
        format!("{}。進めてよいですか?", self.what.trim_end_matches(['。', '.']))
    }

    /// 人に見せる文。形はいつも同じで、全部の項目が出る。窓口は、これをそのまま会話に貼る
    pub fn text(&self) -> String {
        let mut out = Vec::new();
        match &self.target {
            Target::Pr(p) => {
                let draft = if p.draft { "(下書き)" } else { "" };
                out.push(format!("対象:PR「{}」{draft} {}", p.title, p.url));
                out.push(format!(
                    "  - commit:{}(この中身だけの許し。動いたら聞き直す)",
                    &p.head[..p.head.len().min(12)]
                ));
                out.push(format!("  - 検査:{}", p.checks()));
                let left = p.files.saturating_sub(p.some.len());
                let more = if left > 0 { format!(" ほか {left}") } else { String::new() };
                out.push(format!("  - 変えたファイル:{} 個({}{more})", p.files, p.some.join("・")));
            }
            // 人には ID を見せない
            Target::Ticket { title, .. } => out.push(format!("対象:チケット「{title}」")),
            Target::Text { text } => out.push(format!("対象:{text}")),
        }
        out.push(format!("すること:{}", self.what));
        let why: Vec<&str> = self.reasons.iter().map(|k| k.rule().name).collect();
        out.push(format!("聞く理由:{}", why.join("、")));
        // 選んだ決まりが何でも、本体が見て分かったことは、いつも出す
        if let Some(found) = self.pr().map(Pr::careful).filter(|f| !f.is_empty()) {
            out.push(format!("  - garenne が見て分かったこと:{}", found.join("。")));
        }
        out.push(format!("変わること:{}", self.change));
        out.push(format!("悪くなること:{}", self.harm));
        out.push(format!("「いいよ」なら:{}", self.yes));
        out.push(format!("「だめ」なら:{}", self.no));
        out.push(match self.until_ms {
            None => "答えが無いまま:待ち続ける".into(),
            Some(t) => format!("答えが無いまま:{} に取り下げる(進めない)", crate::routine::time_label(t)),
        });
        out.iter().map(|l| if l.starts_with(' ') { l.clone() } else { format!("- {l}") }).collect::<Vec<_>>().join("\n")
    }

    /// 会話に貼る全文(質問も入る)
    pub fn whole(&self) -> String {
        format!("{}\n\n{}(いいよ/だめ/文で答える)", self.text(), self.question())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Draft {
        Draft {
            target: "~/old を消す".into(),
            what: "古いフォルダを消す".into(),
            reasons: vec!["消すこと".into()],
            yes: "いま消す".into(),
            no: "残す".into(),
            silence: "wait".into(),
            change: "ディスクが 3GB 空く".into(),
            harm: "無い".into(),
        }
    }

    fn text() -> Target {
        Target::Text { text: "~/old を消す".into() }
    }

    fn pr() -> Pr {
        Pr {
            url: "https://github.com/me/proj/pull/7".into(),
            title: "直す".into(),
            head: "0123456789abcdef".into(),
            draft: false,
            passed: 2,
            failed: vec![],
            waiting: vec![],
            skipped: vec![],
            files: 1,
            some: vec!["a.rs".into()],
            guards: vec![],
        }
    }

    fn check(d: &Draft, t: Target) -> Result<Form, String> {
        d.check(t, &Table::default(), Some("me/proj"), crate::store::now_ms()).map_err(|w| w.join("\n"))
    }

    #[test]
    fn every_item_must_be_there() {
        assert!(check(&draft(), text()).is_ok());
        type Clear = fn(&mut Draft);
        let clear: [Clear; 8] = [
            |d| d.target = " ".into(),
            |d| d.what.clear(),
            |d| d.reasons = vec!["".into()],
            |d| d.yes.clear(),
            |d| d.no.clear(),
            |d| d.silence.clear(),
            |d| d.change.clear(),
            |d| d.harm = "\n".into(),
        ];
        for (f, (name, how)) in clear.iter().zip(ITEMS) {
            let mut d = draft();
            f(&mut d);
            let why = check(&d, text()).unwrap_err();
            assert!(why.contains(&format!("「{name}」が無い")) && why.contains(how), "{name}: {why}");
            assert_eq!(why.lines().count(), 1, "{why}");
        }
        // 全部を一度に言う
        assert_eq!(check(&Draft::default(), text()).unwrap_err().lines().count(), ITEMS.len());
        // 1行で書く
        for bad in ["a\nb".to_string(), "あ".repeat(301)] {
            assert!(check(&Draft { yes: bad, ..draft() }, text()).unwrap_err().contains("「いいよ」なら起きること"));
        }
    }

    #[test]
    fn a_reason_is_one_that_applies() {
        let with = |r: &[&str], t: Target| {
            check(&Draft { reasons: r.iter().map(|r| r.to_string()).collect(), ..draft() }, t).map(|f| f.reasons)
        };
        let guard = || Target::Pr(Pr { guards: vec![".github/workflows/ci.yml".into()], ..pr() });
        assert_eq!(with(&["delete", "消すこと"], text()), Ok(vec![Kind::Delete]));
        for (r, t, why) in [
            (&["念のため"][..], text(), "という決まりは無い"),
            (&["消すこと", "念のため"], text(), "という決まりは無い"),
            (&["作り方を決める"], text(), "聞かずに進めてよい"),
            (&["ふつうのマージ"], Target::Pr(pr()), "聞かずに進めてよい"),
            (&["注意の要るマージ"], text(), "対象が PR のときだけ"),
            (&["守りを弱めること"], guard(), "「注意の要るマージ」も選ぶ"),
            (&["守りを弱めること"], Target::Pr(Pr { failed: vec!["nix".into()], ..pr() }), "落ちた検査(nix)"),
            (&["守りを弱めること"], Target::Pr(Pr { passed: 0, ..pr() }), "通った検査が無い"),
        ] {
            let e = with(r, t).unwrap_err();
            assert!(e.contains(why), "{r:?}: {e}");
        }
        assert!(with(&["注意の要るマージ"], guard()).is_ok());
        // マージでないことなら、求めない
        assert!(with(&["PR のラベル・向き先"], guard()).is_ok());
        // 人が、注意の要るマージも聞かずに進めてよいとしていれば、求めない(選べもしない)
        let t = Table::parse("[all]\nmerge_other = \"tell\"\n").unwrap();
        let d = Draft { reasons: vec!["守りを弱めること".into()], ..draft() };
        assert!(d.check(guard(), &t, None, 0).is_ok());
        // 人が表を変えたら、それに従う
        let t = Table::parse("[repo.\"me/proj\"]\nmerge = \"ask\"\n").unwrap();
        let d = Draft { reasons: vec!["merge".into()], ..draft() };
        assert!(d.check(Target::Pr(pr()), &t, Some("me/proj"), 0).is_ok());
        assert!(d.check(Target::Pr(pr()), &t, Some("me/other"), 0).is_err());
    }

    #[test]
    fn silence_never_means_yes() {
        let now = crate::store::now_ms();
        let until = |s: &str| check(&Draft { silence: s.into(), ..draft() }, text()).map(|f| f.until_ms);
        assert_eq!(until("wait"), Ok(None));
        let at = until("23:59").unwrap().unwrap();
        assert!(at > now && at <= now + 25 * 3_600_000);
        for bad in ["yes", "いいよ", "25:00", "2020-01-01 09:00", "18:00:00"] {
            assert!(until(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_text_has_one_shape_with_every_item() {
        let f = check(&draft(), text()).unwrap();
        assert_eq!(
            f.whole(),
            "- 対象:~/old を消す\n- すること:古いフォルダを消す\n- 聞く理由:消すこと\n- 変わること:ディスクが 3GB 空く\n\
             - 悪くなること:無い\n- 「いいよ」なら:いま消す\n- 「だめ」なら:残す\n- 答えが無いまま:待ち続ける\n\n\
             古いフォルダを消す。進めてよいですか?(いいよ/だめ/文で答える)"
        );
        let p = Pr { waiting: vec!["apps".into()], guards: vec![".github/a.yml".into()], files: 12, ..pr() };
        let d = Draft { reasons: vec!["merge_other".into()], what: "main に入れる".into(), ..draft() };
        let s = check(&d, Target::Pr(p)).unwrap().text();
        for want in [
            "- 対象:PR「直す」 https://github.com/me/proj/pull/7\n  - commit:0123456789ab(この中身だけ",
            "  - 検査:2 つ通った。終わっていない: apps\n  - 変えたファイル:12 個(a.rs ほか 11)",
            "- 聞く理由:注意の要るマージ\n  - garenne が見て分かったこと:守りに関わるファイル(.github/a.yml)を変えている。終わっていない検査(apps)がある\n",
        ] {
            assert!(s.contains(want), "{want}\n{s}");
        }
    }

    #[test]
    fn a_target_is_a_pull_request_a_ticket_or_words() {
        let of = |t: &str| Draft { target: t.into(), ..draft() };
        assert_eq!(of(" https://github.com/me/proj/pull/7 ").pr(), Some("https://github.com/me/proj/pull/7"));
        assert!(of("tk-aaaaaa").pr().is_none() && of("tk-aaaaaa").plain(|_| None).is_err());
        assert!(of("https://github.com/me/proj/pull/7 と 8").plain(|_| None).is_err());
        assert_eq!(of("rm -r x").plain(|_| None), Ok(Target::Text { text: "rm -r x".into() }));
    }
}
