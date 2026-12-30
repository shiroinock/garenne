//! エージェントが人に聞いたこと(`garenne ask`)。タスクの外からも聞けるので、タスクの記録とは別に
//! `<データの置き場>/questions.jsonl` に追記し、本体が立ち上がるときに読み直す。
//!
//! 見せ方と答え方は、ほかの答えを待っていること([`crate::ask`])と同じ。答えは、聞いたセッションに知らせる。

use crate::ask::{Answer, AnswerTold, Ask, Choice};
use crate::request::Request;
use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const LINE_VERSION: u32 = 1;

/// 背景の頭に出す、止まるものの行の始まり
pub const STOPS: &str = "止まるもの:";

/// 質問の ID の頭
pub const PREFIX: &str = "q-";

const MAX_CHOICES: usize = 8;
const MAX_LINE: usize = 300;

/// 窓口に見せる答えの長さの上限(文字)。書ける長さ(ひとことの 500)より長い。超えるものがあれば、切ったまま任せずに、人が決める
const MAX_SHOWN: usize = 600;

/// 窓口に、マージの前に並べて見せる、人の言葉の数の上限
const MAX_TOLD: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    /// 聞いたセッション
    pub by: String,
    /// 聞いたときに入っていたタスク
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// 答えが出るまで止まるもの(1行)。書いてあれば、ほかは進めている
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<String>,
    pub choices: Vec<Choice>,
    /// 人へのレビュー依頼なら、その中身
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Request>,
    #[serde(skip)]
    pub at_ms: u64,
    #[serde(skip)]
    pub answer: Option<Answer>,
    /// 聞いたセッションが取り下げた
    #[serde(skip)]
    pub withdrawn: bool,
}

/// 人が、エージェントの質問とレビュー依頼に答えたこと(マージを任せてよいかを見るため)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// マージは人が決める、となるわけ(レビュー依頼に、まだよいと言っていない)
    pub hold: Option<String>,
    /// 質問と、人の答え(選んだものと、添えた言葉)。マージのことが書いてあるかは本体には分からないので、だれも読まずにはマージしない
    pub told: Vec<String>,
}

impl Question {
    pub fn open(&self) -> bool {
        self.answer.is_none() && !self.withdrawn
    }

    pub fn ask(&self) -> Ask {
        // 止まるものは、急いで答えるかを決める材料なので、背景の頭に出す
        let stops = self.blocks.as_ref().map(|b| format!("{STOPS}{b}(ほかは、答えを待たずに進める)"));
        let background = self.review.as_ref().map(Request::text).or(self.background.clone());
        let background = [stops, background].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        Ask {
            id: self.id.clone(),
            task: self.task.clone(),
            title: self.title.clone(),
            from: Some(self.by.clone()),
            ticket: self.ticket.clone(),
            question: self.question.clone(),
            background: Some(background).filter(|b| !b.is_empty()),
            choices: self.choices.clone(),
            human: true,
            direct: false,
            desk: false,
            stuck: false,
            worded: false,
        }
    }

    /// 答えを、聞いたセッションに送る知らせの文
    pub fn notice(&self, a: &Answer) -> String {
        let mut s = format!("聞いたこと({})に、人が答えた。\n聞いたこと:{}\n答え:{}", self.id, self.question, a.label);
        if let Some(t) = &a.text {
            s.push_str(&format!(":{t}"));
        }
        if let Some(n) = &a.note {
            s.push_str(&format!("\n人のひとこと:{n}"));
        }
        if let Some(n) = &a.said {
            s.push_str(&format!("\n人の言葉({} が伝えた):{n}", a.by.as_deref().unwrap_or("CLI")));
        }
        if let Some(r) = &self.review {
            s.push_str(&format!("\n人に見せたのは commit {} まで。そのあとの変更は見せていない。", r.head));
            if !r.approvals.is_empty() {
                s.push_str("方針が求める承認は、これとは別に、関門で人が答える。");
            }
        }
        s
    }
}

#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Asked(Box<Question>),
    Answered {
        id: String,
        answer: Answer,
    },
    Withdrawn {
        id: String,
    },
    Told {
        id: String,
        told: AnswerTold,
    },
    /// 欠けのあるレビュー依頼を断った(数えるために残す)
    Refused {
        by: String,
        task: String,
        question: String,
        why: Vec<String>,
    },
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

