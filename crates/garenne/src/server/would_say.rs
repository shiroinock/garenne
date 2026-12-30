//! 許しの質問に人が答えたとき、「計算で決める基準なら、どう言ったか」を、答えと並べて残す(`<データの置き場>/would-say.jsonl`)。
//!
//! **記録するだけ。** 聞くか・マージするか・入れ替えるかには使わない。答えを受けたあとに裏で書くので、書けなくても、答えは変わらない。

use super::*;
use crate::criteria::only_stronger;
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
    /// 答えたときに、既定ブランチの最後の commit で落ちていた検査(入れ替えだけ。聞けなければ無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    main_failed: Option<Vec<String>>,
}

/// 答えの出た質問 `q` に基準が当たるなら、裏で1行残す
pub(super) fn note(core: &Arc<Core>, q: &Question) {
    let (Some(f), Some(a)) = (q.permit.clone(), q.answer.as_ref()) else { return };
    let merge = f.reasons.iter().any(|k| matches!(k, Kind::Merge | Kind::MergeOther));
    let pr = f.pr().filter(|p| merge && !p.guards.is_empty()).cloned();
    let swap = f.reasons.contains(&Kind::Swap);
    if pr.is_none() && !swap {
        return;
    }
    let (core, ask, by, answer) = (core.clone(), q.id.clone(), q.by.clone(), a.choice.clone());
    tokio::spawn(async move {
        let cwd = with_sessions(&core, move |s, _| Ok(s.get(&by).map(|r| PathBuf::from(&r.cwd)))).await.ok().flatten();
        let data = core.data_dir.clone();
        let write = move || {
            let line = |criterion, say, why, main_failed| {
                let at_ms = crate::store::now_ms();
                let l =
                    Line { v: 1, at_ms, ask: ask.clone(), criterion, say, why, answer: answer.clone(), main_failed };
                if let Err(e) = crate::store::append_json(&data.join("would-say.jsonl"), &l) {
                    eprintln!("garenne: 基準の答えを記録できない: {e:#}");
                }
            };
            if let Some(p) = &pr {
                let (say, why) = guards(&data, p);
                line(Criterion::Guards, say, why, None);
            }
            if swap {
                let failed =
                    cwd.and_then(|d| crate::github::failed_on_default(&crate::github::origin(&d).ok()?, &d).ok());
                let (say, why) = swapped(failed.as_deref());
                line(Criterion::Swap, say, why, failed);
            }
        };
        let _ = tokio::task::spawn_blocking(write).await;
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
fn swapped(failed: Option<&[String]>) -> (Say, Vec<String>) {
    let mut why = Vec::new();
    match failed {
        Some([]) => {}
        Some(f) => why.push(format!("既定ブランチで落ちている検査がある: {}", f.join("・"))),
        None => why.push("既定ブランチの検査が分からない".into()),
    }
    let say = if failed.is_some_and(|f| !f.is_empty()) { Say::Ask } else { Say::Unknown };
    why.extend(
        ["前の版にすぐ戻せるか", "記録を前の版が読めるか", "人が使っていないか"]
            .map(|w| format!("まだ確かめていない: {w}")),
    );
    (say, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swap_is_never_waved_through_yet() {
        let say = |f: Option<&[String]>| swapped(f).0;
        assert_eq!(say(Some(&[])), Say::Unknown);
        assert_eq!(say(Some(&["nix".into()])), Say::Ask);
        assert_eq!((say(None), swapped(None).1.len()), (Say::Unknown, 4));
    }
}
