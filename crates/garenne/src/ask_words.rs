//! 本体が人に聞くことの文。いきなり読んでも、何の作業が・どうなって・何を決めるのかが分かるようにする。
//!
//! 題と選択肢には、ワークフローと段の名前・commit・コマンドを出さない(定義の `label` は、人に見せる名前なので使う)。
//! 本文は、止まったわけ・確かめられたこと・確かめられなかったことの順にし、コマンドとファイルの名前は、終わりの「くわしく」に
//! まとめる(画面では、開いて読む)。成功していないもの・いつもと違うところは、「くわしく」に入れない(タスクリードの文だけを読んで、知らずに
//! 許さないように)。記録には手を入れず、見せるときに組み立てる。

use crate::flow::{Consent, Flow, FlowStatus, NOT_CLEAN, RunResult, StepRun};
use crate::task::TaskRec;
use crate::verify::{Check, Outcome};
use crate::workflow::{Builtin, Script, Step, StepKind};

/// 題に入れる、作業の題の長さの上限(文字)
const MAX_WORK: usize = 40;

/// 質問の文
pub struct Words {
    pub question: String,
    /// 止まったわけから、確かめられなかったことまで
    pub body: String,
    /// 何が起きたかの1文(リードが文を書いたとき、`body` の代わりに出す)
    pub fact: String,
    /// コマンドとファイルの名前(無ければ空)
    pub detail: String,
    pub retry: String,
    /// このまま進めるときの文
    pub proceed: String,
}

/// 前に止まったわけの長さの上限(文字)
const MAX_STOP: usize = 120;

/// 長い文を、読める切れ目で短くする(言葉の途中で切ると、何のことか分からなくなる)
fn shorten(s: &str) -> String {
    let Some((end, _)) = s.char_indices().nth(MAX_STOP) else { return s.into() };
    let head = &s[..end];
    // 切れ目が前のほうにしか無ければ、わけが残らないので、長さで切る
    match head.rfind(['。', '、']).filter(|i| *i > end / 2) {
        Some(i) => format!("{}…", &head[..i]),
        None => format!("{head}…"),
    }
}

/// 「〈作業の題〉」。長ければ途中で切る
pub fn work(name: &str) -> String {
    match name.chars().count() > MAX_WORK {
        true => format!("「{}…」", name.chars().take(MAX_WORK).collect::<String>()),
        false => format!("「{name}」"),
    }
}

/// 定義 `def` のワークフローの段 `step` の、人に見せる名前(定義を読めなければ、段の名前のまま)
pub fn step_name(def: &str, step: &str) -> String {
    let wf = crate::workflow::parse(def).ok();
    wf.and_then(|w| w.steps.iter().find(|s| s.id == step).map(name)).unwrap_or_else(|| step.into())
}

/// 段の、人に見せる名前
fn name(s: &Step) -> String {
    let own = |d: &str| s.label.clone().unwrap_or_else(|| d.into());
    match &s.kind {
        StepKind::Agent { .. } => own("実装"),
        StepKind::Verify { .. } => own("動作確認"),
        StepKind::Review { .. } => own("レビュー"),
        StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. } => own("自動の検査"),
        StepKind::Script { script: Script::Builtin(Builtin::OpenPr), .. } => "PR を出すところ".into(),
        StepKind::Script { script: Script::Builtin(Builtin::Merge), .. } => "マージ".into(),
        StepKind::Script { script: Script::Builtin(Builtin::Nits), .. } => "小さい指摘の書き込み".into(),
        StepKind::Script { script: Script::Builtin(Builtin::DraftCi), .. } => "ドラフトの PR の CI".into(),
        StepKind::Script { script: Script::Builtin(Builtin::Ready), .. } => "PR のドラフトを外すところ".into(),
        StepKind::Gate { .. } => "マージ前の最後の確認".into(),
        StepKind::Approval { .. } => own("人の承認"),
    }
}

/// やり直すと、だれが何をするか
fn redo(s: Option<&Step>) -> String {
    let what = match s.map(|s| (&s.kind, name(s))) {
        Some((StepKind::Agent { .. }, _)) => "エージェントに作業を続けさせる".into(),
        Some((StepKind::Verify { .. }, _)) => "エージェントに動かして確かめさせる".into(),
        Some((StepKind::Review { .. }, _)) => "エージェントにコードを見直させる".into(),
        Some((StepKind::Script { .. }, n)) => format!("{n}を実行する"),
        Some((_, n)) => format!("{n}をする"),
        None => "試す".into(),
    };
    format!("もう一度、{what}")
}

/// 済んだことにして進めると、何を残したまま、次に何が始まるか。`how` は「〜まま」「〜ずに」、`effect` は使う人に起きること
fn go_on(steps: &[Step], at: &str, how: &str, effect: &str) -> String {
    // PR の下書きを外す・関門などは、読む人には何のことか分からないので飛ばし、次に人に関わることを言う
    let next = steps.iter().skip_while(|s| s.id != at).skip(1).find_map(|s| match &s.kind {
        StepKind::Agent { .. } => Some("次の作業に進む".into()),
        StepKind::Verify { .. } => Some("動かして確かめるところに進む".into()),
        StepKind::Review { .. } => Some("コードの見直しに進む".into()),
        StepKind::Approval { .. } => Some("人の承認を待つところに進む".into()),
        StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. } => {
            Some(format!("{}に進む", name(s)))
        }
        StepKind::Script { script: Script::Builtin(Builtin::Merge), .. } => Some("マージに向けて進める".into()),
        StepKind::Script { .. } | StepKind::Gate { .. } => None,
    });
    let next = next.unwrap_or_else(|| "ここで終わりにする".into());
    match effect.is_empty() {
        true => format!("{how}、{next}"),
        false => format!("{how}、{next}。その結果:{effect}"),
    }
}

/// 記録にある止まったわけを、段の名前を使わない文にする
fn plain(f: &Flow, name: &str, reason: &str) -> String {
    reason
        .replace(&format!("段 {} で、", f.at), "")
        .replace(&format!("段 {} ", f.at), name)
        .replace(" worktree ", "作業フォルダ")
        .replace("worktree", "作業フォルダ")
        .trim()
        .to_string()
}

fn list(head: &str, items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.map(|i| format!("\n- {i}")).collect();
    if items.is_empty() { String::new() } else { format!("\n\n{head}:{}", items.concat()) }
}

/// 証拠の画像の、開ける場所(画像でない・出せないものは無し)
pub type Show<'a> = &'a dyn Fn(&crate::verify::Evidence) -> Option<String>;