pub struct Questions {
    path: PathBuf,
    list: BTreeMap<String, Question>,
    /// 読めない行があれば、その次に読めた行の時刻(人の答えを失ったかもしれない)
    gap: Option<u64>,
}

pub(crate) fn one_line(s: &str, what: &str) -> Result<String> {
    let s = s.trim().to_string();
    if s.is_empty() || s.chars().count() > MAX_LINE || s.chars().any(char::is_control) {
        bail!("{what}は、制御文字を含まない 1〜{MAX_LINE} 文字の1行にする");
    }
    Ok(s)
}

impl Questions {
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("questions.jsonl");
        let mut q = Questions { path, list: BTreeMap::new(), gap: None };
        let mut lost = false;
        let Some(buf) = read_repaired(&q.path)? else { return Ok(q) };
        for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
            // 読めない行と版の違う行は飛ばす(タスクの記録と同じ)
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => {
                    if std::mem::take(&mut lost) {
                        q.gap = Some(l.at_ms);
                    }
                    q.apply(l.at_ms, l.ev)
                }
                Ok(l) => {
                    lost = true;
                    eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", q.path.display(), i + 1, l.v)
                }
                Err(e) => {
                    lost = true;
                    eprintln!("garenne: {} の {} 行目を飛ばす: {e}", q.path.display(), i + 1)
                }
            }
        }
        if lost {
            q.gap = Some(u64::MAX);
        }
        Ok(q)
    }

    fn apply(&mut self, at_ms: u64, ev: Event) {
        match ev {
            Event::Asked(q) => {
                self.list.insert(q.id.clone(), Question { at_ms, ..*q });
            }
            Event::Answered { id, answer } => {
                if let Some(q) = self.list.get_mut(&id) {
                    q.answer = Some(answer);
                }
            }
            Event::Withdrawn { id } => {
                if let Some(q) = self.list.get_mut(&id) {
                    q.withdrawn = true;
                }
            }
            Event::Told { id, told } => {
                if let Some(a) = self.list.get_mut(&id).and_then(|q| q.answer.as_mut()) {
                    a.told = Some(told);
                }
            }
            Event::Refused { .. } => {}
        }
    }

    /// 書いてから、メモリの姿に当てる
    fn record(&mut self, ev: Event) -> Result<()> {
        let line = Line { v: LINE_VERSION, at_ms: now_ms(), ev };
        append_json(&self.path, &line)?;
        self.apply(line.at_ms, line.ev);
        Ok(())
    }

    /// 答えも取り下げもまだのもの(古いものから)
    pub fn open(&self) -> Vec<&Question> {
        let mut v: Vec<_> = self.list.values().filter(|q| q.open()).collect();
        v.sort_by_key(|q| q.at_ms);
        v
    }

    /// タスク `t` のことで、エージェントの質問とレビュー依頼に人が答えたこと。どの PR のことかは言葉からは分からないので、
    /// チケットでも時期でも絞らない。`merged` は、マージ済みの PR の commit と URL、`commits` は、マージしようとしている PR の
    /// commit(別のタスクのレビュー依頼が見せていれば、そこに答えがあるかもしれない)
    pub fn said(&self, t: &crate::task::TaskRec, merged: &BTreeSet<String>, commits: &BTreeSet<String>) -> Said {
        let ticket = t.flow.as_ref().and_then(|f| f.ticket.as_ref());
        let mine = |q: &Question| {
            q.task.as_deref() == Some(&t.id)
                || (q.ticket.is_some() && q.ticket.as_ref() == ticket)
                // タスクに入っていないセッションが聞いたもの。何のことか分からないので、答えがあれば見せる
                || (q.task.is_none() && (t.sessions.contains(&q.by) || (q.answer.is_some() && q.at_ms >= t.created_ms)))
        };
        // 取り下げられるのは、まだ答えていないものだけ(人は何も言っていない)
        let mut all: Vec<_> = self.list.values().filter(|q| mine(q) && !q.withdrawn).collect();
        all.sort_by_key(|q| q.at_ms);
        let other = |q: &Question| !mine(q) && q.review.as_ref().is_some_and(|r| commits.contains(&r.head));
        let cut = |s: &str| {
            crate::visible(
                &s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_SHOWN).collect::<String>(),
            )
        };
        // ブランチごとに、いちばん新しいレビュー依頼を見て、1つでも「よい」と言っていなければ、マージは人が決める(もうマージした
        // ものへの依頼は除く)
        let mut latest: BTreeMap<&str, &&Question> = BTreeMap::new();
        for q in &all {
            if let Some(r) = &q.review {
                latest.insert(&r.branch, q);
            }
        }
        let over = |q: &Question| {
            q.review.as_ref().is_some_and(|r| merged.contains(&r.head) || r.prs.iter().any(|p| merged.contains(p)))
        };
        let mut hold = latest.values().filter(|q| !over(q)).find_map(|q| match &q.answer {
            None => Some("人にレビューを頼んでいて、まだ答えが無い".to_string()),
            Some(a) if a.choice == crate::request::OK => None,
            Some(a) => {
                let words = a.said.as_ref().or(a.text.as_ref()).unwrap_or(&a.label);
                Some(format!("人がレビュー依頼に「{}」と答えた", cut(words)))
            }
        });
        let mut told = Vec::new();
        for q in all {
            match &q.answer {
                None if q.review.is_none() => told.push(format!("「{}」→ まだ答えていない", cut(&q.question))),
                None => {}
                // 言葉を添えたかで絞らない(「まだマージしない」を選んだだけの答えも、窓口に見せる)
                Some(a) => {
                    let picked = (a.choice != crate::ask::OTHER).then_some(&a.label);
                    let words = [picked, a.text.as_ref(), a.note.as_ref(), a.said.as_ref()].into_iter().flatten();
                    let mut all: Vec<String> = Vec::new();
                    for w in words.map(|w| cut(w)) {
                        if !all.contains(&w) {
                            all.push(w);
                        }
                    }
                    // 印は目立たせるためだけ。並べるかどうかは変えない
                    let own = a.choice == crate::ask::OTHER || a.text.is_some() || a.note.is_some() || a.said.is_some();
                    let mark = if own { "【言葉つき】" } else { "" };
                    told.push(format!("{mark}「{}」→「{}」", cut(&q.question), all.join("。")));
                }
            }
        }
        // 新しいものを上に
        told.reverse();
        if self.list.values().any(other) {
            hold.get_or_insert("別の仕事が、この PR の commit を人のレビューに出している".into());
        }
        if self.gap.is_some_and(|at| at >= t.created_ms) {
            hold.get_or_insert("人の答えの記録に、読めないところがある".into());
        }
        let long = |q: &Question| {
            let a = q.answer.as_ref();
            let of = a.into_iter().flat_map(|a| [Some(&a.label), a.text.as_ref(), a.note.as_ref(), a.said.as_ref()]);
            of.flatten().chain([&q.question]).any(|w| w.chars().count() > MAX_SHOWN)
        };
        if self.list.values().filter(|q| mine(q) && !q.withdrawn).any(long) {
            hold.get_or_insert("人の答えが長すぎて、窓口に全部は見せられない".into());
        }
        if told.len() > MAX_TOLD {
            hold.get_or_insert(format!("人の言葉が {} 件あって、窓口に全部は見せられない", told.len()));
        }
        Said { hold, told }
    }

    /// 答えたのに、まだ聞いたセッションに知らせていないもの
    pub fn untold(&self) -> Vec<(Question, Answer)> {
        let left = |a: &&Answer| a.told.is_none();
        self.list.values().filter_map(|q| Some((q.clone(), q.answer.as_ref().filter(left)?.clone()))).collect()
    }

    /// 今も答えを待っている質問
    pub fn get_open(&self, id: &str) -> Result<&Question> {
        self.list
            .get(id)
            .filter(|q| q.open())
            .with_context(|| format!("{id} は聞いていない(もう答えたか、取り下げた)。`garenne asks` で見る"))
    }

    #[allow(clippy::too_many_arguments)]
    /// 聞く。選べることには、順に `1`・`2`・… の鍵を付け、選べることの外の答えを足す
    pub fn add(
        &mut self,
        by: &str,
        task: Option<(String, String)>,
        ticket: Option<String>,
        question: &str,
        background: Option<String>,
        blocks: Option<String>,
        choices: &[String],
    ) -> Result<Question> {
        if !(2..=MAX_CHOICES).contains(&choices.len()) {
            bail!("選べることは、2〜{MAX_CHOICES} 個にする");
        }
        let background = background.map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
        if background.as_ref().is_some_and(|b| b.len() > crate::proto::MAX_BODY) {
            bail!("背景が長すぎる({} バイトまで)。長いものはファイルに書き、その場所を書く", crate::proto::MAX_BODY);
        }
        let blocks = blocks.map(|b| one_line(&b, "止まるもの")).transpose()?;
        let mut keyed = Vec::new();
        for (i, c) in choices.iter().enumerate() {
            keyed.push(Choice { key: (i + 1).to_string(), label: one_line(c, "選べること")?, text: None });
        }
        self.push(by, task, ticket, one_line(question, "聞くこと")?, background, blocks, keyed, None)
    }

    /// 人にレビューを頼む。同じタスクの同じブランチの、前の commit への依頼が答えを待っていれば、取り下げる(古いものを
    /// 見せないように)
    pub fn request(
        &mut self,
        by: &str,
        task: (String, String),
        ticket: Option<String>,
        r: Request,
    ) -> Result<Question> {
        let old = |q: &&Question| {
            q.open()
                && q.task.as_ref() == Some(&task.0)
                && q.review.as_ref().is_some_and(|o| o.branch == r.branch && o.head != r.head)
        };
        let old: Vec<String> = self.list.values().filter(old).map(|q| q.id.clone()).collect();
        let question = one_line(&r.draft.question, "聞くこと")?;
        let q = self.push(by, Some(task), ticket, question, None, None, crate::request::choices(), Some(r))?;
        for id in old {
            self.record(Event::Withdrawn { id })?;
        }
        Ok(q)
    }

    /// 欠けのあるレビュー依頼を断ったことを残す
    pub fn refused(&mut self, by: &str, task: &str, question: &str, why: &[String]) -> Result<()> {
        let question = question.chars().take(MAX_LINE).collect();
        self.record(Event::Refused { by: by.into(), task: task.into(), question, why: why.to_vec() })
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        by: &str,
        task: Option<(String, String)>,
        ticket: Option<String>,
        question: String,
        background: Option<String>,
        blocks: Option<String>,
        mut choices: Vec<Choice>,
        review: Option<Request>,
    ) -> Result<Question> {
        choices.push(crate::ask::other());
        let id = loop {
            let id = format!("{PREFIX}{}", crate::session::random_base36(6)?);
            if !self.list.contains_key(&id) {
                break id;
            }
        };
        let (task, title) = task.unzip();
        let q = Question {
            id: id.clone(),
            by: by.into(),
            task,
            title,
            ticket,
            question,
            background,
            blocks,
            choices,
            review,
            at_ms: 0,
            answer: None,
            withdrawn: false,
        };
        self.record(Event::Asked(Box::new(q)))?;
        Ok(self.list[&id].clone())
    }

    /// 答える。`who` に、人が画面で答えたことか、人に言われたことがなければ断る
    pub fn answer(
        &mut self,
        id: &str,
        choice: &str,
        text: Option<String>,
        who: crate::task::Answering,
    ) -> Result<Question> {
        let q = self.get_open(id)?;
        if !who.screen && who.said.is_none() {
            bail!("{}", crate::ask::human_decides(id, choice));
        }
        let c = q.ask().pick(choice, text.as_deref())?;
        let text = text.map(|t| one_line(&t, "答えの文")).transpose()?;
        let answer = Answer {
            ask: q.id.clone(),
            question: q.question.clone(),
            choice: c.key,
            label: c.label,
            text,
            by: who.by,
            screen: who.screen,
            note: who.note,
            said: who.said,
            told: None,
        };
        self.record(Event::Answered { id: id.into(), answer })?;
        Ok(self.list[id].clone())
    }

    /// 聞いたセッション `by` が取り下げる
    pub fn withdraw(&mut self, id: &str, by: &str) -> Result<()> {
        if self.get_open(id)?.by != by {
            bail!("{id} を取り下げられるのは、聞いたセッションだけ");
        }
        self.record(Event::Withdrawn { id: id.into() })
    }

    pub fn told(&mut self, id: &str, told: AnswerTold) -> Result<()> {
        self.record(Event::Told { id: id.into(), told })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::Answering;

    #[test]
    fn questions_and_answers_survive_a_restart() {
        let d = std::env::temp_dir().join(format!("garenne-questions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut q = Questions::load(&d).unwrap();
        let two = ["赤".to_string(), "青".to_string()];
        let ask = |q: &mut Questions, n: &[String], text: &str| q.add("claude-aaaaaa", None, None, text, None, None, n);
        for (n, text) in [(&two[..1], "色は"), (&two[..], ""), (&two[..], "a\nb")] {
            assert!(ask(&mut q, n, text).is_err(), "{n:?} {text:?}");
        }
        assert!(ask(&mut q, &["a".into(), "".into()], "色は").is_err());
        let a = ask(&mut q, &two, "色は").unwrap();
        let b = ask(&mut q, &two, "形は").unwrap();
        assert_eq!(a.choices.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["1", "2", "other"]);
        // 人が画面で答えるか、人の言葉を添えなければ、答えられない
        let said = || Answering { by: Some("claude-llllll".into()), said: Some("青で".into()), ..Default::default() };
        assert!(q.answer(&a.id, "2", None, Answering::default()).is_err());
        assert!(q.answer(&a.id, "3", None, said()).is_err());
        assert!(q.answer(&a.id, "2", Some("文".into()), said()).is_err());
        assert!(q.answer(&a.id, "other", None, said()).is_err());
        q.answer(&a.id, "2", None, said()).unwrap();
        assert!(q.answer(&a.id, "1", None, said()).is_err(), "2度は答えられない");
        assert!(q.withdraw(&b.id, "claude-bbbbbb").is_err());
        // 読み直しても同じ
        let mut q = Questions::load(&d).unwrap();
        assert_eq!(q.open(), [&Question { at_ms: q.list[&b.id].at_ms, ..b.clone() }]);
        let (at, got) = q.untold().remove(0);
        assert_eq!((at.id.as_str(), got.label.as_str()), (a.id.as_str(), "青"));
        assert!(at.notice(&got).contains("人の言葉(claude-llllll が伝えた):青で"));
        q.told(&a.id, AnswerTold { to: a.by.clone(), upto: 1 }).unwrap();
        q.withdraw(&b.id, &b.by).unwrap();
        let q = Questions::load(&d).unwrap();
        assert!(q.open().is_empty() && q.untold().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// マージの前に窓口に見せる人の答え:答え方で絞らず、新しいものから、聞いたことと組で並べる。読めない行があれば、人が決める
    #[test]
    fn every_answer_is_gathered_for_the_merge() {
        let dir = std::env::temp_dir().join(format!("garenne-said-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut q = Questions::load(&dir).unwrap();
        let of = |t: &str| Some((t.to_string(), "題".to_string()));
        let two = ["よい".to_string(), "まだマージしない".into()];
        let on = |note: Option<&str>| crate::task::Answering {
            screen: true,
            note: note.map(Into::into),
            ..Default::default()
        };
        let by =
            |s: &str| crate::task::Answering { by: Some("s-9".into()), said: Some(s.into()), ..Default::default() };
        // 答え方と、窓口に出る文(無ければ出ない)
        type Reply = (&'static str, Option<&'static str>, crate::task::Answering);
        let cases: [(&str, Option<Reply>, Option<&str>); 6] = [
            ("選んだだけ", Some(("2", None, on(None))), Some("「選んだだけ」→「まだマージしない」")),
            (
                "ひとことつき",
                Some(("1", None, on(Some("見せてから")))),
                Some("【言葉つき】「ひとことつき」→「よい。見せてから」"),
            ),
            (
                "窓口が伝えた",
                Some(("2", None, by("待って"))),
                Some("【言葉つき】「窓口が伝えた」→「まだマージしない。待って」"),
            ),
            (
                "文だけ",
                Some(("other", Some("直したら見せて"), on(None))),
                Some("【言葉つき】「文だけ」→「直したら見せて」"),
            ),
            ("未回答", None, Some("「未回答」→ まだ答えていない")),
            // 人は何も言っていない
            ("取り下げ", None, None),
        ];
        let mut want = Vec::new();
        for (ask, reply, line) in cases {
            let id = q.add("s-1", of("t-1"), None, ask, None, None, &two).unwrap().id;
            // 並ぶ順が決まるように
            std::thread::sleep(std::time::Duration::from_millis(3));
            match reply {
                Some((choice, text, who)) => drop(q.answer(&id, choice, text.map(Into::into), who).unwrap()),
                None if ask == "取り下げ" => q.withdraw(&id, "s-1").unwrap(),
                None => {}
            }
            want.extend(line.map(String::from));
        }
        // 長い答えの終わりを切らない
        let id = q.add("s-1", of("t-1"), None, "長い", None, None, &two).unwrap().id;
        let long = format!("{}マージは待って", "あ".repeat(490));
        q.answer(&id, "1", None, on(Some(&long))).unwrap();
        want.push(format!("【言葉つき】「長い」→「よい。{long}」"));
        // タスクの外で聞いたもの(答えがあるもの)
        std::thread::sleep(std::time::Duration::from_millis(3));
        let id = q.add("s-8", None, None, "外", None, None, &two).unwrap().id;
        q.answer(&id, "2", None, on(None)).unwrap();
        want.push("「外」→「まだマージしない」".into());
        q.add("s-8", None, None, "外の未回答", None, None, &two).unwrap();
        want.reverse();
        q.add("s-2", of("t-2"), None, "よその話", None, None, &two).unwrap();
        let t: crate::task::TaskRec =
            serde_json::from_value(serde_json::json!({"id": "t-1", "title": "題", "repo": "/r",
            "base": "main", "start": "origin/main", "branch": "b", "worktree": "/w", "sessions": [], "created_ms": 0,
            "prs": [], "decisions": [], "closed": false}))
            .unwrap();
        let none = BTreeSet::new();
        let said = q.said(&t, &none, &none);
        assert_eq!((said.told, said.hold), (want, None));
        // 書ける長さが変わっても、切ったものを見せたまま任せない
        let long = q.list.values_mut().find(|x| x.question == "長い").unwrap();
        long.answer.as_mut().unwrap().note = Some("あ".repeat(MAX_SHOWN + 1));
        assert!(q.said(&t, &none, &none).hold.is_some_and(|h| h.contains("長すぎて")));
        for i in 0..MAX_TOLD {
            q.add("s-1", of("t-1"), None, &format!("質問 {i}"), None, None, &two).unwrap();
        }
        assert!(q.said(&t, &none, &none).hold.is_some());
        std::fs::write(dir.join("questions.jsonl"), "{broken}\n").unwrap();
        let q = Questions::load(&dir).unwrap();
        assert!(q.said(&t, &none, &none).hold.is_some_and(|h| h.contains("読めない")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// レビュー依頼は、ブランチごとに、いちばん新しい答えで見る。1つでも「よい」でなければ、人が決める
    #[test]
    fn every_branch_shown_to_the_human_needs_a_yes() {
        let dir = std::env::temp_dir().join(format!("garenne-reviews-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t: crate::task::TaskRec =
            serde_json::from_value(serde_json::json!({"id": "t-1", "title": "題", "repo": "/r",
            "base": "main", "start": "origin/main", "branch": "b", "worktree": "/w", "sessions": [], "created_ms": 0,
            "prs": [], "decisions": [], "closed": false}))
            .unwrap();
        let r = |branch: &str, head: &str| -> Request {
            serde_json::from_value(
                serde_json::json!({"question": "q", "intent": "i", "why": "w", "instead": [], "look": [],
                "head": head, "branch": branch, "files": 1, "checks": [], "verified": []}),
            )
            .unwrap()
        };
        let hold = |asked: &[(&str, &str, Option<&str>)], merged: &[&str]| {
            let _ = std::fs::remove_file(dir.join("questions.jsonl"));
            let mut q = Questions::load(&dir).unwrap();
            for (branch, head, answer) in asked {
                let who = crate::task::Answering { screen: true, ..Default::default() };
                let id = q.request("s-1", ("t-1".into(), "題".into()), None, r(branch, head)).unwrap().id;
                std::thread::sleep(std::time::Duration::from_millis(3));
                if let Some(a) = answer {
                    let text = (*a != crate::request::OK).then(|| "まだ".to_string());
                    q.answer(&id, a, text, who).unwrap();
                }
            }
            q.said(&t, &merged.iter().map(|m| m.to_string()).collect(), &BTreeSet::new()).hold
        };
        let (ok, fix) = (Some("ok"), Some(crate::request::FIX));
        assert_eq!(hold(&[("a", "h1", ok)], &[]), None);
        assert!(hold(&[("a", "h1", None)], &[]).is_some());
        assert_eq!(hold(&[("a", "h1", fix), ("a", "h2", ok)], &[]), None);
        assert!(hold(&[("a", "h1", fix), ("b", "h2", ok)], &[]).is_some_and(|h| h.contains("まだ")));
        assert_eq!(hold(&[("a", "h1", fix), ("b", "h2", ok)], &["h1"]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
