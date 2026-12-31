//! エージェントが人に聞いたこと(`garenne ask`)。タスクの外からも聞けるので、タスクの記録とは別に
//! `<データの置き場>/questions.jsonl` に追記し、本体が立ち上がるときに読み直す。
//!
//! 見せ方と答え方は、ほかの答えを待っていること([`crate::ask`])と同じ。答えは、聞いたセッションに知らせる。
//!
//! # 回答期限
//! - `defaults` — 期限と任せる範囲から既定の回答を使えるか `defaults::decide` で判定する

pub mod defaults;

use crate::ask::{Answer, AnswerTold, Ask, Choice};
use crate::permission::Form;
use crate::request::Request;
use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LINE_VERSION: u32 = 1;

/// 背景の頭に出す、止まるものの行の始まり
pub const STOPS: &str = "止まるもの:";

pub(crate) fn stops_line(blocks: &str) -> String {
    format!("{STOPS}{blocks}(ほかは、答えを待たずに進める)")
}

/// 質問の ID の頭
pub const PREFIX: &str = "q-";

const MAX_CHOICES: usize = 8;
const MAX_LINE: usize = 300;

/// マージの質問に並べる、前の答えの数の上限
const MAX_TOLD: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// 開けば読めるところに置く、くわしいこと
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 答えが出るまで止まるもの(1行)。書いてあれば、ほかは進めている
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<String>,
    pub choices: Vec<Choice>,
    /// 人へのレビュー依頼なら、その中身
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Request>,
    /// 許しを聞くものなら、その項目
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permit: Option<Form>,
    #[serde(skip)]
    pub at_ms: u64,
    #[serde(skip)]
    pub answer: Option<Answer>,
    /// 聞いたセッションが取り下げた
    #[serde(skip)]
    pub withdrawn: bool,
    /// 本体が取り下げたわけ(聞いたセッションに知らせ終えるまで)
    #[serde(skip)]
    pub lapsed: Option<String>,
}

impl Question {
    pub fn open(&self) -> bool {
        self.answer.is_none() && !self.withdrawn
    }