/// 確かめたことを、落ちたもの・確かめられなかったものは1件ずつ、通ったものは数で並べる
fn checked(checks: &[Check], show: Show) -> String {
    let one = |c: &Check| {
        let mut s = match (&c.plain, &c.note) {
            (Some(p), _) => format!("してみたこと:{}\n  なるはず:{}\n  実際:{}", p.tried, p.expected, p.actual),
            (None, Some(n)) => format!("{}(わけ:{n})", c.did),
            (None, None) => c.did.clone(),
        };
        for path in c.evidence.iter().filter_map(show) {
            s.push_str(&format!("\n  {path}"));
        }
        s
    };
    let of = |head: &str, o: Outcome| list(head, checks.iter().filter(|c| c.result == o).map(one));
    let bad = of("うまくいかなかったこと", Outcome::Failed) + &of("確かめられなかったこと", Outcome::Unverified);
    match checks.iter().filter(|c| c.result == Outcome::Passed).count() {
        0 => bad,
        n => format!("{bad}\n\nほかの {n} 件は大丈夫でした。"),
    }
}

/// 直さずに進めると、使う人に何が起きるか。書いてなければ `or`
fn effect(checks: &[Check], or: &str) -> String {
    let all = || checks.iter().filter(|c| matches!(c.result, Outcome::Failed | Outcome::Unverified));
    let told = all().filter_map(|c| c.plain.as_ref()).map(|p| p.effect.as_str()).filter(|e| !e.is_empty());
    let told: Vec<&str> = told.take(2).collect();
    // 書いていないものも数に入れる(許すものが、実際より少なく見えないように)
    match all().count() - told.len() {
        _ if told.is_empty() => or.into(),
        0 => told.join("。"),
        n => format!("{}。ほか {n} 件", told.join("。")),
    }
}

/// 渡したのに、確かめた結果が1つも返ってこなかった手順の数(「気付いたこと」だけのものも。`verify::receive` と同じ数え方)
fn unanswered(r: Option<&StepRun>) -> usize {
    let Some(v) = r.and_then(|r| r.verify.as_ref()).filter(|v| !v.moved) else { return 0 };
    (1..=v.procedures.len())
        .filter(|n| !v.checks.iter().any(|c| c.procedure as usize == *n && c.result != Outcome::Noticed))
        .count()
}

/// 動かした回の、手順と証拠のファイルの名前
fn files(r: &StepRun) -> String {
    let Some(v) = &r.verify else { return String::new() };
    let mut s = String::new();
    for c in v.checks.iter().filter(|c| matches!(c.result, Outcome::Failed | Outcome::Unverified)) {
        let steps = (c.procedure as usize).checked_sub(1).and_then(|p| v.procedures.get(p));
        let names: Vec<&str> = c.evidence.iter().map(|e| e.name.as_str()).collect();
        let mut of = Vec::new();
        of.extend(steps.map(|p| format!("手順 {p}")));
        if !names.is_empty() {
            of.push(format!("証拠 {}", names.join("・")));
        }
        if !of.is_empty() {
            s.push_str(&format!("- {}:{}\n", c.did, of.join("、")));
        }
    }
    s
}

/// `r` の全部を見るコマンド
fn look(id: &str, r: &StepRun) -> String {
    let mut s = String::new();
    if r.output.is_some() || r.review.is_some() || r.verify.is_some() {
        s.push_str(&format!("- 全部を見る: `garenne task flow log {} --task {id}`\n", r.n));
    }
    if r.verify.as_ref().is_some_and(|v| v.checks.iter().any(|c| !c.evidence.is_empty())) {
        s.push_str(&format!("- 証拠を書き出す: `garenne task flow evidence {} --to <フォルダ> --task {id}`\n", r.n));
    }
    s
}

/// 何で落ちたかの短い1つ(分からなければ空)
pub fn failed_at(f: &Flow) -> String {
    let Some(r) = f.runs.iter().rev().find(|r| r.step == f.at) else { return String::new() };
    let check = r.verify.iter().flat_map(|v| &v.checks).find(|c| c.result == Outcome::Failed);
    let check = check.map(|c| c.plain.as_ref().map_or(&c.did, |p| &p.actual).clone());
    let review = r.review.as_ref().and_then(|r| r.accepted_important().next().map(|(_, i)| i.summary.clone()));
    let exit = r.exit.filter(|c| *c != 0).map(|c| {
        let steps = crate::workflow::parse(&f.def).map(|w| w.steps).unwrap_or_default();
        let step = steps.iter().find(|s| s.id == f.at).map_or("作業".into(), name);
        format!("{step}が、終了コード {c} で終わった")
    });
    let note = r.note.clone().filter(|n| !n.is_empty());
    let what = check.or(review).or(note).or(exit).unwrap_or_default();
    let what = what.lines().next().unwrap_or_default().trim();
    shorten(what)
}

/// 同じ仕事で前にも止まっていれば、何回目で、前とどう違うか。止まるたびに、同じことを聞かれているように見えるので
pub fn again(t: &TaskRec, ask: &str) -> Option<String> {
    use crate::task::StopEnd;
    let now = t.stops.iter().find(|s| s.ask == ask)?;
    let all: Vec<_> = t.stops.iter().take_while(|s| s.ask != ask).filter(|s| s.ticket == now.ticket).collect();
    let last = all.last()?;
    let one = |s: &&crate::task::Stop| {
        let end = match s.end {
            Some(StopEnd::Fixed) => "直った",
            Some(StopEnd::Waived) => "そのまま進めた",
            Some(StopEnd::Quit) => "やめた",
            None => "まだ直っていなかった",
        };
        if s.what.is_empty() {
            format!("わけの記録が無いもの({end})")
        } else {
            format!("「{}」({end})", s.what)
        }
    };
    // 長くならないように、中身を書くのは新しい2つまで
    let seen: Vec<String> = all.iter().rev().take(2).rev().map(one).collect();
    let now = match (now.what.is_empty(), now.what == last.what) {
        (true, _) => "",
        (_, true) => "今回も、前と同じところです。",
        _ => "今回は、別のところです。",
    };
    Some(format!("この作業で止まったのは{}回目です。前は{}。{now}", all.len() + 1, seen.join("、")))
}

