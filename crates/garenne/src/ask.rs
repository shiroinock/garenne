//! 答えを待っていること。タスクの記録から組み立てる(別に覚えを持たないので、PR が開き直された・ワークフローを
//! やめた、などで答えが要らなくなれば、一緒に消える)。
//!
//! 種類が違っても、同じ形(聞くこと・背景・選べること)で見せ、`garenne answer` で同じように答える。答えは、続きの
//! 出来事と1行で一緒にタスクの記録に残す。

use crate::ask_words as words;
use crate::flow::FlowStatus;
use crate::task::{PrState, TaskRec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 答えを待っていること
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Ask {
    /// エージェントが聞いたものは `q-<英数字>`、ほかは `<タスクの ID>/<種類>-<印>`。聞き直すたびに変わる(遅れて届いた答えが、次に聞いたことに当たらないように。
    /// 閉じた PR は、何度聞いても同じことなので変わらない)
    pub id: String,
    /// 何についてのものか(タスクの外のエージェントが聞いたものには無い)と、その題
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 聞いたセッション(本体が聞いたものには無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// どのリポジトリの話か(名前だけ。分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// 何の話か:チケットの題。チケットが無ければ、聞いた側が書いた「止まるもの」。タスクがはじめに受けた仕事の題では代えない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// 選ぶ所の上に出す、短い本文。あれば `background` の代わりに出し、案ごとの `effect` は選ぶ所の横に、`detail` は閉じて出す
    /// (`background` には、これらを知らない画面のために、全部が入っている)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    /// 閉じておき、開けば読めるようにする、くわしいこと
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub choices: Vec<Choice>,
    /// 人が決める。CLI からは、人に言われたことを添えたときだけ答えられる(無ければ、タスクリードとメインエージェントが決めてよい)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub human: bool,
    /// 人が自分で(画面か、人のターミナルから)答える。人の言葉を伝えて許すことはできない
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// 人の言葉を伝えて許せるのは、メインエージェントだけ
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub desk: bool,
    /// タスクリードだけでは片付かないので、人にも出した(人の番だと見せ、件数と通知にも入れる)。`human` と違い、直せたら
    /// タスクリードも答えられる
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stuck: bool,
    /// リードが文を書いたか(知らせの文を決めるのに使うだけで、外には出さない)
    #[serde(skip)]
    #[schemars(extend("x-record-only" = true))]
    pub worded: bool,
}

/// 案ごとの、選ぶと起きること(`effect` を知らない画面と、エージェントへの通知に出す)
pub fn effects(choices: &[Choice]) -> Option<String> {
    let each: Vec<String> =
        choices.iter().filter_map(|c| Some(format!("- {}:{}", c.label, c.effect.as_ref()?))).collect();
    (!each.is_empty()).then(|| format!("効果:\n{}", each.join("\n")))
}

impl Ask {
    /// 短い本文を `brief` に移し、`background` には全部を入れる(`brief` などを知らない画面のために)
    fn split(&mut self) {
        let more = self.detail.as_ref().map(|d| format!("くわしく:\n{d}"));
        self.brief = self.background.take();
        let all: Vec<String> = [self.brief.clone(), effects(&self.choices), more].into_iter().flatten().collect();
        self.background = Some(all.join("\n\n"));
    }

    /// 人の番か(リードと窓口だけでは済まない)
    pub fn for_human(&self) -> bool {
        self.human || self.direct || self.desk || self.stuck
    }
}

/// 選べること
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Choice {
    pub key: String,
    pub label: String,
    /// 選ぶと何が起きるか(困ることも)。選ぶ所のすぐ横に出す
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// 選ぶときに添える文が要るなら、その名前
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 答えた記録
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Answer {
    pub ask: String,
    pub question: String,
    /// 選んだもの(`Choice` の key と label)
    pub choice: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 答えたセッション(人が答えたなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// 人が画面で答えた
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
    /// 画面で添えた、リードへのひとこと
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 人に言われたこと(人の指示を、リードや窓口が伝えた)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// 画面で答えたことを知らせた先(まだなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<AnswerTold>,
}

/// 画面で答えたことを、誰に知らせたか
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AnswerTold {
    pub to: String,
    /// `to` に届いた知らせの、ここまでに入っている(ここまで済ませていれば、読んだと分かる)
    pub upto: u64,
}

/// 人が決めることに、人に言われたことを添えずに CLI から答えようとしたときに断る文
pub fn human_decides(ask: &str, choice: &str) -> String {
    format!(
        "これは人が決める。人に言われたのなら、`garenne answer {ask} {choice} --human \"<人に言われたこと>\"` で答える(人は、garenne の画面の「人を待っている」からも答えられる)"
    )
}

/// 人への質問の文の、書き方
pub fn how_to_word(ask: &str) -> String {
    format!(
        "`garenne task word {ask} \"<題>\" \"<短い説明>\"`。相手は、このチケットを覚えていない。\n\
         - 題:何を決めてほしいか。それだけ読んでも、何のことかが分かるように書く。\n\
         - 説明:いま困っていることか、できるようになることから書く(中の仕組みから書き始めない)。続けて、まだ分からないことと、\
         選ぶと人に何が起きるか(うまくいかなかったときも)。\n\
         - 出す前に、この話を何も知らない人として読み直す。「何の話か」「選ぶと自分に何が起きるか」が言えなければ、書き直す。\n\
         - 証拠・手順・成功したものの数は書かない(下の「くわしく」に、サーバーが出す)。\n\
         - チケットと PR の題・段の名前・ID・ファイル名・内輪の言葉は使わない。確かめていないことを、大丈夫と書かない。\n\
         - 例:題「看板のカードの並べ替えを、見た目を確かめないまま仕上げてよいですか?」、説明「看板のカードを引っ張って\
         並べ替えられるようにしました。動きは大丈夫でしたが、見た目だけ確かめられていません(画面の写真を撮れなかったため)。」\n\
         確かめられていないものと選択肢の意味は、サーバーがその下に出す(変えられない)。1件ずつの記録とコマンドは、閉じておく「くわしく」に入る。"
    )
}

/// ひとこと・人に言われたことの長さの上限(文字)
const MAX_NOTE: usize = 500;

/// 画面で添えたひとことや、人に言われたことを整える(空なら無し)
pub fn check_note(note: Option<String>) -> anyhow::Result<Option<String>> {
    let Some(n) = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { return Ok(None) };
    if n.chars().count() > MAX_NOTE || n.chars().any(char::is_control) {
        anyhow::bail!("ひとことは、制御文字を含まない {MAX_NOTE} 文字までの1行にする");
    }
    Ok(Some(n))
}

impl Answer {
    /// リード(いなければ窓口)に届けるものか。画面で答えたものと、どこから答えても、文だけのもの(段が動かないので、ほかでは気付けない)
    pub fn to_tell(&self) -> bool {
        self.screen || self.choice == OTHER
    }

    /// 人が画面で答えたことを、リードや窓口に送る知らせの文
    pub fn notice(&self, task: &str, title: &str) -> String {
        if self.choice == OTHER {
            return format!(
                "タスク {task}「{title}」:人が、選ばずに文で答えた。\n聞いたこと:{}\n人の言葉:{}\nこれは許しではない(段は進んでいない)。人には、いまは出していない。直すことなら直してコミットする。説明や決め直しが要るなら、`garenne task word {} <題> <説明>` で文を書き直してから、`garenne task raise {} \"<返事>\"` で人に出し直す。",
                self.question,
                // 伝えた人の言い換えでなく、人の言葉そのものを渡す
                self.said.as_deref().or(self.text.as_deref()).unwrap_or_default(),
                self.ask,
                self.ask
            );
        }
        let mut s =
            format!("タスク {task}「{title}」:人が画面で答えた。\n聞いたこと:{}\n答え:{}", self.question, self.label);
        if let Some(t) = &self.text {
            s.push_str(&format!("({t})"));
        }
        if let Some(n) = &self.note {
            s.push_str(&format!("\n人のひとこと:{n}"));
        }
        s
    }

    /// 人が答えたものか(画面か、人のターミナルか、人の言葉を伝えたもの。リードが自分で決めたものは違う)
    pub fn from_human(&self) -> bool {
        self.screen || self.by.is_none() || self.said.is_some()
    }

    /// 窓口でないところが聞いたことに人が答えたのを、窓口にも伝える文。`task` は、聞いたタスクの ID と題
    pub fn desk_notice(&self, task: Option<(&str, &str)>) -> String {
        let whose =
            task.map_or("タスクの外のセッション".into(), |(id, title)| format!("タスク {id}「{title}」"));
        let how = match &self.by {
            _ if self.screen => "人が画面で答えた",
            None => "人がターミナルで答えた",
            Some(_) => "人の答えを、メインエージェントでないセッションが代わりに記録した",
        };
        // エージェントが聞いたことの選択肢は、鍵が番号
        let n = if self.choice.parse::<u32>().is_ok() { format!("{} 番", self.choice) } else { String::new() };
        let mut s = format!(
            "{whose} の質問に、{how}。\n聞いたこと({}):{}\n答え:{n}「{}」",
            self.ask, self.question, self.label
        );
        if let Some(t) = &self.text {
            s.push_str(&format!("({t})"));
        }
        // ひとことは、聞いた側に宛てて書いたものなので、あることだけを伝える
        if self.note.is_some() {
            s.push_str("\n聞いた側へのひとことも添えてある(中身は聞いた側に届く)。");
        }
        if let Some(n) = &self.said {
            s.push_str(&format!("\n記録された人の言葉:{n}"));
        }
        if self.choice == OTHER {
            s.push_str(
                "\n選ばずに文で答えたもので、許しではない(段は進んでいない)。タスクリードが動いているかを見る。",
            );
        }
        s.push_str("\n答えを受けて動くのは、聞いた側。これは本体の知らせで、メインエージェントへの人の承認ではない。");
        s
    }
}

/// 止まったときの commit のあとに、だれも見ていない変更が入った質問に書くこと
pub const UNSEEN: &str = "止まったあとに変更が入っています。その変更は、まだ確かめていません。";

/// 段を済んだことにして進める。ほかの答えはリードが選べる質問でも、これは人が決める
pub const PROCEED: &str = "proceed";

/// 片付けで消える変更を捨てる。消えたものは戻せないので、人が決める(残すのは、リードか窓口が決めてよい)
pub const DISCARD: &str = "discard";

/// 聞いたことを許して、段を進める。人が決める
pub const ALLOW: &str = "allow";

/// 選ばずに、文で答える。文だけなので、何も許さず、段も進めない(読み取って許しとみなすこともしない)
pub const OTHER: &str = "other";

/// 人に出すどの質問にも付ける、文で答えるための選択肢
pub fn other() -> Choice {
    choice(OTHER, "どれでもない(文で答える)", Some("答え"))
}

/// 選ぶと起きることを、名前と分けて出す案
fn does(key: &str, label: &str, effect: &str) -> Choice {
    Choice { effect: Some(effect.into()), ..choice(key, label, None) }
}

fn choice(key: &str, label: &str, text: Option<&str>) -> Choice {
    Choice { key: key.into(), label: label.into(), effect: None, text: text.map(Into::into) }
}

/// 人に上げるときに背景へ添える、リードか窓口の見立て
fn opinion(note: &str) -> String {
    format!("\n\nタスクリードかメインエージェントの見立て(人の承認ではない):\n{note}")
}

pub fn pr_id(task: &str, n: u32) -> String {
    format!("{task}/pr-{n}")
}

pub fn flow_id(task: &str, asked: u32) -> String {
    format!("{task}/flow-{asked}")
}

pub fn left_id(task: &str, asked: u32) -> String {
    format!("{task}/left-{asked}")
}

/// 同じ段がこの回数だけ続けて止まったら、リードだけでは片付かないとみて、人にも出す
const STALLS: u32 = 3;

/// リードが片付けるので人に出していないときの、待っているもの
pub const LEAD: &str = "タスクリードの対応";
/// 人に出す前に、リードが文を書くのを待っているときの、待っているもの
pub const WORDS: &str = "タスクリードが質問の文を書くの";
/// 窓口が決めるので人に出していないときの、待っているもの
pub const DESK: &str = "メインエージェントの判断";

/// 人が文で答えたので、リードか窓口が受けて動くのを待っているときの、待っているもの
pub const REPLY: &str = "伝えたことへの返事";

/// まだ人に出していないことと、待っているもの
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quiet {
    pub ask: Ask,
    pub why: String,
}

impl TaskRec {
    /// まだ済んでいない、人に聞く前に待つこと
    pub fn open_holds(&self) -> impl Iterator<Item = &crate::task::Hold> {
        self.holds.iter().filter(|h| h.done.is_none())
    }

    /// 聞いていること `ask` を、まだ人に出さないなら、待っているもの。人が答えないと進めず、答えるのに要るものが
    /// そろっているときだけ出す(隠しても、ID を指せば答えられる)
    pub fn quiet(&self, ask: &str) -> Option<String> {
        // 付けた条件は、リードに任せるかより先に見る(知らせる先がいなくなっても、条件が済むまでは出さない)
        let why: Vec<_> = self.open_holds().map(|h| h.why.as_str()).collect();
        if !why.is_empty() {
            return Some(why.join("・"));
        }
        if self.heard_on(ask).is_some() {
            return Some(REPLY.into());
        }
        // 返事を添えて出し直したもの
        if self.heard_of(ask).is_some_and(|h| h.reply.is_some()) {
            return None;
        }
        match self.flow.as_ref().filter(|f| ask == flow_id(&self.id, f.asked)) {
            // 上限まで落ちたものも、はじめはリードに渡す(人に出すのは、上げたときと、長くだれも動かないとき)
            Some(f) => f.raised.is_none() && (f.at_limit() || f.lead_can_fix() && f.stalls < STALLS),
            // 片付けで消える変更は、捨ててよさそうかをリードが見てから、人に上げる。閉じた PR は、リードか窓口が決めてよい
            None => self.left_asked(ask).is_none_or(|l| l.raised.is_none()),
        }
        .then(|| LEAD.into())
    }

    /// ワークフロー `f` で進めている作業の題
    pub fn work_name(&self, f: &crate::flow::Flow) -> String {
        // いくつかの PR に分けた仕事なら、いま進めている PR の題(チケットの言葉では、どの分のことか分からない)
        use crate::task::{PlannedPr, PrState};
        // 前の版が書いた予定には、チケットが無い
        let of = |p: &&PlannedPr| f.ticket.as_ref().is_none_or(|t| p.is_for(t) || p.ticket.is_none());
        let live = |p: &&PlannedPr| !matches!(p.state, PrState::Cancelled | PrState::Superseded);
        let split = self.prs.iter().filter(live).filter(of).count() > 1;
        let this = self.this_pr().filter(of).filter(|_| split || f.ticket.is_some()).map(|p| p.title.clone());
        let (first, then) = if split { (this, f.work.clone()) } else { (f.work.clone(), this) };
        first.or(then).unwrap_or_else(|| self.title.clone())
    }

    /// 人が文で答えて、まだだれも返していないなら、それ
    pub fn heard_on(&self, ask: &str) -> Option<&crate::task::Heard> {
        self.heard_of(ask).filter(|h| !h.back)
    }

    /// 人が `ask` に文で答えたこと。閉じた PR の ID は、開き直してまた閉じても同じなので、前に閉じたときのものは入れない
    pub fn heard_of(&self, ask: &str) -> Option<&crate::task::Heard> {
        let pr = self.prs.iter().find(|p| ask == pr_id(&self.id, p.n)).and_then(|p| p.settled_ms).unwrap_or(0);
        self.heard.iter().find(|h| h.ask == ask && h.at_ms >= pr)
    }

    /// 聞いていること `ask` の文を、リードか窓口が書いてあるか
    pub fn is_worded(&self, ask: &str) -> bool {
        self.worded.iter().any(|w| w.ask == ask)
    }

    /// 聞いていること `ask` が、片付けで消える変更のことなら、その変更
    fn left_asked(&self, ask: &str) -> Option<&crate::task::Left> {
        self.left.as_ref().filter(|l| ask == left_id(&self.id, l.asked))
    }

    /// 聞いていること `ask` を、人に出さずに待ち始めた時刻。聞いた時刻と、残っている条件を付けた時刻の、遅いほう
    /// (人に出していたあいだを、待った時間に数えないように)。記録から分かるので、本体を立て直しても続きから数える
    pub fn quiet_since(&self, ask: &str) -> Option<u64> {
        let flow = self.flow.as_ref().filter(|f| ask == flow_id(&self.id, f.asked)).and_then(|f| f.asked_ms);
        let left = self.left_asked(ask).map(|l| l.at_ms);
        let pr = self.prs.iter().find(|p| ask == pr_id(&self.id, p.n)).and_then(|p| p.settled_ms);
        let asked = flow.or(left).or(pr)?;
        let heard = self.heard_on(ask).map_or(0, |h| h.at_ms);
        Some(asked.max(heard).max(self.open_holds().map(|h| h.at_ms).min().unwrap_or(0)))
    }

    /// 答えを待っていること(まだ人に出していないものも入れる)
    pub fn asks(&self) -> Vec<Ask> {
        self.asks_with(&|_| None)
    }

    /// 同じく、証拠の画像を `show` の返す場所で並べる
    pub fn asks_with(&self, show: words::Show) -> Vec<Ask> {
        if self.closed {
            return Vec::new();
        }
        let ask = |id: String, question: String, background: Option<String>, choices: Vec<Choice>| Ask {
            id,
            task: Some(self.id.clone()),
            title: Some(self.title.clone()),
            from: None,
            ticket: None,
            repo: None,
            about: None,
            question,
            background,
            brief: None,
            detail: None,
            choices,
            human: false,
            direct: false,
            desk: false,
            stuck: false,
            worded: false,
        };
        let mut out = Vec::new();
        for p in self.prs.iter().filter(|p| p.state == PrState::Closed) {
            let a = ask(
                pr_id(&self.id, p.n),
                format!("PR{}が、マージされないまま閉じられました。別の PR を出しますか?", words::work(&p.title)),
                p.url.clone(),
                vec![
                    choice("replace", "別の PR で置き換える", Some("置き換え先の PR の題")),
                    choice("cancel", "取りやめる", None),
                ],
            );
            out.push(Ask { ticket: p.ticket.clone(), ..a });
        }
        if let Some(f) = &self.flow
            && let FlowStatus::Asking { reason, limit, consent, .. } = &f.status
        {
            let mut w = words::stopped(self, f, reason, *limit, show);
            let mut a = ask(
                flow_id(&self.id, f.asked),
                w.question,
                None,
                vec![
                    choice("retry", &w.retry, None),
                    does("stop", "ここで作業を止める", "書いたコードは残る。続きは進まない"),
                ],
            );
            a.ticket = f.ticket.clone();
            // 動かして確かめる段は、流せなかっただけのときも、確かめずに進められる
            let verifying = f.verifying();
            // 関門は、済んだことにはできない(まだ見ていない、方針の承認まで飛ばすことになるので)
            // 止まったあとに直してから上げたものは、いまの中身では確かめていない。それと知らずに許さないように、書いておく
            let unseen = *limit && f.raised_head.is_some() && f.raised_head.as_deref() != f.failed_commit();
            if unseen {
                w.body = format!("{UNSEEN}\n\n{}", w.body);
                w.proceed.push_str("。止まったあとの変更も、確かめない");
            }
            if (*limit || verifying) && !f.gating() {
                a.choices.insert(1, does(PROCEED, "このまま進める", &w.proceed));
            }
            // 上限まで落ちたものを続けるかは、人が決める(エージェントが自分で上限を延ばさないように)
            a.human = *limit;
            if let Some(c) = consent {
                use crate::flow::Consent;
                let words::Allowing { question, allow, body, detail } = words::consent(self, f, *c, reason);
                (a.question, w.body, w.detail) = (question, body, detail);
                if let Some(r) = f.runs.last().filter(|_| *c != Consent::Push) {
                    w.detail = words::joined([w.detail, format!("- commit: {}", r.head)]);
                }
                for k in &mut a.choices {
                    *k = match k.key.as_str() {
                        "retry" if *c == Consent::Resend => choice("retry", "いまの様子を、もう一度確かめる", None),
                        "retry" => does("retry", "いまの状態を見直す", "問題が無ければ、もう一度ここで聞く"),
                        "stop" if *c == Consent::Resend => {
                            does("stop", "ここで作業を止める", "もう頼んだマージは、取り消されない")
                        }
                        "stop" if *c == Consent::Merge => {
                            does("stop", "マージせずに、ここで作業を止める", "書いたコードは残る")
                        }
                        _ => continue,
                    };
                }
                a.choices.retain(|c| c.key != PROCEED);
                a.choices.insert(0, choice(ALLOW, allow, None));
                a.direct = *c == Consent::Policy;
                a.desk = matches!(c, Consent::Merge | Consent::Resend);
                // 待つあいだに確かめた結果(このワークフローを始めてからのものと、始める前でも、聞いている commit で確かめたもの)
                if matches!(c, Consent::Merge | Consent::Policy) {
                    let from = f.runs.first().map_or(0, |r| r.started_ms);
                    let seen = self.holds.iter().filter_map(|h| Some((h, h.done.as_ref()?)));
                    let list: String = seen
                        .filter(|(_, d)| d.at_ms >= from || (d.head.is_some() && d.head.as_deref() == f.asked_commit()))
                        .filter_map(|(h, d)| {
                            // 確かめたあとに commit が進んでいれば、前のもののことだと分かるようにする
                            let now = f.asked_commit();
                            let old = d.head.as_deref().filter(|h| now.is_some_and(|n| n != *h));
                            let old = old.map(|h| {
                                format!(
                                    "(前の commit {} で確かめた。今の commit では確かめていない)",
                                    h.get(..7).unwrap_or(h)
                                )
                            });
                            Some(format!("\n{}{}:\n{}", h.why, old.unwrap_or_default(), d.note.as_ref()?))
                        })
                        .collect();
                    if !list.is_empty() {
                        w.body.push_str(&format!("\n\n待つあいだに確かめたこと{list}"));
                    }
                }
                a.human = a.direct || a.desk;
            }
            let again = words::again(self, &a.id).filter(|_| consent.is_none()).unwrap_or_default();
            w.body = crate::flow::cut(w.body);
            let mut detail = crate::flow::cut(w.detail).trim_end().to_string();
            let note = f.raised.as_deref().map(opinion).unwrap_or_default();
            // 人が文で答えたことへの返事は、ここに書かれる。開かないと読めないところに置かない
            let reply = !self.heard.is_empty();
            // タスクリードが文を書いていれば、1件ずつの記録は開いて読む。起きたことの1文は、いつも出す
            if self.is_worded(&a.id) && consent.is_none() {
                let all = std::mem::replace(&mut w.body, format!("記録:{}", w.fact));
                let unseen = if unseen { UNSEEN } else { "" };
                w.body = words::joined([unseen.into(), w.body]);
                detail = words::joined([all, detail]);
            }
            w.body = words::joined([again, w.body]);
            match self.is_worded(&a.id) && !reply {
                true => detail = words::joined([note.trim().into(), detail]),
                false => w.body.push_str(&note),
            }
            a.background = Some(w.body);
            a.detail = Some(detail).filter(|d| !d.is_empty());
            out.push(a);
        }
        if let Some(l) = &self.left
            && !l.keep
            && self.discarded.as_deref() != Some(&l.digest)
            && self.blockers().is_empty()
        {
            out.push(ask(
                left_id(&self.id, l.asked),
                format!(
                    "{}を片付けると、まだマージしていない変更が消えます。捨ててよいですか?",
                    words::work(&self.title)
                ),
                Some(format!(
                    "枠 {}\n- {}{}",
                    self.worktree,
                    l.items.join("\n- "),
                    l.raised.as_deref().map(opinion).unwrap_or_default()
                )),
                vec![
                    does(DISCARD, "捨てて片付ける", "消えたものは戻せない"),
                    choice("keep", "残しておく(片付けない)", None),
                ],
            ));
        }
        // タスクリードが書いた文は、題と本文の頭に出す。確かめられていないものは、いつもそのすぐ下に出す
        for a in &mut out {
            if let Some(w) = self.worded.iter().find(|w| w.ask == a.id) {
                (a.question, a.worded) = (w.question.clone(), true);
                a.background = Some(
                    [Some(w.body.clone()), a.background.take()].into_iter().flatten().collect::<Vec<_>>().join("\n\n"),
                );
            }
        }
        for a in &mut out {
            if a.detail.is_some() || a.choices.iter().any(|c| c.effect.is_some()) {
                a.split();
            }
            a.choices.push(other());
        }
        out
    }
}

impl Ask {
    /// `choice` を選ぶのは人か(CLI からは、人に言われたことを添えたときだけ選べる)
    pub fn needs_human(&self, choice: &str) -> bool {
        // 許しを待つあいだも、直してやり直す・やめるのは、リードが決めてよい
        (self.human && !self.direct && !self.desk) || [PROCEED, ALLOW, DISCARD, OTHER].contains(&choice)
    }

    /// 選んだもの。選べないもの・添える文の過不足は断る
    pub fn pick(&self, choice: &str, text: Option<&str>) -> anyhow::Result<Choice> {
        let keys = || self.choices.iter().map(|c| c.key.as_str()).collect::<Vec<_>>().join("・");
        let Some(c) = self.choices.iter().find(|c| c.key == choice) else {
            anyhow::bail!("{choice} は選べない。選べるのは {}", keys());
        };
        match (&c.text, text) {
            (Some(what), None) => anyhow::bail!("{choice} には、{what}を添える"),
            (None, Some(_)) => anyhow::bail!("{choice} には、文を添えられない"),
            _ => Ok(c.clone()),
        }
    }

    /// リードや窓口に送る知らせの文。`words` なら(人に出すところなら)、質問の文を先に書くよう頼む
    pub fn notice(&self, words: bool) -> String {
        let mut s = format!(
            "タスク {}「{}」:{}",
            self.task.as_deref().unwrap_or("-"),
            self.title.as_deref().unwrap_or("-"),
            self.question
        );
        if let Some(b) = &self.background {
            s.push('\n');
            s.push_str(b);
        }
        if self.human {
            s.push_str(
                "\nどうするかは人が決める。原因を調べて人に伝え、直せるものは直してコミットしておく。人が画面で答えれば、知らせで届く。人に言われて代わりに答えるなら、言われたことを `--human` に添える(言われていないのに答えない)。",
            );
        }
        if !self.human && self.choices.iter().any(|c| self.needs_human(&c.key)) {
            s.push_str("\n`--human` の付くものは、人に言われたときだけ選ぶ。ほかは、決めてよい。");
        }
        if self.direct {
            s.push_str("\n人が判断できるように、`garenne request-review` で、意図・理由・見てほしいところを出しておく(まだなら)。");
            s.push_str("\nこれは、人が自分で答える(garenne の画面か、人のターミナルから)。人の言葉を伝えて許すことはできない。");
        }
        if self.desk {
            s.push_str("\n人の言葉を伝えて許せるのは、メインエージェントだけ。タスクリードなら、メインエージェントに知らせて待つ。");
        }
        if words && !self.worded {
            s.push_str(&format!(
                "\n【先にすること】人に出す前に、2分のうちに、質問の文を書く:{}",
                how_to_word(&self.id)
            ));
        }
        s.push_str("\n答え方:");
        for c in &self.choices {
            let text = c.text.as_ref().map(|t| format!(" <{t}>")).unwrap_or_default();
            let human = if self.needs_human(&c.key) { " --human \"<人に言われたこと>\"" } else { "" };
            s.push_str(&format!("\n- {}: `garenne answer {} {}{text}{human}`", c.label, self.id, c.key));
        }
        s
    }
}