    pub fn ask(&self) -> Ask {
        // 止まるものは、急いで答えるかを決める材料なので、背景の頭に出す
        let stops = self.blocks.as_deref().map(stops_line);
        let join =
            |v: Vec<Option<String>>| v.into_iter().flatten().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
        let (choices, detail, short, full) = match &self.permit {
            Some(f) => {
                let mut choices = self.choices.clone();
                // 前の版で聞いたものには、効果が付いていない
                for c in &mut choices {
                    c.effect = match c.key.as_str() {
                        crate::permission::YES => Some(f.if_yes()),
                        crate::permission::NO => Some(f.no.clone()),
                        _ => None,
                    };
                }
                // 背景には、言葉の検査ができなかったことだけが入る
                let with = |t: String| Some(join(vec![self.background.clone(), Some(t)]));
                (choices, Some(f.detail()), with(f.background()), with(f.text()))
            }
            None => {
                let short = self.review.as_ref().map(Request::text).or(self.background.clone());
                let each = self.choices.iter().filter_map(|c| Some(format!("- {}:{}", c.label, c.effect.as_ref()?)));
                let each: Vec<String> = each.collect();
                let each = (!each.is_empty()).then(|| format!("効果:\n{}", each.join("\n")));
                let full = join(vec![short.clone(), each]);
                (self.choices.clone(), self.detail.clone(), short, Some(full))
            }
        };
        // `brief`・`detail`・`effect` を知らない画面(入れ替えていないスマホのアプリなど)でも、困ることなどが抜けないように、
        // `background` には全部を入れる
        let more = detail.as_ref().map(|d| format!("くわしく:\n{d}"));
        let split = detail.is_some() || choices.iter().any(|c| c.effect.is_some());
        let brief = split.then(|| join(vec![stops.clone(), short]));
        let background = join(vec![stops, full, more]);
        Ask {
            id: self.id.clone(),
            task: self.task.clone(),
            title: self.title.clone(),
            from: Some(self.by.clone()),
            ticket: self.ticket.clone(),
            repo: None,
            about: self.blocks.clone(),
            question: self.question.clone(),
            background: Some(background).filter(|b| !b.is_empty()),
            brief,
            detail,
            choices,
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
        if let Some(p) = self.permit.as_ref().and_then(Form::pr) {
            s.push_str(&format!(
                "\nこの答えは、PR の commit {} だけのもの。進める直前に head を確かめ、動いていたら聞き直す(マージなら `--match-head-commit` を付ける)。",
                p.head
            ));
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

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Asked(Box<Question>),
    /// 許しを聞いた。前の版の本体は、PR が動いたかを見ずに答えを受けてしまうので、読めない行にする
    AskedPermit(Box<Question>),
    Answered {
        id: String,
        answer: Answer,
    },
    Withdrawn {
        id: String,
    },
    /// 本体が取り下げた(古くなった、時刻が来た)
    Lapsed {
        id: String,
        why: String,
    },
    /// 取り下げたことを、聞いたセッションに知らせ終えた
    LapseTold {
        id: String,
    },
    /// 許しの質問の、PR の様子を読み直した
    Refreshed {
        id: String,
        permit: Box<Form>,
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

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// 記録から、質問の出来事を読み出す([`crate::since`])。1行ずつ当てて、前と後の様子を比べる(聞き直しで取り下げたものは、行に
/// 書かれないので)
pub(crate) fn facts(raw: &[u8], copies: &mut crate::since::Copies) -> Vec<crate::since::Fact> {
    use crate::since::{Did, Fact, Thing, Within};
    let mut q = Questions { path: PathBuf::new(), list: BTreeMap::new() };
    let mut out = Vec::new();
    for (line, l) in crate::since::rows::<Line>("questions", raw, LINE_VERSION, &mut out) {
        let open = |q: &Questions| -> std::collections::BTreeSet<String> {
            q.list.values().filter(|q| q.open()).map(|q| q.id.clone()).collect()
        };
        let was = open(&q);
        q.apply(l.at_ms, l.ev);
        let now = open(&q);
        for id in was.symmetric_difference(&now) {
            let one = &q.list[id];
            let (did, note) = match &one.answer {
                _ if now.contains(id) => (Did::Asked, None),
                Some(a) => (Did::Answered, Some(a.text.clone().unwrap_or(a.label.clone()))),
                None => (Did::AskGone, one.lapsed.clone()),
            };
            let (thing, title) = (Thing::Ask(id.clone()), one.question.clone());
            let within = Within::of(one.task.clone(), one.ticket.clone());
            out.push(Fact { line, at_ms: l.at_ms, thing, did, title, note, within });
        }
    }
    copies.extend(q.list.values().filter_map(|q| Some(q.notice(q.answer.as_ref()?))));
    out
}

pub struct Questions {
    path: PathBuf,
    list: BTreeMap<String, Question>,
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
        let mut q = Questions { path, list: BTreeMap::new() };
        let Some(buf) = read_repaired(&q.path)? else { return Ok(q) };
        for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
            // 読めない行と版の違う行は飛ばす(タスクの記録と同じ)
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => q.apply(l.at_ms, l.ev),
                Ok(l) => {
                    eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", q.path.display(), i + 1, l.v)
                }
                Err(e) => eprintln!("garenne: {} の {} 行目を飛ばす: {e}", q.path.display(), i + 1),
            }
        }
        Ok(q)
    }

    fn apply(&mut self, at_ms: u64, ev: Event) {
        match ev {
            Event::Asked(q) | Event::AskedPermit(q) => {
                // 同じ許しを聞き直したら、前のものは取り下げ(1行で書くので、あいだで本体が落ちて両方が残ることが無い)
                if let Some(f) = &q.permit {
                    let same =
                        |o: &&mut Question| o.open() && o.by == q.by && o.permit.as_ref().is_some_and(|p| p.same(f));
                    self.list.values_mut().filter(same).for_each(|o| o.withdrawn = true);
                }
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
            Event::Lapsed { id, why } => {
                if let Some(q) = self.list.get_mut(&id) {
                    (q.withdrawn, q.lapsed) = (true, Some(why));
                }
            }
            Event::LapseTold { id } => {
                if let Some(q) = self.list.get_mut(&id) {
                    q.lapsed = None;
                }
            }
            Event::Refreshed { id, permit } => {
                if let Some(q) = self.list.get_mut(&id) {
                    q.permit = Some(*permit);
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

    /// タスク `task` のことで、エージェントの質問とレビュー依頼に人が答えたこと(聞いたことと組で、新しいものから)。答え方では
    /// 絞らない(「まだマージしない」を選んだだけの答えも出す)。マージしてよいかを人に聞くときに並べる
    pub fn said(&self, task: &str) -> Vec<String> {
        let mut all: Vec<_> = self.list.values().filter(|q| q.task.as_deref() == Some(task)).collect();
        all.sort_by_key(|q| std::cmp::Reverse(q.at_ms));
        let one = |q: &&Question| {
            let a = q.answer.as_ref()?;
            let picked = (a.choice != crate::ask::OTHER).then_some(&a.label);
            let mut words: Vec<&str> = Vec::new();
            for w in [picked, a.text.as_ref(), a.note.as_ref(), a.said.as_ref()].into_iter().flatten() {
                if !words.contains(&w.as_str()) {
                    words.push(w);
                }
            }
            Some(crate::visible(&format!("「{}」→「{}」", q.question, words.join("。"))))
        };
        let mut out: Vec<String> = all.iter().filter_map(one).collect();
        if out.len() > MAX_TOLD {
            let left = out.len() - MAX_TOLD;
            out.truncate(MAX_TOLD);
            out.push(format!("ほか {left} 件"));
        }
        out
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
        about: (Option<String>, Option<String>),
        blocks: Option<String>,
        choices: &[String],
        effects: &[String],
        unchecked: Option<String>,
    ) -> Result<Question> {
        if !(2..=MAX_CHOICES).contains(&choices.len()) {
            bail!("選べることは、2〜{MAX_CHOICES} 個にする");
        }
        let question = one_line(question, "聞くこと")?;
        let filled = |b: Option<String>| b.map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
        let (background, detail) = (filled(about.0), filled(about.1));
        for (name, b) in [("背景", &background), ("くわしいこと", &detail)] {
            if b.as_ref().is_some_and(|b| b.len() > crate::proto::MAX_BODY) {
                bail!(
                    "{name}が長すぎる({} バイトまで)。長いものはファイルに書き、その場所を書く",
                    crate::proto::MAX_BODY
                );
            }
        }
        // 長さを見たあとで足す(検査できなかっただけで、質問を断らないように)
        let background = match (unchecked, background) {
            (Some(u), Some(b)) => Some(format!("{u}\n\n{b}")),
            (u, b) => u.or(b),
        };
        let blocks = blocks.map(|b| one_line(&b, "止まるもの")).transpose()?;
        // 前の版の CLI は、効果を送らない
        let bare: Vec<&str> = match effects.len() {
            0 => Vec::new(),
            n if n == choices.len() => {
                choices.iter().zip(effects).filter(|(_, e)| e.trim().is_empty()).map(|(c, _)| c.trim()).collect()
            }
            _ => bail!("選べることと、効果の数が違う"),
        };
        if !bare.is_empty() {
            bail!(
                "選ぶと何が起きるか(困ることも)が無い:{}。背景をさかのぼらなくても、案の違いが分かるように書く",
                bare.join("、")
            );
        }
        let mut keyed = Vec::new();
        for (i, c) in choices.iter().enumerate() {
            let effect = effects.get(i).map(|e| one_line(e, "効果")).transpose()?;
            keyed.push(Choice { key: (i + 1).to_string(), label: one_line(c, "選べること")?, effect, text: None });
        }
        self.push(by, task, ticket, question, (background, detail), blocks, keyed, None, None)
    }

    /// セッション `by` が同じ文で聞いたもののうち、いちばん新しいもの(答えたものも)
    pub fn last_asked(&self, by: &str, question: &str) -> Option<&Question> {
        self.list.values().filter(|q| q.by == by && q.question == question).max_by_key(|q| q.at_ms)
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
        let q =
            self.push(by, Some(task), ticket, question, (None, None), None, crate::request::choices(), Some(r), None)?;
        for id in old {
            self.record(Event::Withdrawn { id })?;
        }
        Ok(q)
    }

    /// 許しを聞く。同じセッションが、同じ対象に同じことを聞いて答えを待っているものは、取り下げる
    pub fn permit(
        &mut self,
        by: &str,
        task: Option<(String, String)>,
        ticket: Option<String>,
        f: Form,
        unchecked: Option<String>,
    ) -> Result<Question> {
        let choice = |key: &str, label: &str, effect: String| Choice {
            key: key.into(),
            label: label.into(),
            effect: Some(effect),
            text: None,
        };
        let choices = vec![
            choice(crate::permission::YES, "いいよ", f.if_yes()),
            choice(crate::permission::NO, "だめ", f.no.clone()),
        ];
        self.push(by, task, ticket, f.question(), (unchecked, None), None, choices, None, Some(f))
    }

    /// 許しの質問の、PR の様子を読み直したものにして返す。もう答えたか、取り下げていれば断る
    pub fn refresh(&mut self, id: &str, f: Form) -> Result<Question> {
        if self.get_open(id)?.permit.as_ref() != Some(&f) {
            self.record(Event::Refreshed { id: id.into(), permit: Box::new(f) })?;
        }
        Ok(self.list[id].clone())
    }

    /// 本体が取り下げる(もう答えたか、取り下げていれば、何もしない)
    pub fn lapse(&mut self, id: &str, why: &str) -> Result<()> {
        match self.get_open(id) {
            Ok(_) => self.record(Event::Lapsed { id: id.into(), why: why.into() }),
            Err(_) => Ok(()),
        }
    }

    /// 本体が取り下げたのに、まだ聞いたセッションに知らせていないもの
    pub fn lapsed(&self) -> Vec<Question> {
        self.list.values().filter(|q| q.lapsed.is_some()).cloned().collect()
    }

    pub fn lapse_told(&mut self, id: &str) -> Result<()> {
        self.record(Event::LapseTold { id: id.into() })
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
        about: (Option<String>, Option<String>),
        blocks: Option<String>,
        mut choices: Vec<Choice>,
        review: Option<Request>,
        permit: Option<Form>,
    ) -> Result<Question> {
        let mut other = crate::ask::other();
        if permit.is_some() {
            other.label = "文で答える".into();
        }
        choices.push(other);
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
            background: about.0,
            detail: about.1,
            blocks,
            choices,
            review,
            permit,
            at_ms: 0,
            answer: None,
            withdrawn: false,
            lapsed: None,
        };
        let q = Box::new(q);
        self.record(if q.permit.is_some() { Event::AskedPermit(q) } else { Event::Asked(q) })?;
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
        let answer = self.check(id, choice, text, who)?;
        self.record(Event::Answered { id: id.into(), answer })?;
        Ok(self.list[id].clone())
    }

    /// 答えとして受けられるかを確かめる(記録はしない)
    pub fn check(&self, id: &str, choice: &str, text: Option<String>, who: crate::task::Answering) -> Result<Answer> {
        let q = self.get_open(id)?;
        if !who.screen && who.said.is_none() {
            bail!("{}", crate::ask::human_decides(id, choice));
        }
        let c = q.ask().pick(choice, text.as_deref())?;
        let text = text.map(|t| one_line(&t, "答えの文")).transpose()?;
        Ok(Answer {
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
        })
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
    fn a_permit_asked_by_the_last_version_still_says_what_happens() {
        let dir = std::env::temp_dir().join(format!("garenne-question-old-permit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 前の版の形(課題と、案ごとの効果が無い)
        let f: Form = serde_json::from_value(serde_json::json!({
            "target": {"is": "text", "text": "old-a"}, "what": "枝を消す", "reasons": ["delete"],
            "yes": "消す", "no": "残す", "change": "一覧が短くなる", "harm": "戻せない",
        }))
        .unwrap();
        let mut q = Questions::load(&dir).unwrap().permit("s-1", None, None, f, None).unwrap();
        q.choices.iter_mut().for_each(|c| c.effect = None);
        let a = q.ask();
        assert_eq!(a.question, "枝を消す。進めてよいですか?");
        assert_eq!(a.choices[0].effect.as_deref(), Some("一覧が短くなる。ただし、戻せない"));
        assert!(a.background.unwrap().contains("ただし、戻せない") && !a.brief.unwrap().contains("戻せない"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_choice_says_what_happens() {
        let dir = std::env::temp_dir().join(format!("garenne-question-effects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut q = Questions::load(&dir).unwrap();
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut add = |effects: &[&str]| {
            let got = q.add("s-1", None, None, "色は", (None, None), None, &list(&["赤", "青"]), &list(effects), None);
            got.map(|q| q.choices).map_err(|e| e.to_string())
        };
        let made = add(&["目立つ。印刷でつぶれる", "読みやすい"]).unwrap();
        assert_eq!(made[0].effect.as_deref(), Some("目立つ。印刷でつぶれる"));
        assert!(add(&["目立つ", " "]).unwrap_err().contains("困ることも)が無い:青。"));
        assert!(add(&["目立つ"]).unwrap_err().contains("数が違う"));
        // 前の版の CLI が送ったもの
        assert!(add(&[]).unwrap().iter().all(|c| c.effect.is_none()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn questions_and_answers_survive_a_restart() {
        let d = std::env::temp_dir().join(format!("garenne-questions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut q = Questions::load(&d).unwrap();
        let two = ["赤".to_string(), "青".to_string()];
        let ask = |q: &mut Questions, n: &[String], text: &str| {
            q.add("claude-aaaaaa", None, None, text, (None, None), None, n, &[], None)
        };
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

    /// マージの質問に並べる前の答えは、答え方で絞らない
    #[test]
    fn every_answer_is_shown_before_the_merge() {
        let dir = std::env::temp_dir().join(format!("garenne-said-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut q = Questions::load(&dir).unwrap();
        let two = ["よい".to_string(), "まだマージしない".into()];
        let on = |note: Option<&str>| crate::task::Answering {
            screen: true,
            note: note.map(Into::into),
            ..Default::default()
        };
        let by =
            |s: &str| crate::task::Answering { by: Some("s-9".into()), said: Some(s.into()), ..Default::default() };
        let mut add = |ask: &str, task: &str, reply: Option<(&str, Option<&str>, crate::task::Answering)>| {
            let id = q
                .add("s-1", Some((task.into(), "題".into())), None, ask, (None, None), None, &two, &[], None)
                .unwrap()
                .id;
            std::thread::sleep(std::time::Duration::from_millis(3));
            if let Some((choice, text, who)) = reply {
                q.answer(&id, choice, text.map(Into::into), who).unwrap();
            }
            q.said("t-1")
        };
        add("選んだだけ", "t-1", Some(("2", None, on(None))));
        add("ひとことつき", "t-1", Some(("1", None, on(Some("見せてから")))));
        add("メインエージェントが伝えた", "t-1", Some(("2", None, by("待って"))));
        add("文だけ", "t-1", Some(("other", Some("直したら見せて"), on(None))));
        add("よその話", "t-2", Some(("1", None, on(None))));
        let got = add("未回答", "t-1", None);
        assert_eq!(
            got,
            [
                "「文だけ」→「直したら見せて」",
                "「メインエージェントが伝えた」→「まだマージしない。待って」",
                "「ひとことつき」→「よい。見せてから」",
                "「選んだだけ」→「まだマージしない」"
            ]
        );
        for i in 0..MAX_TOLD {
            add(&format!("質問 {i}"), "t-1", Some(("1", None, on(None))));
        }
        let got = add("もう1つ", "t-1", None);
        assert!(got.len() == MAX_TOLD + 1 && got.last().unwrap().starts_with("ほか 4 件"), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