/// ワークフローが止まったとき(人の許しを待つものは `consent`)の文
pub fn stopped(t: &TaskRec, f: &Flow, reason: &str, limit: bool, show: Show) -> Words {
    let steps = crate::workflow::parse(&f.def).map(|w| w.steps).unwrap_or_default();
    let step = steps.iter().find(|s| s.id == f.at);
    let what = step.map_or("作業".into(), name);
    let go_on = |how: &str, effect: &str| go_on(&steps, &f.at, how, effect);
    let said = plain(f, &what, reason);
    // 今聞いているわけになった回(前の回の結果を、今のわけと取り違えないように、聞いた時刻で見分ける)
    let last = f.runs.last().filter(|r| r.step == f.at);
    let run = last.filter(|r| r.result.is_some() && f.asked_ms.is_none_or(|a| r.ended_ms == Some(a)));
    let failed = f.failures.get(&f.at).copied().unwrap_or(1).max(1);
    let why = |r: Option<&StepRun>| {
        let r = r?;
        r.note.clone().filter(|n| !n.is_empty()).or_else(|| r.exit.map(|c| format!("終了コード {c} で終わった")))
    };
    let mut detail = String::new();
    if let Some(r) = run {
        let ran = r.checks.iter().enumerate().map(|(i, c)| format!("- 検査 {}: `{c}`\n", i + 1));
        detail = files(r) + &ran.collect::<String>() + &look(&t.id, r);
    }
    let checks = run.and_then(|r| r.verify.as_ref()).filter(|v| !v.moved).map_or(&[][..], |v| &v.checks);
    let mut listed = String::new();
    let lost = unanswered(run);
    // 返ってきた分だけを見て、全部を確かめたと読まれないようにする
    let checked = |checks: &[Check]| {
        let s = checked(checks, show).trim().to_string();
        match lost {
            0 => s,
            n => format!("結果が返ってこなかった手順が、ほかに {n} つあります(何も分かっていません)。\n\n{s}"),
        }
    };
    let effect = |checks: &[Check], or: &str| match lost {
        0 => effect(checks, or),
        n => [effect(checks, or), format!("結果の無い手順 {n} つも、確かめないまま")]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("。"),
    };
    let (mut body, mut retry, mut proceed) = (said.clone(), redo(step), go_on("止まったわけはそのまま", ""));
    let went = match step.map(|s| &s.kind) {
        _ if reason.starts_with(NOT_CLEAN) => {
            body = reason[NOT_CLEAN.len()..].trim().into();
            retry = "片付いたので、続きから進める".into();
            proceed = go_on(&format!("{what}をしないまま"), "");
            "作業フォルダが片付いていないため、先へ進めません。片付けて続けますか?".into()
        }
        Some(StepKind::Verify { .. }) if limit => {
            listed = checked(checks);
            proceed = go_on("うまくいかなかったことは直さないまま", &effect(checks, ""));
            format!("{what}に{failed}回失敗しました。このまま進めますか?")
        }
        Some(StepKind::Verify { .. }) if run.is_some() => {
            let left = checks.iter().filter(|c| c.result == Outcome::Unverified).count();
            let all = checks.iter().filter(|c| c.result != Outcome::Noticed).count();
            if left > 0 && !checks.iter().any(|c| c.result == Outcome::Failed) {
                listed = checked(checks);
                proceed = go_on("確かめられなかったことはそのまま", &effect(checks, ""));
                match (all, left) {
                    (1, _) => format!("{what}の1件を確かめられませんでした。このまま進めますか?"),
                    (a, l) if a == l => format!("{what}の{all}件を、どれも確かめられませんでした。このまま進めますか?"),
                    _ => format!("{what}の{all}件のうち{left}件を確かめられませんでした。このまま進めますか?"),
                }
            } else {
                proceed = go_on("動かして確かめないまま", "");
                format!("{what}の結果を受け取れませんでした。もう一度しますか?")
            }
        }
        Some(StepKind::Review { .. }) if limit => {
            let left: Vec<_> = last
                .and_then(|r| r.review.as_ref())
                .map(|r| r.accepted_important().map(|(_, i)| i).collect())
                .unwrap_or_default();
            let done = f.rounds.get(&f.at).copied().unwrap_or(1).max(1);
            if left.is_empty() {
                body = format!("{what}を、決めた回数({done}回)までした。そのあとに変えたところは、まだ見ていない");
                proceed = go_on("そのあとに変えたところは見ないまま", "");
                format!("{what}を{done}回したあとに、また変更がありました。見ないまま進めますか?")
            } else {
                body = format!("{what}を{done}回しても、直すべき指摘が残った");
                body.push_str(&list("残った指摘", left.iter().map(|i| format!("{}(場面:{})", i.summary, i.scenario))));
                let at = |i: &&crate::review::Finding| {
                    format!("- {}{}:{}\n", i.file, i.line.map(|l| format!(":{l}")).unwrap_or_default(), i.summary)
                };
                detail = left.iter().map(at).collect::<String>() + &last.map(|r| look(&t.id, r)).unwrap_or_default();
                proceed = go_on("残った指摘は直さないまま", "");
                format!("{what}を{done}回しても、直すべき指摘が{}件残りました。このまま進めますか?", left.len())
            }
        }
        Some(StepKind::Review { .. }) if run.is_some() => {
            format!("{what}の結果を受け取れませんでした。もう一度しますか?")
        }
        Some(StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. }) if limit => {
            body = why(run).map_or(format!("{what}に失敗した"), |w| format!("{what}に失敗した({w})"));
            proceed = go_on(&format!("{what}に失敗したまま"), "");
            format!("{what}に{failed}回失敗しました。このまま進めますか?")
        }
        Some(StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. }) if run.is_some() => {
            match run.and_then(|r| r.result) {
                Some(RunResult::Failed) => format!("{what}を始められませんでした。もう一度しますか?"),
                _ => format!("{what}の結果を使えませんでした。もう一度しますか?"),
            }
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::OpenPr), .. }) if run.is_some() => {
            retry = "もう一度、PR を出す".into();
            "PR を出せませんでした。もう一度出しますか?".into()
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::Nits), .. }) if run.is_some() => {
            retry = "もう一度、書く".into();
            "残した小さい指摘を issue に書けませんでした。もう一度書きますか?".into()
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::Merge), .. }) if limit => {
            body = why(run).unwrap_or(body);
            retry = "もう一度、マージしてよい状態かを確かめる".into();
            proceed = go_on("マージしないまま", "");
            format!("マージする直前の確認に{failed}回失敗しました。もう一度確かめますか?")
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::Merge), .. }) if run.is_some() => {
            retry = "もう一度、マージしてよい状態かを確かめる".into();
            "マージしてよいかを確かめられませんでした。もう一度確かめますか?".into()
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::DraftCi | Builtin::Ready), .. }) if limit => {
            // 落ちた検査の名前は、記録にだけある
            body = why(run).unwrap_or(body);
            retry = "もう一度、GitHub の CI の結果を確かめる".into();
            proceed = go_on("GitHub の CI に失敗したまま", "");
            format!("GitHub の CI に{failed}回失敗しました。このまま進めますか?")
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::DraftCi), .. }) if run.is_some() => {
            retry = "もう一度、GitHub の CI の結果を確かめる".into();
            proceed = go_on("GitHub の CI が成功したかを確かめないまま", "");
            "GitHub の CI が成功したかを確かめられませんでした。もう一度確かめますか?".into()
        }
        Some(StepKind::Script { script: Script::Builtin(Builtin::Ready), .. }) if run.is_some() => {
            retry = "もう一度、PR のドラフトを外す".into();
            "PR のドラフトを外せませんでした。もう一度外しますか?".into()
        }
        Some(StepKind::Gate { .. }) if run.is_some() => {
            body = why(run).unwrap_or(body);
            retry = "もう一度、マージしてよい状態かを確かめる".into();
            "マージ前の最後の確認に失敗しました。もう一度確かめますか?".into()
        }
        kind => {
            // まだ動かしていなくても、進めれば済んだことになる
            if matches!(kind, Some(StepKind::Verify { .. })) {
                proceed = go_on("動かして確かめないまま", "");
            }
            "作業が途中で止まり、先へ進めません。もう一度試しますか?".to_string()
        }
    };
    // 「〜でした。このまま進めますか?」の、起きたことのほう
    let fact = went.trim_end_matches(|c| c != '。').to_string();
    Words {
        question: format!("{}の変更で、{went}", work(&t.work_name(f))),
        fact,
        // 何が落ちたかを1件ずつ出すなら、わけはそれで分かる
        body: match listed.is_empty() {
            true => format!("止まったわけ:{body}"),
            false => listed,
        },
        detail,
        retry,
        proceed,
    }
}

