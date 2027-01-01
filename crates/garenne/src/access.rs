//! 誰が何を頼めるかの決まり。ここだけに書き、外には触らない(呼び手とタスクの様子を受け取って、よいか断るかを返す)。
//!
//! 呼び手は `GARENNE_SESSION_ID` で見分ける。取り違えを防ぐための印で、偽りは防がない(エージェントが変数を外せば、
//! 人の頼みになる)。同じユーザーのプログラムを隔てる安全の境界ではない。
//!
//! | 頼み | 人 | 窓口 | リード | ほか |
//! |---|---|---|---|---|
//! | タスクを立てる | ○ | ○ | 自分のタスクの子として | × |
//! | タスクを進める・片付ける | ○ | ○ | 自分のタスクだけ | × |
//! | 人の言葉を、質問の答えとして伝える | ○ | ○ | 自分のタスクのもの | 自分が聞いたもの |
//! | マージしてよいという人の言葉を伝える | ○ | ○ | × | × |
//! | 方針の承認に答える | ○ | × | × | × |
//! | 決定を記録する | 画面から(入り口はまだ無い) | ○ | 自分のタスクだけ | × |
//! | チケットを書く | 未着手 | 候補(人の言葉を添えれば未着手) | 候補 | 候補 |
//! | チケットを渡す | ○ | ○ | × | × |
//! | チケットに、どこでもできる(クラウドに出してよい)と付ける・決まっていないに戻す | ○ | ○ | × | × |
//! | クラウドに頼む文を取る・頼んだと書く・手元に戻す | ○ | ○ | × | × |
//! | 候補を選ぶ・候補に戻す・担当を変える・取りやめる | ○ | 人の言葉を添えて | × | ×(自分の書いた候補の取りやめだけ) |
//! | チケットを済ませる | ○ | ○ | 自分のタスクのもの | × |
//! | 渡していないチケットを、マージ済みの PR を根拠に済ませる | ○ | ○ | ○(開いているタスクのリード) | × |
//! | routine をオンにする・今すぐ流す | ○ | × | × | × |
//! | 任せる範囲の表を決める | ○ | × | × | × |
//! | routine をオフにする | ○ | ○ | × | × |
//! | セッションを立てる | ○ | 窓口の役は付けられない | 窓口の役は付けられない。自分のタスクの中に、リードは立てられない | 窓口の役は付けられない |
//! | 役を変える | ○ | 窓口の役と、自分の役のほか | 自分のタスクの中の、実装の役だけ | × |
//! | レビューの役を付け外しする(立て直し) | ○ | × | × | × |
//! | シェルのペインのエージェントを届け出る | ○(ラッパー) | × | × | × |
//! | 知らせを送る | 報告と質問のほか | ○ | ○ | ○ |
//! | 知らせを、済んだとせずに見る | ○ | 自分宛てだけ | 自分宛てだけ | 自分宛てだけ |
//!
//! 一覧を見る・セッションを止めるのは、誰でもできる。自分宛ての知らせを読む・済ませるのと、上に送るのは、「自分」が
//! 要るので、セッションからだけ。

use crate::proto::Kind;
use crate::session::{Role, Sessions};
use crate::task::{TaskRec, Tasks};
use crate::ticket::{State, Ticket};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

/// 頼んだ人
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// 人(セッションの外の CLI か、画面)
    Human,
    /// セッションの中から。役は今のもの
    /// `dir` は、頼んだときの作業フォルダ
    Session { id: String, role: Option<Role>, dir: Option<PathBuf> },
}

impl Caller {
    pub fn of(from: Option<&str>, dir: Option<PathBuf>, sessions: &Sessions) -> Caller {
        match from {
            None => Caller::Human,
            Some(id) => Caller::Session { id: id.into(), role: sessions.get(id).and_then(|r| r.role), dir },
        }
    }

    pub fn human(&self) -> bool {
        *self == Caller::Human
    }

    pub fn role(&self) -> Option<Role> {
        match self {
            Caller::Human => None,
            Caller::Session { role, .. } => *role,
        }
    }

    /// タスク `t` のリードで、今もリードの役か
    pub fn leads(&self, t: &TaskRec) -> bool {
        matches!(self, Caller::Session { id, role: Some(Role::Lead), .. } if t.lead.as_deref() == Some(id))
    }

    /// 今リードをしている、開いているタスク(2つあれば、頼んだフォルダのほう。決まらなければ断る)
    pub fn led_task<'a>(&self, tasks: &'a Tasks) -> Result<Option<&'a TaskRec>> {
        let Caller::Session { id, dir, .. } = self else { return Ok(None) };
        let led: Vec<_> = tasks.held(id).into_iter().filter(|t| self.leads(t)).collect();
        tasks.pick(id, led, dir.as_deref())
    }

    /// 同じ呼び手が、フォルダ `dir` で頼んだとしたら
    pub fn at(&self, dir: PathBuf) -> Caller {
        match self.clone() {
            Caller::Session { id, role, .. } => Caller::Session { id, role, dir: Some(dir) },
            Caller::Human => Caller::Human,
        }
    }

    /// 開いているタスクの、どれかのリードか
    fn leads_any(&self, tasks: &Tasks) -> bool {
        matches!(self, Caller::Session { id, .. } if tasks.held(id).iter().any(|t| self.leads(t)))
    }

    /// 人・窓口・`t` のリード
    fn runs(&self, t: &TaskRec) -> bool {
        self.human() || self.role() == Some(Role::Desk) || self.leads(t)
    }
}

