//! 期限つき質問の判定。時刻と任せる範囲は呼び出す側から受け取る。

use super::{Choice, Question};
use crate::scope::{Kind, Level, Table};
use anyhow::{Result, bail, ensure};

pub struct Recommendation<'a> {
    /// おすすめの選択肢のキー
    pub choice: &'a str,
    /// 期限の時刻(Unix エポックからのミリ秒)。省略すると質問してから 30 分
    pub deadline_ms: Option<u64>,
    pub undo: &'a str,
}

/// 人の答えと区別するため、返事がなかったときは Answer を作らない。
#[derive(Debug, PartialEq)]
pub struct NoReply<'a> {
    pub choice: &'a Choice,
    pub undo: &'a str,
}

/// 操作の種類と戻せるかどうかは、サーバーが判断する。
pub fn decide<'a>(
    question: &'a Question,
    recommendation: Option<Recommendation<'a>>,
    kind: Kind,
    reversible: bool,
    scope: &Table,
    repo: Option<&str>,
    now_ms: u64,
) -> Result<Option<NoReply<'a>>> {
    let Some(r) = recommendation else { return Ok(None) };
    ensure!(reversible, "戻せない操作には既定の答えを付けられない");
    ensure!(!r.undo.trim().is_empty(), "既定の答えには戻し方が要る");
    ensure!(!matches!(kind, Kind::Merge | Kind::MergeOther), "マージには人の許可が必要");
    let level = match repo {
        Some(_) => scope.level(kind, repo),
        None => scope.careful(kind),
    };
    ensure!(
        matches!(level, Level::Go | Level::Tell) && question.permit.is_none() && question.review.is_none(),
        "必ず人に聞く質問には既定の答えを付けられない"
    );
    let Some(choice) = question.choices.iter().find(|c| c.key == r.choice && c.text.is_none()) else {
        bail!("おすすめには文を添えずに選べる選択肢を指定する");
    };
    let deadline = r.deadline_ms.unwrap_or_else(|| question.at_ms.saturating_add(30 * 60 * 1000));
    ensure!(deadline > question.at_ms, "期限には質問した時刻より後の時刻をミリ秒で指定する");
    Ok((question.open() && now_ms >= deadline).then_some(NoReply { choice, undo: r.undo }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn question() -> Question {
        let mut q: Question = serde_json::from_value(json!({
            "id": "q-1", "by": "s-1", "title": null, "question": "色は?",
            "choices": [{"key": "1", "label": "赤"}, {"key": "2", "label": "青"}]
        }))
        .unwrap();
        q.at_ms = 1000;
        q
    }

    fn recommendation() -> Recommendation<'static> {
        Recommendation { choice: "2", deadline_ms: None, undo: "赤に戻す" }
    }

    fn at(q: &Question, now: u64) -> Option<NoReply<'_>> {
        decide(q, Some(recommendation()), Kind::Craft, true, &Table::default(), None, now).unwrap()
    }

    #[test]
    fn the_default_deadline_is_thirty_minutes() {
        let q = question();
        assert_eq!(at(&q, 1_800_999), None);
        assert!(at(&q, 1_801_000).is_some());
    }

    #[test]
    fn an_explicit_deadline_overrides_the_default() {
        let q = question();
        for deadline in [5000, 3_601_000] {
            let check = |now| {
                let r = Recommendation { deadline_ms: Some(deadline), ..recommendation() };
                decide(&q, Some(r), Kind::Craft, true, &Table::default(), None, now).unwrap()
            };
            assert_eq!(check(deadline - 1), None);
            assert!(check(deadline).is_some());
        }
    }

    fn check<'a>(q: &'a Question, r: Recommendation<'a>) -> Result<Option<NoReply<'a>>> {
        decide(q, Some(r), Kind::Craft, true, &Table::default(), None, u64::MAX)
    }

    #[test]
    fn the_deadline_cannot_equal_the_question_time() {
        let q = question();
        assert!(check(&q, Recommendation { deadline_ms: Some(q.at_ms), ..recommendation() }).is_err());
    }

    #[test]
    fn the_deadline_cannot_precede_the_question() {
        let q = question();
        assert!(check(&q, Recommendation { deadline_ms: Some(q.at_ms - 1), ..recommendation() }).is_err());
    }

    #[test]
    fn a_duration_is_not_a_deadline() {
        let mut q = question();
        q.at_ms = 1_800_000_000_000;
        assert!(check(&q, Recommendation { deadline_ms: Some(30 * 60_000), ..recommendation() }).is_err());
    }

    #[test]
    fn a_question_without_a_recommendation_stays_pending() {
        assert_eq!(decide(&question(), None, Kind::Craft, true, &Table::default(), None, u64::MAX).unwrap(), None);
    }

    #[test]
    fn the_recommendation_waits_until_the_deadline() {
        let q = question();
        assert_eq!(at(&q, q.at_ms + 29 * 60_000), None);
    }

    #[test]
    fn an_unanswered_question_uses_the_recommendation_at_the_deadline() {
        let q = question();
        assert_eq!(at(&q, q.at_ms + 30 * 60_000).unwrap().choice.key, "2");
    }

    #[test]
    fn a_human_reply_prevents_the_default() {
        let mut q = question();
        q.answer = Some(
            serde_json::from_value(json!({
                "ask": q.id, "question": q.question, "choice": "1", "label": "赤", "screen": true
            }))
            .unwrap(),
        );
        assert_eq!(at(&q, 1_801_000), None);
        assert_eq!(at(&q, 1_801_001), None);
    }

    #[test]
    fn a_withdrawn_question_never_defaults() {
        let mut q = question();
        q.withdrawn = true;
        assert_eq!(at(&q, u64::MAX), None);
    }

    #[test]
    fn a_default_is_marked_as_no_reply_not_a_human_answer() {
        let q = question();
        assert_eq!(at(&q, 2_000_000), Some(NoReply { choice: &q.choices[1], undo: "赤に戻す" }));
        assert!(q.answer.is_none());
    }

    #[test]
    fn a_default_requires_undo_instructions() {
        for undo in ["", " 　"] {
            let r = Recommendation { undo, ..recommendation() };
            assert!(decide(&question(), Some(r), Kind::Craft, true, &Table::default(), None, 1000).is_err());
        }
    }

    #[test]
    fn irreversible_actions_cannot_have_a_default() {
        assert!(
            decide(&question(), Some(recommendation()), Kind::Craft, false, &Table::default(), None, 1000).is_err()
        );
    }

    #[test]
    fn a_must_ask_scope_rule_forbids_a_default() {
        let table = Table::parse(
            r#"[repo."a/b"]
craft = "ask""#,
        )
        .unwrap();
        for repo in [Some("a/b"), None] {
            assert!(decide(&question(), Some(recommendation()), Kind::Craft, true, &table, repo, 1000).is_err());
        }
    }

    #[test]
    fn a_review_cannot_be_approved_by_default() {
        let mut q = question();
        q.review = Some(crate::request::Request {
            draft: crate::request::Draft { question: q.question.clone(), ..Default::default() },
            head: "abc123".into(),
            branch: "colors".into(),
            prs: vec![],
            files: 1,
            checks: vec![],
            on_ci: vec![],
            verified: vec![],
            approvals: vec![],
        });
        q.choices = crate::request::choices();
        assert!(check(&q, Recommendation { choice: crate::request::OK, ..recommendation() }).is_err());
    }

    #[test]
    fn a_permit_cannot_default_even_for_craft() {
        let mut q = question();
        q.permit = Some(
            serde_json::from_value(json!({
                "target": {"is": "text", "text": "配色案"}, "what": "公開する", "reasons": ["publish"],
                "yes": "公開する", "no": "公開しない", "change": "全員が読める", "harm": "外に残る"
            }))
            .unwrap(),
        );
        q.choices =
            vec![Choice { key: crate::permission::YES.into(), label: "いいよ".into(), effect: None, text: None }];
        assert!(check(&q, Recommendation { choice: crate::permission::YES, ..recommendation() }).is_err());
    }

    #[test]
    fn a_choice_requiring_text_cannot_be_recommended() {
        let mut q = question();
        q.choices.push(crate::ask::other());
        assert!(check(&q, Recommendation { choice: crate::ask::OTHER, ..recommendation() }).is_err());
    }

    #[test]
    fn an_unknown_choice_cannot_be_recommended() {
        assert!(check(&question(), Recommendation { choice: "3", ..recommendation() }).is_err());
    }

    #[test]
    fn tell_allows_a_default() {
        let table = Table::parse("[all]\ncraft = \"tell\"").unwrap();
        let q = question();
        let answer = decide(&q, Some(recommendation()), Kind::Craft, true, &table, None, u64::MAX).unwrap();
        assert_eq!(answer.unwrap().choice.key, "2");
    }

    #[test]
    fn an_ask_rule_for_another_repo_does_not_block_a_default() {
        let table = Table::parse("[repo.\"a/b\"]\ncraft = \"ask\"").unwrap();
        let q = question();
        let answer = decide(&q, Some(recommendation()), Kind::Craft, true, &table, Some("a/c"), u64::MAX).unwrap();
        assert_eq!(answer.unwrap().choice.key, "2");
    }

    #[test]
    fn merge_permission_can_never_be_granted_by_default() {
        let table = Table::parse("[all]\nmerge = \"go\"\nmerge_other = \"go\"").unwrap();
        for kind in [Kind::Merge, Kind::MergeOther] {
            assert!(decide(&question(), Some(recommendation()), kind, true, &table, None, u64::MAX).is_err());
        }
    }
}