/// 人に許してもらうことの文
pub struct Allowing {
    pub question: String,
    /// 許すときの選択肢
    pub allow: &'static str,
    /// 許す前に見ること(リードが文を書いても、いつも出す)
    pub body: String,
    /// 通ったものなど、開いて読むもの
    pub detail: String,
}

/// 前に答えたことの見出し。いま決めることではないので、「くわしく」に入れる
pub const TOLD: &str = "この仕事で、前に答えたこと";

pub fn consent(t: &TaskRec, f: &Flow, c: Consent, reason: &str) -> Allowing {
    let w = work(&t.work_name(f));
    let on = match &f.status {
        FlowStatus::Asking { on: Some(on), .. } => on.as_str(),
        _ => "",
    };
    let said = reason.replace("関門を通った: ", "PR: ").replace("方針が人の承認を求めるファイル", "承認が要るファイル");
    let mut detail = String::new();
    let mut passed = |s: String| {
        let (ok, open) = sorted(f);
        let (s, told) = match s.split_once(&format!("\n\n{TOLD}:")) {
            Some((s, told)) => (s.to_string(), format!("{TOLD}:{told}")),
            None => (s, String::new()),
        };
        // 1行目が PR の場所だけなら、そこは開いて読む
        let (pr, s) = match s.split_once('\n').unwrap_or((&s, "")) {
            (pr, rest) if pr.starts_with("PR: ") => (pr.to_string(), rest.trim_start().to_string()),
            _ => (String::new(), s.clone()),
        };
        detail = joined([ok, pr, told]);
        match joined([open, s]) {
            s if s.is_empty() => "成功していないもの・いつもと違うところは、記録にはありません。".into(),
            s => s,
        }
    };
    let (question, allow, body) = match c {
        Consent::Push => (
            format!("{w}の変更を、ほかの人のリポジトリ({on})に送って、PR を出してよいですか?"),
            "PR を出す(このリポジトリだけ)",
            said,
        ),
        Consent::NoCi => {
            (format!("{w}の変更で、PR の自動テスト(CI)が動いていません。CI なしで進めますか?"), "CI なしで進める", said)
        }
        Consent::Merge => (format!("{w}の変更を、マージしてよいですか?"), "マージする", passed(said)),
        Consent::Resend => (
            format!("{w}の変更のマージを頼みましたが、マージされたかを確かめられません。もう一度頼みますか?"),
            "もう一度、マージを頼む(GitHub で、まだマージされていないのを見てから)",
            said,
        ),
        Consent::Policy if f.before_merge() => (
            format!("{w}の変更は、人の承認が要るファイルを変えています。承認して、マージしますか?"),
            "承認して、マージする",
            passed(said),
        ),
        Consent::Policy => {
            (format!("{w}の変更は、人の承認が要るファイルを変えています。承認しますか?"), "承認する", passed(said))
        }
    };
    Allowing { question, allow, body, detail }
}

