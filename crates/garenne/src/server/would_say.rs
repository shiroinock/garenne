//! 許しの質問に人が答えたとき、「計算で決める基準なら、どう言ったか」を、答えと並べて残す(`<データの置き場>/would-say.jsonl`)。
//!
//! **記録するだけ。** 聞くか・マージするか・入れ替えるかには使わない。書けなくても、答えは変わらない。
//!
//! 1つの答えに2行書く:答えを受けたときに「まだ見ていない」を、GitHub に聞き終えたら、その結果を。数えるときは、同じ `ask` と
//! `criterion` の、終わりの行を使う。garenne を入れ替えると答えると、聞いているあいだに本体が止まり、結果の行が書けないことがある
//! (そのときも、答えは残る)。

use super::*;
use crate::criteria::only_stronger;
use crate::github::MainChecks;
use crate::question::Question;
use crate::scope::Kind;

#[derive(serde::Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Criterion {
    /// 守りのファイルを、強めるだけの変更
    Guards,
    /// garenne の入れ替え
    Swap,
}

#[derive(serde::Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Say {
    /// 聞かずに進めてよい
    Go,
    Ask,
    /// 決めるのに要ることが、まだ分からない
    Unknown,
}

#[derive(serde::Serialize, Debug)]
struct Line {
    v: u32,
    at_ms: u64,
    ask: String,
    criterion: Criterion,
    say: Say,
    why: Vec<String>,
    /// 人の答え(選んだもの。言葉は写さない)
    answer: String,
    /// 答えたときの、garenne の既定ブランチの検査(入れ替えだけ。聞けなければ無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    main: Option<MainChecks>,
}

/// 答えの出た質問 `q` に基準が当たるなら、残す。GitHub に聞くのは裏でして、待たせない
pub(super) async fn note(core: &Arc<Core>, q: &Question) {
    let (Some(f), Some(a)) = (q.permit.clone(), q.answer.as_ref()) else { return };
    let merge = f.reasons.iter().any(|k| matches!(k, Kind::Merge | Kind::MergeOther));
    let pr = f.pr().filter(|p| merge && !p.guards.is_empty()).cloned();
    let swap = f.reasons.contains(&Kind::Swap);
    if pr.is_none() && !swap {
        return;
    }
    let (data, ask, answer) = (core.data_dir.clone(), q.id.clone(), a.choice.clone());
    let write = move |criterion, say, why, main| {
        let at_ms = crate::store::now_ms();
        let l = Line { v: 1, at_ms, ask: ask.clone(), criterion, say, why, answer: answer.clone(), main };
        if let Err(e) = crate::store::append_json(&data.join("would-say.jsonl"), &l) {
            eprintln!("garenne: 基準の答えを記録できない: {e:#}");
        }
    };
    let both = [(pr.is_some(), Criterion::Guards), (swap, Criterion::Swap)];
    let first = move || {
        both.iter()
            .filter(|(on, _)| *on)
            .for_each(|(_, c)| write(*c, Say::Unknown, vec!["まだ見ていない".into()], None));
        write
    };
    let Ok(write) = tokio::task::spawn_blocking(first).await else { return };
    let data = core.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(p) = &pr {
            let (say, why) = guards(&data, p);
            write(Criterion::Guards, say, why, None);
        }
        if swap {
            let home = crate::github::slug(env!("CARGO_PKG_REPOSITORY"));
            let main = home.and_then(|at| crate::github::main_checks(&at, &data).ok());
            let (say, why) = swapped(main.as_ref());
            write(Criterion::Swap, say, why, main);
        }
    });
}

fn guards(dir: &Path, p: &crate::permission::Pr) -> (Say, Vec<String>) {
    let all = match crate::github::before_after(dir, &p.url, &p.head, &p.guards) {
        Ok(all) => all,
        Err(e) => {
            return (Say::Unknown, vec![format!("前後の中身を読めない: {}", crate::visible_line(&format!("{e:#}")))]);
        }
    };
    let bad = |(f, old, new): &(String, Option<String>, Option<String>)| {
        only_stronger(f, old.as_deref(), new.as_deref()).err().map(|why| format!("{f}: {why}"))
    };
    let why: Vec<String> = all.iter().filter_map(bad).collect();
    (if why.is_empty() { Say::Go } else { Say::Ask }, why)
}

/// 入れ替えの基準は、まだ全部は確かめられない。確かめられないものがあるあいだは、「よい」と言わない
fn swapped(main: Option<&MainChecks>) -> (Say, Vec<String>) {
    let mut why = Vec::new();
    match main {
        None => why.push("main の検査が分からない".into()),
        Some(m) if !m.failed.is_empty() => why.push(format!("main で落ちている検査がある: {}", m.failed.join("・"))),
        Some(m) if !m.waiting.is_empty() => why.push(format!("main の検査が終わっていない: {}", m.waiting.join("・"))),
        Some(m) if m.passed == 0 => why.push("main に、通った検査が無い".into()),
        Some(_) => {}
    }
    let say = if main.is_some_and(|m| !m.failed.is_empty()) { Say::Ask } else { Say::Unknown };
    let left = ["前の版にすぐ戻せるか", "記録を前の版が読めるか", "人が使っていないか"];
    why.extend(left.map(|w| format!("まだ確かめていない: {w}")));
    (say, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swap_is_never_waved_through_yet() {
        let main = |passed, failed: &[&str], waiting: &[&str]| {
            let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
            MainChecks { commit: "c".into(), passed, failed: names(failed), waiting: names(waiting) }
        };
        let of = |m: Option<MainChecks>| {
            let (say, why) = swapped(m.as_ref());
            (say, why.len())
        };
        assert_eq!(of(Some(main(3, &[], &[]))), (Say::Unknown, 3));
        assert_eq!(of(Some(main(3, &["nix"], &["apps"]))), (Say::Ask, 4));
        // 終わっていない・1つも無い・聞けないときは、通ったとしない
        assert_eq!(of(Some(main(3, &[], &["apps"]))), (Say::Unknown, 4));
        assert_eq!((of(Some(main(0, &[], &[]))), of(None)), ((Say::Unknown, 4), (Say::Unknown, 4)));
        assert_eq!(crate::github::slug(env!("CARGO_PKG_REPOSITORY")).unwrap().repo, "garenne");
    }
}