/// タスクを立ててよいか。よければ、親にするタスクの ID を返す(人と窓口が頼むものには、親が無い)
pub fn new_task(c: &Caller, tasks: &Tasks) -> Result<Option<String>> {
    match (c, c.role()) {
        (Caller::Human, _) | (_, Some(Role::Desk)) => Ok(None),
        // リードの役を持つだけの、タスクの中のセッションは、子を立てない
        (_, Some(Role::Lead)) => c
            .led_task(tasks)?
            .map(|t| Some(t.id.clone()))
            .context("タスクリードだが、どのタスクのタスクリードでもない。子のタスクは、タスクリードから頼む"),
        _ => bail!("タスクを頼めるのは、人・メインエージェント・タスクリードだけ"),
    }
}

/// タスクを進める・片付けることを頼んでよいか
pub fn act_on_task(c: &Caller, t: &TaskRec) -> Result<()> {
    if !c.runs(t) {
        bail!("タスク {} に頼めるのは、人・メインエージェント・そのタスクのタスクリードだけ", t.id);
    }
    Ok(())
}

/// 段を進めてよいという人の許しを、伝えてよいか。方針の承認は人が自分で答える。マージは、リードが自分の PR を自分で
/// 通せないように、窓口だけが伝えられる
pub fn allow(c: &Caller, what: crate::flow::Consent) -> Result<()> {
    use crate::flow::Consent::*;
    let desk = c.role() == Some(Role::Desk);
    match what {
        _ if c.human() => Ok(()),
        Policy => bail!(
            "これは、人が自分で答える(garenne の画面か、人のターミナルから)。人の言葉を伝えて答えることはできない"
        ),
        Merge | Resend if !desk => bail!("マージしてよいという人の言葉を伝えられるのは、メインエージェントだけ"),
        _ => Ok(()),
    }
}

/// 質問に、人に言われたことを添えて答えてよいか(`by` は聞いたセッション、`t` は聞いたときのタスク)
pub fn answer_question(c: &Caller, by: &str, t: Option<&TaskRec>) -> Result<()> {
    let asker = matches!(c, Caller::Session { id, .. } if id == by);
    if !(c.human() || asker || c.role() == Some(Role::Desk) || t.is_some_and(|t| c.leads(t))) {
        bail!(
            "この質問に、人の言葉を伝えられるのは、メインエージェント・そのタスクのタスクリード・聞いたセッションだけ"
        );
    }
    Ok(())
}

/// 人と窓口か(チケットを渡す・直す・済ませる)
fn runs_tickets(c: &Caller) -> bool {
    c.human() || c.role() == Some(Role::Desk)
}

/// 書いたチケットの、始めの状態。未着手は、人が着手してよいと言ったものだけ。窓口は、人の言葉 `said` を添える
pub fn written(c: &Caller, said: Option<&str>) -> Result<State> {
    if c.human() {
        return Ok(State::Todo);
    }
    match said {
        None => Ok(State::Candidate),
        Some(_) => ticket_by_human(c, said, "チケットを未着手にする").map(|_| State::Todo),
    }
}

/// 人が決めること(候補を選ぶ・担当を変えるなど)を頼んでよいか。窓口は、人に言われたこと `said` を添える
pub fn ticket_by_human(c: &Caller, said: Option<&str>, what: &str) -> Result<()> {
    match c {
        Caller::Human => Ok(()),
        Caller::Session { role: Some(Role::Desk), .. } if said.is_some() => Ok(()),
        Caller::Session { role: Some(Role::Desk), .. } => {
            bail!("{what}のは人が決める。人に言われたら、その言葉を --human に添える")
        }
        _ => bail!("{what}のは人が決める。頼めるのは、人と、人の言葉を添えたメインエージェントだけ"),
    }
}