/// 空でないものを、行を空けてつなぐ
pub fn joined<const N: usize>(parts: [String; N]) -> String {
    parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

/// 人が飛ばすと決めた段で、何を確かめていないか(分からなければ、段の名前)
fn waived(f: &Flow, s: &Step, head: &str) -> Vec<String> {
    let run = f.runs.iter().rev().find(|r| r.step == s.id && r.head == head && r.verify.is_some());
    // 確かめているあいだに中身が変わった回の結果は、使わない(段を丸ごと省いたことになる)
    let run = run.filter(|r| r.verify.as_ref().is_some_and(|v| !v.moved));
    let bad = run.and_then(|r| r.verify.as_ref()).into_iter().flat_map(|v| &v.checks);
    let bad = bad.filter_map(|c| {
        let what = c.plain.as_ref().map_or(&c.did, |p| &p.tried);
        match c.result {
            Outcome::Failed => Some(format!("{what}:うまくいかないまま(人が、進めると決めた)")),
            Outcome::Unverified => Some(format!("{what}:確かめていない(人が、飛ばすと決めた)")),
            _ => None,
        }
    });
    let mut bad: Vec<String> = bad.collect();
    let lost = unanswered(run);
    if lost > 0 {
        bad.push(format!("{}の手順 {lost} つ:結果が返ってこなかった(人が、このまま進めると決めた)", name(s)));
    }
    if bad.is_empty() { vec![format!("{}(人が、このまま進めると決めた)", name(s))] } else { bad }
}

/// いちばん新しく見たレビューが、いまの中身 `now` を見て、通っているか
fn saw_now(f: &Flow, s: &Step, now: &str) -> bool {
    let last = f.runs.iter().rev().find(|r| r.step == s.id && r.review.is_some());
    last.is_some_and(|r| r.head == now && r.result == Some(RunResult::Passed))
}

/// いちばん新しく見たレビューが、いまの中身 `now` に、直すと決めた重い指摘を残しているか
fn left_now(f: &Flow, s: &Step, now: &str) -> bool {
    let last = f.runs.iter().rev().find(|r| r.step == s.id && r.review.is_some());
    last.filter(|r| r.head == now)
        .and_then(|r| r.review.as_ref())
        .is_some_and(|v| v.accepted_important().next().is_some())
}

/// 前の中身だけを見たレビュー。何回見て、出たものをどうしたかを、記録から数える
fn seen_before(f: &Flow, s: &Step) -> Option<String> {
    let runs: Vec<_> = f.runs.iter().filter(|r| r.step == s.id).filter_map(|r| r.review.as_ref()).collect();
    if runs.is_empty() {
        return None;
    }
    let accepted: usize = runs.iter().map(|r| r.accepted_important().count()).sum();
    // 直ったかどうかは、このレビューでは見直していないので、言い切らない
    let what = match accepted {
        0 => "直すと決めた重い指摘は無かった".into(),
        n => format!("重い指摘 {n} 件を直すと決めた"),
    };
    Some(format!(
        "{}:前の中身を {} 回見て、{what}。そのあとに変えたところ(直したところも)は、見ていない",
        name(s),
        runs.len()
    ))
}

/// マージの前に、通ったものと、通っていないのに進めたもの(前の中身だけを見たものも)
fn sorted(f: &Flow) -> (String, String) {
    let steps = crate::workflow::parse(&f.def).map(|w| w.steps).unwrap_or_default();
    let (mut ok, mut not, mut before) = (Vec::new(), Vec::new(), Vec::new());
    let now = f.runs.last().map_or("", |r| r.head.as_str());
    // 方針の承認は、関門がほかの条件(CI も)を全部見たあとに聞く
    let policy = matches!(&f.status, FlowStatus::Asking { consent: Some(Consent::Policy), .. });
    let on_ci = steps.iter().any(|s| {
        let last = f.runs.iter().rev().find(|r| r.step == s.id && r.result.is_some());
        matches!(s.kind, StepKind::Gate { .. })
            && (last.is_some_and(|r| r.head == now && r.result == Some(RunResult::Passed)) || (policy && s.id == f.at))
    });
    for s in &steps {
        let Some(r) = f.runs.iter().rev().find(|r| r.step == s.id && r.result.is_some()) else { continue };
        let result = r.result.unwrap_or(RunResult::Void);
        let seen = result == RunResult::Passed || (policy && s.id == f.at);
        match &s.kind {
            StepKind::Gate { require, .. } if seen && r.head == now && require.iter().any(|q| q == "ci") => {
                match f.consents.iter().any(|(c, on)| *c == Consent::NoCi && *on == r.head) {
                    true => not.push("CI(付いていないまま進めた)".into()),
                    false => ok.push("CI".into()),
                }
            }
            StepKind::Verify { .. }
            | StepKind::Review { .. }
            | StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. } => match result {
                // 決めた回数を見たあとに省いたが、いまの中身を見て通っている(CI だけを流し直した、など)
                RunResult::Skipped if saw_now(f, s, now) => ok.push(name(s)),
                RunResult::Skipped if left_now(f, s, now) => {
                    not.push(format!("{}(いまの中身に、直すと決めた重い指摘が残っている)", name(s)));
                }
                // 決めた回数を見たあとなので、直したところは見せていない。落ちたのではない
                RunResult::Skipped if matches!(s.kind, StepKind::Review { .. }) && seen_before(f, s).is_some() => {
                    before.extend(seen_before(f, s));
                }
                // 関門まで通っていれば、GitHub で通ったのを見ている
                RunResult::Skipped if r.head == now && !r.on_ci.is_empty() => match on_ci {
                    true => ok.push(format!("{}(GitHub で見た)", name(s))),
                    false => not.push(format!("{}(GitHub で見る。まだ結果を見ていない)", name(s))),
                },
                _ if r.head != now => not.push(format!("{}(そのあとに変えたところは、見ていない)", name(s))),
                // 手元の分だけが通っている
                RunResult::Passed if !r.on_ci.is_empty() => match on_ci {
                    true => ok.push(format!("{}(GitHub でも見た)", name(s))),
                    false => {
                        ok.push(format!("{}(この Mac の分)", name(s)));
                        not.push(format!("{}(GitHub で見る分。まだ結果を見ていない)", name(s)));
                    }
                },
                RunResult::Passed => ok.push(name(s)),
                RunResult::Waived => not.extend(waived(f, s, &r.head)),
                RunResult::Skipped => {
                    not.push(format!("{}({})", name(s), r.note.as_deref().unwrap_or("実行せずに進めた")))
                }
                _ => {}
            },
            _ => {}
        }
    }
    let ok = if ok.is_empty() { String::new() } else { format!("成功したもの:{}", ok.join("・")) };
    let not = list("成功していないもの", not.into_iter());
    let before = list("前の中身だけを見たもの", before.into_iter());
    (ok, format!("{not}{before}").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2つ目の案を選ぶと起きること
    fn effect(a: &crate::ask::Ask) -> &str {
        a.choices[1].effect.as_deref().unwrap()
    }

    fn passed(f: &Flow) -> String {
        joined(sorted(f).into())
    }

    #[test]
    fn a_long_title_is_cut() {
        assert_eq!(work("短い"), "「短い」");
        assert_eq!(work(&"あ".repeat(41)), format!("「{}…」", "あ".repeat(40)));
    }

    /// GitHub で見る検査は、手元の分が通っていても、関門を通るまで「見た」と言わない
    #[test]
    fn what_github_checks_is_told_apart() {
        let def = "description = \"x\"\n\
            [[step]]\nid = \"checks\"\nlabel = \"テスト\"\nkind = \"script\"\nbuiltin = \"checks\"\n\
            [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"checks\"]\n";
        let words = |checks: &str, gate: &str| {
            let run = |n: u32, step: &str, result: &str| {
                let on_ci: &[&str] = if step == "checks" { &["test"] } else { &[] };
                serde_json::json!({"n": n, "step": step, "head": "h", "started_ms": 0, "ended_ms": 1,
                    "result": result, "on_ci": on_ci})
            };
            let f = serde_json::json!({"name": "x", "def": def, "at": "gate", "status": {"state": "ready"},
                "runs": [run(1, "checks", checks), run(2, "gate", gate)]});
            passed(&serde_json::from_value(f).unwrap())
        };
        assert!(words("skipped", "passed").contains("(GitHub で見た)"));
        assert!(words("passed", "passed").contains("(GitHub でも見た)"));
        for checks in ["skipped", "passed"] {
            let w = words(checks, "void");
            assert!(w.contains("まだ結果を見ていない") && !w.contains("見た)"), "{w}");
        }
    }

    #[test]
    fn steps_are_called_by_what_they_do() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/workflows/change.toml")).unwrap();
        let steps = crate::workflow::parse(&text).unwrap().steps;
        for s in &steps {
            let n = name(s);
            assert!(!n.is_ascii() && !n.contains("関門") && !n.contains(&s.id), "{n}");
        }
    }

    /// 段 `at` で止まった質問。`status` は聞いていることへの足し、`runs` は動かした段(終わりのものが、今のわけになった)
    fn asked(at: &str, status: serde_json::Value, runs: serde_json::Value) -> crate::ask::Ask {
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/workflows/change.toml")).unwrap();
        let mut st = serde_json::json!({"state": "asking", "limit": false, "told": true, "reason": "わけ"});
        st.as_object_mut().unwrap().extend(status.as_object().unwrap().clone());
        let mut runs = runs;
        for (i, r) in runs.as_array_mut().unwrap().iter_mut().enumerate() {
            let r = r.as_object_mut().unwrap();
            r.insert("n".into(), (i + 1).into());
            r.insert("head".into(), "c0ffee".into());
            r.insert("started_ms".into(), 1.into());
            r.entry("ended_ms").or_insert(9.into());
        }
        let t: TaskRec = serde_json::from_value(serde_json::json!({
            "id": "t-1", "title": "タスクの題", "repo": "/r", "base": "main", "start": "origin/main", "branch": "b",
            "worktree": "/w", "sessions": [], "created_ms": 0, "prs": [], "decisions": [], "closed": false,
            "flow": {"name": "change", "def": def, "work": "看板の本番", "ticket": "tk-1", "at": at, "status": st,
                "failures": {at: 3}, "rounds": {at: 3}, "asked": 1, "asked_ms": 9, "runs": runs}
        }))
        .unwrap();
        t.asks_with(&|e| e.name.ends_with(".png").then(|| format!("/data/{}", e.name))).remove(0)
    }

    /// GitHub の CI に上限まで落ちたら、落ちた検査の名前まで出す
    #[test]
    fn a_failed_draft_ci_is_named() {
        let runs =
            serde_json::json!([{"step": "draft-ci", "result": "failed", "note": "CI が落ちた: nix(x86_64-linux)"}]);
        let ask = asked("draft-ci", serde_json::json!({"limit": true}), runs);
        let body = ask.background.unwrap_or_default();
        assert!(body.contains("nix(x86_64-linux)"), "{body}");
    }

    /// どの場面でも、題と選択肢だけで何を決めるのかが分かる(`--nocapture` で全部の文を見られる)
    #[test]
    fn every_question_says_what_happened_and_what_to_decide() {
        use serde_json::json;
        let check = |did: &str, result: &str, note: &str| {
            // 前の版の記録(人向けの文が無い)
            json!({"procedure": 1, "did": did, "result": result, "note": note,
                "evidence": [{"name": "01.txt", "blob": "b", "size": 1}]})
        };
        let verify = |checks: Vec<serde_json::Value>| json!({"agent": "claude", "tier": "standard", "procedures": ["docs/verify/app.md"], "checks": checks});
        let open = check("看板を開いて閉じる", "passed", "");
        let detail = check("札を押して詳細を出す", "passed", "");
        let mut look = check("tests の board.png を見た", "unverified", "screencapture が落ちた");
        look["plain"] = json!({"tried": "カードを引っ張っているときの見た目を見ようとした", "expected": "影が付いて浮いて見えるはず",
            "actual": "画面の写真を撮る許可が無く、撮れなかった", "effect": "見た目が崩れているかもしれないまま出る"});
        let mut bad = check("KanbanDragTest を流した", "failed", "moveTicket が呼ばれない");
        bad["plain"] = json!({"tried": "カードを1つ下へ引っ張って離した", "expected": "1つ下に入るはず",
            "actual": "元の場所に戻ってしまった", "effect": "並べ替えはできないまま出る"});
        bad["evidence"] = json!([{"name": "after.png", "blob": "b", "size": 1}]);
        let mixed = verify(vec![open.clone(), detail, look.clone()]);
        let review = json!({"agent": "claude", "tier": "heavy",
            "findings": [{"severity": "important", "file": "a.rs", "line": 3, "summary": "空の一覧で落ちる", "scenario": "札が1枚も無いとき"}],
            "judgements": [{"finding": 1, "accept": true}]});
        let passed = json!([{"step": "checks", "result": "passed"}, {"step": "verify", "result": "void", "verify": verify(vec![look.clone()])}, {"step": "verify", "result": "waived"},
            {"step": "review", "result": "passed"}, {"step": "gate", "result": "passed"}, {"step": "merge", "result": "void"}]);
        let ask = |c: &str, on: &str, reason: &str| json!({"consent": c, "on": on, "reason": reason});
        let limit = json!({"limit": true});
        let none = json!({});
        let dirty = json!({"reason": format!("{NOT_CLEAN}コミットしていない変更がある:\n?? a.txt\n")});
        let merged = "https://github.com/me/proj/pull/7 のマージを頼んだが、マージされたのを確かめられない。";
        let url = "関門を通った: https://github.com/me/proj/pull/7";
        let policy = "方針が人の承認を求めるファイル:\n- docs/SECURITY.md";
        let one = |step: &str, result: &str| json!([{"step": step, "result": result, "note": "わけの詳しい文"}]);
        let scenes = [
            (
                "動作確認で、確かめられないものがあった",
                "verify",
                none.clone(),
                json!([{"step": "verify", "result": "void", "verify": mixed}]),
                "3件のうち1件を確かめられませんでした",
            ),
            (
                "動作確認の1件だけを、確かめられなかった",
                "verify",
                none.clone(),
                json!([{"step": "verify", "result": "void", "verify": verify(vec![look])}]),
                "1件を確かめられませんでした",
            ),
            (
                "動作確認の結果を受け取れなかった",
                "verify",
                json!({"reason": "段 verify の答えを使えない: 時間切れ"}),
                one("verify", "void"),
                "結果を受け取れませんでした",
            ),
            (
                "動作確認に上限まで落ちた",
                "verify",
                limit.clone(),
                json!([{"step": "verify", "result": "failed", "verify": verify(vec![open, bad])}]),
                "動作確認に3回失敗しました",
            ),
            (
                "テストに上限まで落ちた",
                "checks",
                limit.clone(),
                json!([{"step": "checks", "result": "failed", "exit": 1, "output": "b", "checks": ["cargo fmt", "cargo build"], "note": "2つの検査のうち、2つ目が落ちた(終了コード 1)"}]),
                "テストに3回失敗しました",
            ),
            (
                "GitHub の CI に上限まで落ちた",
                "draft-ci",
                limit.clone(),
                one("draft-ci", "failed"),
                "GitHub の CI に3回失敗しました",
            ),
            (
                "GitHub の CI の結果を確かめられなかった",
                "draft-ci",
                json!({"reason": "段 draft-ci を通れない: 検査が、PR に無い"}),
                one("draft-ci", "void"),
                "成功したかを確かめられませんでした",
            ),
            (
                "PR のドラフトを外せなかった",
                "ready",
                json!({"reason": "段 ready で、PR の下書きを外せなかった: 許可が無い"}),
                one("ready", "void"),
                "ドラフトを外せませんでした",
            ),
            (
                "テストを始められなかった",
                "checks",
                json!({"reason": "段 checks のコマンドを流せない: nix が無い"}),
                one("checks", "failed"),
                "テストを始められませんでした",
            ),
            (
                "テストの途中で中身が変わった",
                "checks",
                json!({"reason": "段 checks のコマンドは通ったが、流しているあいだに worktree が変わった"}),
                one("checks", "void"),
                "テストの結果を使えませんでした",
            ),
            (
                "レビューを上限まで流しても、指摘が残った",
                "review",
                limit.clone(),
                json!([{"step": "review", "result": "failed", "ended_ms": 5, "review": review}]),
                "直すべき指摘が1件残りました",
            ),
            (
                "レビューを上限まで流したあとに、また変えた",
                "review",
                limit,
                json!([{"step": "implement", "result": "passed", "ended_ms": 5}]),
                "見ないまま進めますか",
            ),
            (
                "レビューの結果を受け取れなかった",
                "review",
                json!({"reason": "段 review の答えを使えない: 時間切れ"}),
                one("review", "void"),
                "結果を受け取れませんでした",
            ),
            (
                "作業フォルダが片付いていない(前の回の結果が残っている)",
                "verify",
                dirty,
                json!([{"step": "verify", "result": "void", "ended_ms": 5}]),
                "片付いていない",
            ),
            (
                "PR を出せなかった",
                "open-pr",
                json!({"reason": "段 open-pr で、PR を出せなかった: 出す予定の PR が無い"}),
                one("open-pr", "void"),
                "PR を出せませんでした",
            ),
            ("マージ前の最後の確認で止まった", "gate", none.clone(), one("gate", "void"), "最後の確認に失敗しました"),
            ("マージの前(人が決める)", "merge", ask("merge", "c0ffee", url), passed.clone(), "マージしてよいですか"),
            (
                "マージされたかを確かめられない",
                "merge",
                ask("resend", "5", merged),
                passed.clone(),
                "もう一度頼みますか",
            ),
            ("人の承認が要る", "gate", ask("policy", "c0ffee", policy), passed, "承認して、マージしますか"),
            (
                "CI が付いていない",
                "gate",
                ask("no_ci", "c0ffee", "PR に CI が付いていない"),
                one("gate", "void"),
                "CI なしで進めますか",
            ),
            (
                "ほかの人のリポジトリに出す",
                "open-pr",
                ask("push", "you/proj", "you/proj の持ち主は、gh のログイン(me)と違う"),
                one("open-pr", "void"),
                "you/proj",
            ),
            (
                "マージしてよいかを確かめられない",
                "merge",
                json!({"reason": "段 merge で、マージしてよいかを確かめられない: x"}),
                one("merge", "void"),
                "確かめられませんでした",
            ),
            (
                "小さい指摘を書けない",
                "nits",
                json!({"reason": "段 nits で、小さい指摘を issue に書けない: x"}),
                one("nits", "void"),
                "書けませんでした",
            ),
            ("そのほか", "implement", none, json!([]), "先へ進めません"),
        ];
        for (scene, at, status, runs, want) in scenes {
            let a = asked(at, status, runs);
            let labels: Vec<&str> = a.choices.iter().map(|c| c.label.as_str()).collect();
            let body = a.background.clone().unwrap();
            println!("## {scene}\n題:{}\n選択肢:{}\n本文:\n{body}\n", a.question, labels.join(" / "));
            assert!(a.question.contains(want) && a.question.starts_with("「看板の本番」"), "{scene}: {}", a.question);
            if scene == "動作確認に上限まで落ちた" {
                let want = "- してみたこと:カードを1つ下へ引っ張って離した\n  なるはず:1つ下に入るはず\n  実際:元の場所に戻ってしまった\n  /data/after.png";
                assert!(body.contains(want) && body.contains("ほかの 1 件は大丈夫"), "{body}");
                assert_eq!(
                    a.choices[1].effect.as_deref(),
                    Some(
                        "うまくいかなかったことは直さないまま、マージに向けて進める。その結果:並べ替えはできないまま出る"
                    )
                );
            }
            if scene.starts_with("マージの前") {
                // 開かなくても見えるところに出す
                assert!(
                    a.brief.unwrap().contains("- カードを引っ張っているときの見た目を見ようとした:確かめていない"),
                    "{body}"
                );
            }
            let seen = format!("{}{}", a.question, labels.concat());
            let (main, _) = body.split_once("くわしく:").unwrap_or((&body, ""));
            for word in ["change", "段", "verify", "checks", "gate", "review", "関門", "commit", "worktree", "garenne "]
            {
                assert!(!seen.contains(word) && !main.contains(word), "{scene}: 「{word}」が出ている\n{seen}\n{main}");
            }
        }
    }

    /// 結果の返ってこなかった手順・何が起きるか書いていないもの・前の commit の結果を、無かったことにしない
    #[test]
    fn what_is_missing_is_told() {
        use serde_json::json;
        let check = |p: u32, result: &str, effect: Option<&str>| {
            let plain = effect.map(|e| json!({"tried": "a", "expected": "b", "actual": "c", "effect": e}));
            json!({"procedure": p, "did": "d", "result": result, "plain": plain})
        };
        let verify = |checks: Vec<serde_json::Value>| {
            json!([{"step": "verify", "result": "void", "note": "手順 2 が無い", "verify":
            {"agent": "claude", "tier": "light", "procedures": ["a.md", "b.md"], "checks": checks}}])
        };
        let a = asked("verify", json!({}), verify(vec![check(1, "passed", None), check(1, "unverified", None)]));
        assert!(a.background.as_ref().unwrap().contains("返ってこなかった手順が、ほかに 1 つ"));
        assert!(effect(&a).contains("結果の無い手順 1 つも、確かめないまま"), "{}", effect(&a));
        let a = asked("verify", json!({}), verify(vec![check(1, "unverified", None), check(2, "noticed", None)]));
        assert!(a.background.as_ref().unwrap().contains("返ってこなかった手順が、ほかに 1 つ"));
        let a = asked("verify", json!({}), json!([]));
        assert!(effect(&a).starts_with("動かして確かめないまま、マージに向けて"), "{}", effect(&a));
        // マージの前にも、分からないままの手順を出す
        let mut runs = verify(vec![check(1, "unverified", None)]).as_array().unwrap().clone();
        runs.push(json!({"step": "verify", "result": "waived"}));
        runs.push(json!({"step": "merge", "result": "void"}));
        let a = asked("merge", json!({"consent": "merge", "on": "c0ffee"}), runs.into());
        assert!(a.background.as_ref().unwrap().contains("手順 1 つ:結果が返ってこなかった"));
        let mut runs = verify(vec![check(1, "passed", None), check(2, "unverified", None)]).as_array().unwrap().clone();
        runs[0]["verify"]["moved"] = true.into();
        runs.push(json!({"step": "verify", "result": "waived"}));
        runs.push(json!({"step": "merge", "result": "void"}));
        let a = asked("merge", json!({"consent": "merge", "on": "c0ffee"}), runs.into());
        assert!(a.background.as_ref().unwrap().contains("動作確認(人が、このまま進めると決めた)"));
        let some = vec![check(1, "failed", Some("x が出ない")), check(2, "failed", None), check(2, "unverified", None)];
        let a = asked("verify", json!({"limit": true}), verify(some));
        assert_eq!(
            effect(&a),
            "うまくいかなかったことは直さないまま、マージに向けて進める。その結果:x が出ない。ほか 2 件"
        );

        let limit = json!([{"step": "merge", "result": "failed", "note": "main とぶつかっている"}]);
        let a = asked("merge", json!({"limit": true}), limit);
        assert!(
            a.background.as_ref().unwrap().contains("main とぶつかっている") && a.question.contains("3回失敗しました")
        );

        // 承認がマージの許しを兼ねるときも、CI が無いまま進めたことを出す
        let mut f = crate::flow::Flow::clone(
            &serde_json::from_value(json!({"name": "change", "at": "gate", "base": 0,
            "def": std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/workflows/change.toml")).unwrap(),
            "status": {"state": "asking", "limit": false, "told": true, "reason": "x", "consent": "policy", "on": "new"},
            "consents": [["no_ci", "new"]], "asked": 1,
            "runs": [{"n": 1, "step": "checks", "head": "old", "started_ms": 1, "ended_ms": 1, "result": "passed"},
                {"n": 2, "step": "gate", "head": "new", "started_ms": 1, "ended_ms": 1, "result": "void"}]}))
            .unwrap(),
        );
        let got = passed(&f);
        assert!(
            got.contains("CI(付いていないまま進めた)") && got.contains("そのあとに変えたところは、見ていない"),
            "{got}"
        );
        assert!(!got.contains("成功したもの"), "{got}");
        f.consents.clear();
        assert!(passed(&f).starts_with("成功したもの:CI"));
    }

    #[test]
    fn a_long_reason_is_cut_where_it_can_be_read() {
        assert_eq!(shorten("短い。"), "短い。");
        let long = format!("人が答えたあと、{}", "あ".repeat(130));
        assert_eq!(shorten(&long).chars().count(), MAX_STOP + 1);
        let long = format!("{}、{}", "い".repeat(80), "あ".repeat(130));
        assert_eq!(shorten(&long), format!("{}…", "い".repeat(80)));
        assert_eq!(shorten(&"あ".repeat(121)), format!("{}…", "あ".repeat(120)));
    }

    /// 決めた回数を見たあとのレビューを、落ちたように見せない
    #[test]
    fn what_was_not_seen_again_is_told() {
        use serde_json::json;
        let def = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/workflows/change.toml")).unwrap();
        let run = |n: u32, step: &str, head: &str, result: &str, more: serde_json::Value| {
            let mut r = json!({"n": n, "step": step, "head": head, "started_ms": 1, "ended_ms": 1, "result": result});
            r.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            r
        };
        let review = json!({"review": {"agent": "codex", "tier": "heavy", "judgements": [{"finding": 1, "accept": true}],
            "findings": [{"severity": "important", "file": "a.rs", "summary": "x", "scenario": "y"}]}});
        let verify = json!({"verify": {"agent": "claude", "tier": "light", "procedures": ["a.md"], "checks": [
            {"procedure": 1, "did": "a", "result": "passed"},
            {"procedure": 1, "did": "b", "result": "noticed", "plain":
                {"tried": "画面で表を変えようとした", "expected": "e", "actual": "まだ入り口が無い", "effect": "f"}}]}});
        let f: Flow =
            serde_json::from_value(json!({"name": "change", "at": "merge", "base": 0, "def": def, "asked": 1,
            "status": {"state": "asking", "limit": false, "told": true, "reason": "x", "consent": "merge", "on": "new"},
            "runs": [run(1, "second-eye", "old", "failed", review), run(2, "verify", "new", "passed", verify),
                run(3, "second-eye", "new", "skipped", json!({})), run(4, "merge", "new", "void", json!({}))]}))
            .unwrap();
        let got = passed(&f);
        assert!(
            got.contains("前の中身を 1 回見て、重い指摘 1 件を直すと決めた") && !got.contains("成功していないもの"),
            "{got}"
        );
        let mut left = f.clone();
        left.runs[0].head = "new".into();
        let got = passed(&left);
        assert!(got.contains("直すと決めた重い指摘が残っている") && !got.contains("前の中身だけ"), "{got}");
        let mut same = f.clone();
        same.runs[0].review.as_mut().unwrap().judgements.clear();
        (same.runs[0].head, same.runs[0].result) = ("new".into(), Some(RunResult::Passed));
        let got = passed(&same);
        assert!(got.starts_with("成功したもの:") && !got.contains("前の中身だけ"), "{got}");
    }
}