/// 読んでいない出来事を見てよいか。メインエージェントに届いた知らせが入るので、ほかのセッションには見せない
pub fn see_unread(c: &Caller) -> Result<()> {
    if !c.human() && c.role() != Some(Role::Desk) {
        bail!("読んでいない出来事を見られるのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// 読んだ印を動かしてよいか。人が読んだかは人にしか分からないので、言葉を添えても代わりにはできない
pub fn mark_read(c: &Caller) -> Result<()> {
    if !c.human() {
        bail!("読んだ印を動かせるのは、人だけ(画面か、セッションの外のターミナルから)");
    }
    Ok(())
}

/// チケットを渡してよいか
pub fn give_ticket(c: &Caller) -> Result<()> {
    if !runs_tickets(c) {
        bail!("チケットを渡せるのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// どこでできるかに `place` を付けてよいか。クラウドに出しうるほうへ動かすのは、人と窓口だけ(この Mac が要ると付けるのは、
/// 直してよいセッションなら、だれでも)
pub fn place_ticket(c: &Caller, place: crate::cloud::Where) -> Result<()> {
    if place != crate::cloud::Where::Mac && !runs_tickets(c) {
        bail!("どこでもできると付ける・決まっていないに戻すのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// クラウドに頼む文を取る・頼んだと書く・手元に戻すのを頼んでよいか
pub fn cloud_ticket(c: &Caller) -> Result<()> {
    if !runs_tickets(c) {
        bail!("クラウドに頼む文を取る・頼んだと書く・手元に戻すのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// 自分のもう1つのタスクとして、チケット `t` を始めてよいか。元のタスクのほかに1つまでで、同じリポジトリのものだけ
pub fn take_ticket(c: &Caller, t: &Ticket, tasks: &Tasks) -> Result<()> {
    let Caller::Session { id, role: Some(Role::Lead), .. } = c else {
        bail!("もう1つのタスクとして始められるのは、タスクリードだけ(メインエージェントと人は `garenne ticket start`)");
    };
    let held = tasks.held(id);
    let [own] = held.as_slice() else {
        match held.len() {
            0 => bail!("どのタスクのタスクリードでもないので、もう1つは始められない"),
            _ => bail!("もうタスクを {} つ持っている。どちらかを片付けてから始める", held.len()),
        }
    };
    if !c.leads(own) {
        bail!("タスク {} のタスクリードでないので、もう1つは始められない", own.id);
    }
    if own.repo != t.repo {
        bail!("チケット {} は、ほかのリポジトリ({})のもの。始められるのは、同じリポジトリのものだけ", t.id, t.repo);
    }
    Ok(())
}

/// 自分の書いた候補か
fn own_candidate(c: &Caller, t: &Ticket) -> bool {
    matches!(c, Caller::Session { id, .. } if t.by.as_ref() == Some(id)) && t.state == State::Candidate
}

/// チケットを直してよいか
pub fn edit_ticket(c: &Caller, t: &Ticket) -> Result<()> {
    if !(runs_tickets(c) || own_candidate(c, t)) {
        bail!("チケットを直せるのは、人・メインエージェントと、まだ候補のものを書いたセッションだけ");
    }
    Ok(())
}

/// チケットを取りやめてよいか
pub fn cancel_ticket(c: &Caller, t: &Ticket, said: Option<&str>) -> Result<()> {
    if own_candidate(c, t) {
        return Ok(());
    }
    ticket_by_human(c, said, "チケットを取りやめる").map_err(|e| with_pr_hint(e, t))
}

/// 断るときに、もう片付いているなら PR を根拠に済みにできることを添える
fn with_pr_hint(e: anyhow::Error, t: &Ticket) -> anyhow::Error {
    if !matches!(t.state, State::Candidate | State::Todo) {
        return e;
    }
    anyhow::anyhow!(
        "{e:#}。もう片付いているなら、メインエージェントとタスクリードは、マージ済みの PR を根拠に済みにできる(`garenne ticket done {} --by-pr <PR の URL>`)",
        t.id
    )
}

/// マージ済みの PR を根拠に、チケットを済みにしてよいか
pub fn finish_by_pr(c: &Caller, t: &Ticket, tasks: &Tasks) -> Result<()> {
    if !(runs_tickets(c) || c.leads_any(tasks)) {
        bail!("PR を根拠にチケットを済みにできるのは、人・メインエージェント・開いているタスクのタスクリードだけ");
    }
    match t.state {
        State::Candidate | State::Todo => Ok(()),
        State::Assigned => {
            bail!(
                "チケット {} は、もうタスクリードに渡してある。その最後の PR がマージされれば、本体が済みにする。PR の無い仕事なら、担当するタスクリードかメインエージェントが `garenne ticket done {0} --why <根拠>` で伝える",
                t.id
            )
        }
        State::Done | State::Cancelled => bail!("チケット {} は、もう{}", t.id, t.state.label()),
    }
}

/// チケットを済みにしてよいか(`task` は担当のタスク)
pub fn finish_ticket(c: &Caller, t: &Ticket, task: Option<&TaskRec>) -> Result<()> {
    if t.state == State::Candidate && !c.human() {
        let e = anyhow::anyhow!("チケット {} は候補。人が選ぶまで済みにできない", t.id);
        return Err(with_pr_hint(e, t));
    }
    if !(runs_tickets(c) || task.is_some_and(|t| c.leads(t))) {
        let e = anyhow::anyhow!(
            "チケットを済みにできるのは、人・メインエージェント・そのチケットを担当するタスクリードだけ"
        );
        return Err(with_pr_hint(e, t));
    }
    Ok(())
}

/// 人だけの頼み(routine をオンにする・今すぐ流す)か。オンにすることが、そのあとの回をまとめて承認することになる
pub fn routine_by_human(c: &Caller, what: &str) -> Result<()> {
    if !c.human() {
        bail!("{what}のは人だけ。人が、garenne の画面(オン・オフ)か、セッションの外のターミナルでする");
    }
    Ok(())
}

/// 任せる範囲の表を決めてよいか。人の言葉を添えても、代わりには決められない(任せる範囲を、任された側が広げないように)
pub fn scope_by_human(c: &Caller) -> Result<()> {
    if !c.human() {
        bail!("任せる範囲の表を決めるのは人だけ。人が、セッションの外のターミナルで `garenne scope accept` を流す");
    }
    Ok(())
}

/// routine をオフにしてよいか
pub fn routine_off(c: &Caller) -> Result<()> {
    if !runs_tickets(c) {
        bail!("routine をオフにできるのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// 決定を記録する人の ID。人の決定は、エージェントが人のふりをして記録しないよう、CLI からは受け付けない
pub fn decider(from: Option<String>) -> Result<String> {
    from.context(
        "人の決定は、garenne の画面の入り口から記録する(画面には、まだ入り口が無い)。セッションの中からは、タスクリードかメインエージェントが記録する",
    )
}

/// タスク `t` の決定を記録してよいか(人のものは、先に `decider` で断る)
pub fn decide(c: &Caller, t: &TaskRec) -> Result<()> {
    if c.human() || !c.runs(t) {
        bail!("決定を記録できるのは、そのタスクのタスクリードとメインエージェントだけ");
    }
    Ok(())
}

/// 役 `role` を付けて、セッションを立ててよいか(窓口は人が決める。エージェントが立てるセッションは、リードや実装の
/// 下で動くもの)
pub fn start(from: Option<&str>, role: Option<Role>) -> Result<()> {
    if from.is_some() && role == Some(Role::Desk) {
        bail!("メインエージェントは人が決める。エージェントの中からは、メインエージェントのセッションを立てられない");
    }
    Ok(())
}

/// タスクのリードが、そのタスクの中に、役 `role` のセッションを立ててよいか(リードは、人がタスクを立てて付ける)
pub fn start_in_task(role: Option<Role>) -> Result<()> {
    if role == Some(Role::Lead) {
        bail!("タスクの中には、タスクリードの役のセッションを立てられない。子のタスクは `garenne task new` で頼む");
    }
    Ok(())
}

/// セッション `target` の役を、今の `now` から `to` に変えてよいか。`in_task` は、`target` が呼び手のリードするタスクの
/// 中にいるか(`in_led_task`)
pub fn set_role(c: &Caller, target: &str, now: Option<Role>, to: Option<Role>, in_task: bool) -> Result<()> {
    let Caller::Session { id, role, .. } = c else { return Ok(()) };
    // 窓口の役そのものを動かす(付ける・外す・移す)のは人だけ(エージェントが窓口を取り違えて動かさないように)
    if to == Some(Role::Desk) {
        bail!("メインエージェントは人が付ける。セッションの中からは付けられない");
    }
    if id == target {
        bail!("自分の役は、セッションの中からは変えられない");
    }
    match role {
        Some(Role::Desk) => {}
        // リードは、自分のタスクの中のセッションに、実装の役を付ける・外すことだけできる(レビューの役は、読むだけの
        // 道具で立て直すので、人が頼む)
        Some(Role::Lead) => {
            if !matches!(to, None | Some(Role::Implement)) {
                bail!(
                    "タスクリードが付けられるのは実装の役だけ(レビューは `--role review` で立てる。タスクリードとメインエージェントは人が付ける)"
                );
            }
            if !matches!(now, None | Some(Role::Implement)) {
                bail!("タスクリードが変えられるのは、実装の役か役の無いセッションだけ");
            }
            if !in_task {
                bail!("タスクリードが役を変えられるのは、自分のタスクの中のセッションだけ");
            }
        }
        _ => bail!("ほかのセッションの役を変えられるのは、メインエージェント・人・そのタスクのタスクリードだけ"),
    }
    if now == Some(Role::Desk) {
        bail!("メインエージェントの役は人が外す。セッションの中からは外せない");
    }
    Ok(())
}

/// セッション `target` が、`me` のリードする、開いているタスクの中にいるか(`me` が今もリードの役かは見ない)
pub fn in_led_task(tasks: &Tasks, me: &str, target: &str) -> bool {
    tasks.held(me).iter().any(|t| t.lead.as_deref() == Some(me) && t.sessions.iter().any(|s| s == target))
}

/// レビューの役の付け外し(道具の縛りを変える立て直し)を頼んでよいか
pub fn switch_review(from: Option<&str>) -> Result<()> {
    if from.is_some() {
        bail!("レビューの役の付け外しは、立て直しが要るので人が頼む。セッションの中からは頼めない");
    }
    Ok(())
}

/// セッションを、同じ会話のまま起動し直してよいか
pub fn relaunch(from: Option<&str>) -> Result<()> {
    if from.is_some() {
        bail!("セッションを起動し直すのは、人だけ。セッションの中からは頼めない");
    }
    Ok(())
}

/// 終わったセッションを、会話の続きから始めてよいか(動いているものは止めないので、メインエージェントからも頼める)
pub fn resume(c: &Caller) -> Result<()> {
    if !c.human() && c.role() != Some(Role::Desk) {
        bail!("終わったセッションを続きから始められるのは、人とメインエージェントだけ");
    }
    Ok(())
}

/// シェルのペインで立てたエージェントを届け出てよいか(届け出るのは、エージェントの外にいるラッパー)
pub fn adopt(from: Option<&str>) -> Result<()> {
    if from.is_some() {
        bail!("エージェントの中からは届け出られない");
    }
    Ok(())
}

/// 種類 `kind` の知らせを送ってよいか(報告と質問は、送ったセッションが分からないと扱えない)
pub fn notify(from: Option<&str>, kind: Kind) -> Result<()> {
    if kind.needs_session() && from.is_none() {
        bail!("{kind:?} の通知は、セッションからしか送れない({} が無い)", crate::SESSION_ENV);
    }
    Ok(())
}

/// `session` 宛ての知らせを、済んだとせずに見てよいか(エージェントどうしで読み合わない)
pub fn peek(from: Option<&str>, session: &str) -> Result<()> {
    if from.is_some_and(|f| f != session) {
        bail!("ほかのセッション宛ての通知は、セッションからは見られない");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::Created;

    fn who(id: &str, role: Option<Role>) -> Caller {
        Caller::Session { id: id.into(), role, dir: None }
    }

    /// 2つのタスク:a はリード lead と中のセッション imp、b は別のリード other
    fn created(n: &str) -> Created {
        Created {
            title: n.into(),
            body: None,
            repo: "/r".into(),
            base: "main".into(),
            start: "origin/main".into(),
            branch: format!("o/{n}"),
            worktree: format!("/w/{n}"),
            origin: None,
            parent: None,
            by: None,
        }
    }

    fn tasks(name: &str) -> (Tasks, String, String, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("garenne-access-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let mut make = |n: &str, lead: &str| {
            let id = t.mint_id().unwrap();
            t.create(&id, created(n)).unwrap();
            t.join(&id, lead, true).unwrap();
            id
        };
        let (a, b) = (make("a", "claude-llllll"), make("b", "claude-oooooo"));
        t.join(&a, "claude-iiiiii", false).unwrap();
        (t, a, b, d)
    }

    /// 許しを伝えられるのは、方針の承認は人だけ、マージは人と窓口だけ(人の言葉が要るかは、別に確かめる)
    #[test]
    fn who_can_pass_on_a_consent() {
        use crate::flow::Consent::*;
        for (c, policy, merge, rest) in [
            (Caller::Human, true, true, true),
            (who("d", Some(Role::Desk)), false, true, true),
            (who("l", Some(Role::Lead)), false, false, true),
            (who("i", Some(Role::Implement)), false, false, true),
            (who("n", None), false, false, true),
        ] {
            for (what, want) in [(Policy, policy), (Merge, merge), (Resend, merge), (Push, rest), (NoCi, rest)] {
                assert_eq!(allow(&c, what).is_ok(), want, "{c:?} {what:?}");
            }
        }
    }

    #[test]
    fn only_the_human_the_desk_and_its_lead_run_a_task() {
        use Role::*;
        let (t, a, b, d) = tasks("run");
        let (ta, tb) = (t.get(&a).unwrap(), t.get(&b).unwrap());
        // (呼び手, a を進める, b を進める, a の決定を記録する, 立てるタスクの親。断るなら Err)
        let lead = who("claude-llllll", Some(Lead));
        for (c, on_a, on_b, dec, parent) in [
            (Caller::Human, true, true, false, Ok(None)),
            (who("claude-dddddd", Some(Desk)), true, true, true, Ok(None)),
            (lead, true, false, true, Ok(Some(a.clone()))),
            // リードの役を外された元のリード・リードの役を持つだけのもの・実装・レビュー・役の無いもの
            (who("claude-llllll", None), false, false, false, Err(())),
            (who("claude-iiiiii", Some(Lead)), false, false, false, Err(())),
            (who("claude-iiiiii", Some(Implement)), false, false, false, Err(())),
            (who("claude-rrrrrr", Some(Review)), false, false, false, Err(())),
            (who("claude-xxxxxx", None), false, false, false, Err(())),
        ] {
            assert_eq!(act_on_task(&c, ta).is_ok(), on_a, "{c:?}");
            assert_eq!(act_on_task(&c, tb).is_ok(), on_b, "{c:?}");
            assert_eq!(decide(&c, ta).is_ok(), dec, "{c:?}");
            assert_eq!(new_task(&c, &t).map_err(drop), parent, "{c:?}");
        }
        assert!(decider(None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn roles_are_changed_by_the_human_the_desk_and_leads_inside_their_task() {
        use Role::*;
        let all = [None, Some(Desk), Some(Lead), Some(Implement), Some(Review)];
        let me = "claude-mmmmmm";
        for now in all {
            for to in all {
                for in_task in [false, true] {
                    let ok = |c: &Caller, target: &str| set_role(c, target, now, to, in_task).is_ok();
                    let what = format!("{now:?} -> {to:?} in_task={in_task}");
                    assert!(ok(&Caller::Human, me), "{what}");
                    // 窓口は、窓口の役が絡まなければ変えられる
                    let desk = who(me, Some(Desk));
                    assert_eq!(ok(&desk, "claude-tttttt"), now != Some(Desk) && to != Some(Desk), "{what}");
                    let small = |r| matches!(r, None | Some(Implement));
                    let lead = who(me, Some(Lead));
                    assert_eq!(ok(&lead, "claude-tttttt"), in_task && small(now) && small(to), "{what}");
                    for r in [None, Some(Implement), Some(Review)] {
                        assert!(!ok(&who(me, r), "claude-tttttt"), "{what}");
                    }
                    // 自分の役は変えられない
                    assert!(!ok(&desk, me) && !ok(&lead, me), "{what}");
                }
            }
        }
    }

    #[test]
    fn a_lead_of_two_tasks_is_told_apart_by_the_folder() {
        let (mut t, a, b, d) = tasks("two");
        let one = Caller::Session { id: "claude-llllll".into(), role: Some(Role::Lead), dir: Some("/nai".into()) };
        // 1つだけなら、フォルダは見ない
        assert_eq!(one.led_task(&t).unwrap().unwrap().id, a);
        let c = t.mint_id().unwrap();
        t.create(&c, created("c")).unwrap();
        assert!(t.take(&c, "claude-iiiiii").is_err(), "タスクリードでないセッションは、2つ持てない");
        t.take(&c, "claude-llllll").unwrap();
        let at =
            |dir: &str| Caller::Session { id: "claude-llllll".into(), role: Some(Role::Lead), dir: Some(dir.into()) };
        let led_in =
            |t: &Tasks, dir: &str| at(dir).led_task(t).map(|t| t.unwrap().id.clone()).map_err(|e| e.to_string());
        let slot = t.get(&a).unwrap().worktree.clone();
        assert_eq!((led_in(&t, &slot), led_in(&t, "/w/c/crates")), (Ok(a.clone()), Ok(c.clone())));
        // 似た名前のフォルダも、外も、どちらとも決めない
        for dir in ["/w/cc", "/w", "/tmp"] {
            assert!(led_in(&t, dir).unwrap_err().contains("どれのことか決められない"), "{dir}");
        }
        assert!(new_task(&at("/tmp"), &t).is_err());
        assert_eq!(new_task(&at("/w/c"), &t).unwrap(), Some(c.clone()));
        // どちらのタスクの記録にも、手を付けられる
        assert!(at("/tmp").leads(t.get(&a).unwrap()) && at("/tmp").leads(t.get(&c).unwrap()));
        assert!(in_led_task(&t, "claude-llllll", "claude-iiiiii"));
        // 書いた文の相対パスは、もう一方のタスクの worktree にいるときだけ、そのタスクの worktree から見る
        let rec = t.get(&a).unwrap();
        let base = |cwd: &str| rec.path_base(t.all(), "claude-llllll", Some(cwd.into()));
        assert_eq!((base("/w/c/sub"), base("/elsewhere")), (rec.worktree.clone(), "/elsewhere".to_string()));
        assert_eq!(base(&format!("{}/sub", rec.worktree)), format!("{}/sub", rec.worktree));
        // 役を外されたら、どのタスクのリードでもない(迷わない)
        let was = Caller::Session { id: "claude-llllll".into(), role: None, dir: Some("/tmp".into()) };
        assert!(was.led_task(&t).unwrap().is_none());
        // 3つ目は持てない
        let e = t.mint_id().unwrap();
        t.create(&e, created("e")).unwrap();
        assert!(t.take(&e, "claude-llllll").unwrap_err().to_string().contains("もうタスクを 2 つ"));
        // 片方が終わったら、そのフォルダからの頼みを、残ったほうのことにしない
        t.close(&c, "済んだ").unwrap();
        assert!(led_in(&t, "/w/c").unwrap_err().contains("もう終わったタスク"));
        assert_eq!((led_in(&t, "/tmp"), led_in(&t, &slot)), (Ok(a.clone()), Ok(a.clone())));
        // ほかのリードのいるタスクは持てない
        assert!(t.take(&b, "claude-llllll").unwrap_err().to_string().contains("もうタスクリード"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_a_lead_of_one_task_takes_a_ticket_of_its_repo() {
        let (mut t, _, b, d) = tasks("take");
        let lead = |id: &str, role| Caller::Session { id: id.into(), role, dir: None };
        let ticket = |repo: &str| Ticket {
            short: None,
            short_auto: false,
            id: "tk-aaaaaa".into(),
            title: "x".into(),
            body: None,
            change: None,
            repo: repo.into(),
            priority: crate::ticket::Priority::Normal,
            after: Vec::new(),
            by: None,
            screen: false,
            said: None,
            routine: None,
            spare: None,
            place: Default::default(),
            github: None,
            github_id: None,
            cloud: None,
            stay: None,
            returned: false,
            state: State::Todo,
            created_ms: 0,
            moves: Vec::new(),
        };
        let can = |c: &Caller, k: &Ticket, t: &Tasks| take_ticket(c, k, t).map_err(|e| e.to_string());
        let me = lead("claude-llllll", Some(Role::Lead));
        assert_eq!(can(&me, &ticket("/r"), &t), Ok(()));
        assert!(can(&me, &ticket("/other"), &t).unwrap_err().contains("同じリポジトリ"));
        for c in [Caller::Human, lead("claude-dddddd", Some(Role::Desk)), lead("claude-llllll", None)] {
            assert!(can(&c, &ticket("/r"), &t).is_err());
        }
        assert!(can(&lead("claude-zzzzzz", Some(Role::Lead)), &ticket("/r"), &t).is_err());
        let c = t.mint_id().unwrap();
        t.create(&c, created("c")).unwrap();
        t.take(&c, "claude-llllll").unwrap();
        assert!(can(&me, &ticket("/r"), &t).unwrap_err().contains("2 つ持っている"));
        let _ = (b, std::fs::remove_dir_all(&d));
    }

    #[test]
    fn a_lead_reaches_only_sessions_in_its_own_task() {
        let (t, _, _, d) = tasks("reach");
        assert!(in_led_task(&t, "claude-llllll", "claude-iiiiii"));
        assert!(!in_led_task(&t, "claude-oooooo", "claude-iiiiii"));
        assert!(!in_led_task(&t, "claude-iiiiii", "claude-llllll"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn agents_do_not_make_desks_adopt_or_read_others_notices() {
        let me = Some("claude-mmmmmm");
        assert!(start(None, Some(Role::Desk)).is_ok() && start(me, Some(Role::Desk)).is_err());
        assert!(start(me, Some(Role::Implement)).is_ok() && start(me, None).is_ok());
        assert!(start_in_task(Some(Role::Lead)).is_err() && start_in_task(Some(Role::Implement)).is_ok());
        assert!(switch_review(None).is_ok() && switch_review(me).is_err());
        assert!(adopt(None).is_ok() && adopt(me).is_err());
        assert!(peek(None, "claude-xxxxxx").is_ok() && peek(me, "claude-mmmmmm").is_ok());
        assert!(peek(me, "claude-xxxxxx").is_err());
        assert!(notify(None, Kind::Info).is_ok() && notify(None, Kind::Report).is_err());
        assert!(notify(None, Kind::Question).is_err() && notify(me, Kind::Question).is_ok());
    }

    /// `state` のチケット。書いたのは `by`(人なら無し)
    fn ticket(by: Option<&str>, state: State) -> Ticket {
        serde_json::from_value(
            serde_json::json!({"id": "tk-aaaaaa", "title": "題", "repo": "/r", "by": by, "state": state}),
        )
        .unwrap()
    }

    const STATES: [State; 5] = [State::Candidate, State::Todo, State::Assigned, State::Done, State::Cancelled];

    /// 一覧にはメインエージェントに届いた知らせが入る。読んだかは、人にしか分からない
    #[test]
    fn only_the_human_marks_as_read_and_only_the_desk_also_sees() {
        for (c, see, mark) in [
            (Caller::Human, true, true),
            (who("claude-dddddd", Some(Role::Desk)), true, false),
            (who("claude-llllll", Some(Role::Lead)), false, false),
            (who("claude-iiiiii", Some(Role::Implement)), false, false),
            (who("claude-rrrrrr", Some(Role::Review)), false, false),
            (who("claude-xxxxxx", None), false, false),
        ] {
            assert_eq!(see_unread(&c).is_ok(), see, "{c:?}");
            assert_eq!(mark_read(&c).is_ok(), mark, "{c:?}");
        }
    }

    /// クラウドに出しうるほうへ動かせるのは、人と窓口だけ
    #[test]
    fn only_the_human_and_the_desk_let_work_go_to_the_cloud() {
        use crate::cloud::Where;
        for (c, may) in [
            (Caller::Human, true),
            (who("claude-dddddd", Some(Role::Desk)), true),
            (who("claude-llllll", Some(Role::Lead)), false),
            (who("claude-iiiiii", Some(Role::Implement)), false),
            (who("claude-rrrrrr", Some(Role::Review)), false),
            (who("claude-xxxxxx", None), false),
        ] {
            assert!(place_ticket(&c, Where::Mac).is_ok(), "{c:?}");
            assert_eq!(place_ticket(&c, Where::Anywhere).is_ok(), may, "{c:?}");
            assert_eq!(place_ticket(&c, Where::Undecided).is_ok(), may, "{c:?}");
            assert_eq!(cloud_ticket(&c).is_ok(), may, "{c:?}");
        }
    }

    /// 人の言葉を質問の答えとして伝えられるのは、人・窓口・そのタスクのリード・聞いた本人だけ
    #[test]
    fn only_those_the_question_belongs_to_pass_on_its_answer() {
        use Role::*;
        let (t, a, _, d) = tasks("answer");
        let ta = t.get(&a).unwrap();
        // (呼び手, タスク a の質問に答える, タスクの外で聞いた質問に答える)。どちらも、聞いたのは claude-iiiiii
        for (c, in_task, outside) in [
            (Caller::Human, true, true),
            (who("claude-dddddd", Some(Desk)), true, true),
            (who("claude-iiiiii", Some(Implement)), true, true),
            (who("claude-iiiiii", None), true, true),
            (who("claude-llllll", Some(Lead)), true, false),
            // 役を外された元のリード・ほかのタスクのリード・ほかのセッション
            (who("claude-llllll", None), false, false),
            (who("claude-oooooo", Some(Lead)), false, false),
            (who("claude-rrrrrr", Some(Review)), false, false),
            (who("claude-xxxxxx", None), false, false),
        ] {
            assert_eq!(answer_question(&c, "claude-iiiiii", Some(ta)).is_ok(), in_task, "{c:?}");
            assert_eq!(answer_question(&c, "claude-iiiiii", None).is_ok(), outside, "{c:?}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 着手してよいと決めるのは人だけ。窓口は人の言葉を添えたときだけ伝えられ、ほかは、言葉を添えても候補しか書けない
    #[test]
    fn work_is_chosen_only_by_the_word_of_the_human() {
        use Role::*;
        use State::*;
        // (呼び手, 言葉なしで書いたときの状態, 言葉を添えて書いたときの状態, 言葉なしで選ぶ, 言葉を添えて選ぶ, 渡す)
        for (c, plain, said, pick, pick_said, give) in [
            (Caller::Human, Todo, Some(Todo), true, true, true),
            (who("d", Some(Desk)), Candidate, Some(Todo), false, true, true),
            (who("l", Some(Lead)), Candidate, None, false, false, false),
            (who("i", Some(Implement)), Candidate, None, false, false, false),
            (who("r", Some(Review)), Candidate, None, false, false, false),
            (who("n", None), Candidate, None, false, false, false),
        ] {
            assert_eq!(written(&c, None).unwrap(), plain, "{c:?}");
            assert_eq!(written(&c, Some("よい")).ok(), said, "{c:?}");
            assert_eq!(ticket_by_human(&c, None, "選ぶ").is_ok(), pick, "{c:?}");
            assert_eq!(ticket_by_human(&c, Some("よい"), "選ぶ").is_ok(), pick_said, "{c:?}");
            assert_eq!(give_ticket(&c).is_ok(), give, "{c:?}");
        }
    }

    /// 人と窓口のほかがチケットを直せる・取りやめられるのは、自分が書いて、まだ候補のものだけ
    #[test]
    fn others_touch_only_their_own_candidates() {
        use Role::*;
        for state in STATES {
            for by in [Some("claude-mmmmmm"), Some("claude-xxxxxx"), None] {
                let t = ticket(by, state);
                for (role, desk) in [
                    (Some(Desk), true),
                    (Some(Lead), false),
                    (Some(Implement), false),
                    (Some(Review), false),
                    (None, false),
                ] {
                    let me = who("claude-mmmmmm", role);
                    let own = by == Some("claude-mmmmmm") && state == State::Candidate;
                    let what = format!("{role:?} が、{by:?} の書いた {state:?} を");
                    assert_eq!(edit_ticket(&me, &t).is_ok(), desk || own, "{what}");
                    assert_eq!(cancel_ticket(&me, &t, None).is_ok(), own, "{what}");
                    assert_eq!(cancel_ticket(&me, &t, Some("よい")).is_ok(), desk || own, "{what}");
                }
                assert!(edit_ticket(&Caller::Human, &t).is_ok() && cancel_ticket(&Caller::Human, &t, None).is_ok());
            }
        }
    }

    /// 済みにできるのは、人・窓口・担当のタスクのリードだけで、候補は人だけ。PR を根拠にするなら、開いているタスクの
    /// リードもできるが、担当のいるもの・もう終わったものは、誰にもできない
    #[test]
    fn a_ticket_is_finished_by_its_lead_or_by_a_merged_pr() {
        use Role::*;
        let (mut t, a, b, d) = tasks("finish");
        t.close(&b, "済んだ").unwrap();
        let ta = t.get(&a).unwrap();
        // (呼び手, a が担当のものを済みにする, 担当の無いものを済みにする, PR を根拠に済みにする)
        for (c, held, free, by_pr) in [
            (Caller::Human, true, true, true),
            (who("claude-dddddd", Some(Desk)), true, true, true),
            (who("claude-llllll", Some(Lead)), true, false, true),
            // 終わったタスクのリード・役を外された元のリード・リードの役を持つだけのもの・実装・役の無いもの
            (who("claude-oooooo", Some(Lead)), false, false, false),
            (who("claude-llllll", None), false, false, false),
            (who("claude-iiiiii", Some(Lead)), false, false, false),
            (who("claude-iiiiii", Some(Implement)), false, false, false),
            (who("claude-xxxxxx", None), false, false, false),
        ] {
            for state in STATES {
                let k = ticket(None, state);
                let picked = state != State::Candidate || c.human();
                let open = matches!(state, State::Candidate | State::Todo);
                assert_eq!(finish_ticket(&c, &k, Some(ta)).is_ok(), held && picked, "{c:?} {state:?}");
                assert_eq!(finish_ticket(&c, &k, None).is_ok(), free && picked, "{c:?} {state:?}");
                assert_eq!(finish_by_pr(&c, &k, &t).is_ok(), by_pr && open, "{c:?} {state:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 任せる範囲を広げること(表を決める・routine をオンにする・今すぐ流す)は人だけ。止めることは、窓口もできる
    #[test]
    fn only_the_human_widens_what_is_left_to_agents() {
        use Role::*;
        for (c, widen, off) in [
            (Caller::Human, true, true),
            (who("d", Some(Desk)), false, true),
            (who("l", Some(Lead)), false, false),
            (who("i", Some(Implement)), false, false),
            (who("r", Some(Review)), false, false),
            (who("n", None), false, false),
        ] {
            assert_eq!(scope_by_human(&c).is_ok(), widen, "{c:?}");
            assert_eq!(routine_by_human(&c, "x").is_ok(), widen, "{c:?}");
            assert_eq!(routine_off(&c).is_ok(), off, "{c:?}");
        }
    }
}
