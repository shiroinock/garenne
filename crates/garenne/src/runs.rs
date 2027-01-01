//! GitHub Actions で、決まった時刻か、ブランチへの push で動くワークフロー(毎晩のテスト・main の CI など)のうち、結果を見るものの設定と、
//! どの回を伝えるかの判定。
//! 見に行って伝えるのは `server/runs.rs`。

use crate::routine::When;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

/// `runs-seen.json` の中身(ワークフローごと)
pub type Seen = BTreeMap<String, Looked>;

/// 前に見たところ
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Looked {
    /// どの GitHub のリポジトリの回か(`host/owner/name`)。フォルダの origin が替わったら、番号を比べない
    #[serde(default)]
    pub repo: String,
    /// 見た中で、いちばん新しい回の番号(回がまだ無ければ 0)
    pub number: u64,
    /// その回の、GitHub 全体での ID(数え直しても、前より大きくなる)
    #[serde(default)]
    pub id: u64,
    /// `number` までの回のうち、見たときに終わっていなかったもの(終わったら、結果を見る)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub open: BTreeSet<u64>,
    /// GitHub の結果を最後に読めた時刻(ミリ秒)
    #[serde(default)]
    pub at_ms: u64,
}

/// `$XDG_CONFIG_HOME/garenne/runs.toml`(無ければ、何も見ない)
#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    workflow: Vec<Watched>,
}

/// 結果を見るワークフロー
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Watched {
    /// 通知に書く名前
    pub name: String,
    /// この Mac にあるリポジトリの場所(絶対パスか `~/`)
    pub repo: String,
    /// `.github/workflows/` の中のファイルの名前
    pub file: String,
    /// このブランチに push して動いた回を見る(無ければ、決まった時刻に動いた回)
    #[serde(default)]
    pub push: Option<String>,
    /// 見に行く時刻(routine の `when` と同じ書き方。この Mac の時刻)。無ければ、毎日 6:00 か、`push` なら1時間ごと
    #[serde(default)]
    when: Option<When>,
}

fn morning() -> When {
    When::try_from("FREQ=DAILY;BYHOUR=6".to_string()).expect("読める書き方")
}

fn hourly() -> When {
    let hours: Vec<String> = (0..24).map(|h| h.to_string()).collect();
    When::try_from(format!("FREQ=DAILY;BYHOUR={}", hours.join(","))).expect("読める書き方")
}

impl Watched {
    fn when(&self) -> When {
        self.when.clone().unwrap_or_else(|| if self.push.is_some() { hourly() } else { morning() })
    }

    /// `runs-seen.json` の中の名前。同じファイルでも、見る回の種類が違えば、番号を分けて覚える
    pub fn key(&self) -> String {
        let push = self.push.as_ref().map(|b| format!(" push {b}")).unwrap_or_default();
        format!("{} {}{push}", self.repo, self.file)
    }

    /// 見る回だけに絞る、`gh run list` の引数
    pub fn filter(&self) -> Vec<String> {
        match &self.push {
            None => vec!["--event=schedule".into()],
            Some(b) => vec!["--event=push".into(), format!("--branch={b}")],
        }
    }

    /// 通知の書き出し
    pub fn label(&self) -> String {
        match &self.push {
            None => format!("GitHub で決まった時刻に動く「{}」", self.name),
            Some(b) => format!("{b} に push すると GitHub で動く「{}」", self.name),
        }
    }

    /// いま見に行くか。前に見たときより後に、見に行く時刻が来ていれば見る(Mac が寝ていて過ぎた分も。溜まっても1回)。
    /// まだ見たことが無ければ、すぐ見る(どこから後を伝えるかを決めるため)
    pub fn due(&self, last: Option<&Looked>, now: u64) -> bool {
        last.is_none_or(|l| self.when().next_after(l.at_ms).is_some_and(|t| t <= now))
    }
}

/// 続けて `fails` 回(1から)読めなかったあと、次に読み直すまで。倍ずつ延ばし、1時間で止める
pub fn backoff(first: Duration, fails: u32) -> Duration {
    first.saturating_mul(2u32.saturating_pow(fails.saturating_sub(1))).min(Duration::from_secs(3600))
}

pub fn load() -> Result<Vec<Watched>> {
    let Some(p) = crate::config_dir().map(|d| d.join("runs.toml")) else { return Ok(Vec::new()) };
    let what = || format!("{} が読めない", p.display());
    let Some(text) = crate::read_setting(&p).with_context(what)? else { return Ok(Vec::new()) };
    parse(&text).with_context(what)
}

fn parse(text: &str) -> Result<Vec<Watched>> {
    let mut all = toml::from_str::<File>(text)?.workflow;
    for w in &mut all {
        w.name = w.name.trim().into();
        if w.name.is_empty() || w.name.chars().count() > 100 || w.name.chars().any(char::is_control) {
            bail!("name は、制御文字を含まない 1〜100 文字にする");
        }
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        if !(w.file.ends_with(".yml") || w.file.ends_with(".yaml")) || !w.file.bytes().all(plain) {
            bail!("file は、.github/workflows/ の中のファイルの名前(app-trial.yml など)だけを書く: {:?}", w.file);
        }
        // 引数は `--branch=` に続けて渡すので、git が受け付ける名前は、そのまま使える
        let odd = |c: char| c.is_whitespace() || c.is_control();
        if w.push.as_ref().is_some_and(|b| b.is_empty() || b.contains(odd)) {
            bail!("push は、ブランチの名前(main など)を、空白を入れずに書く: {:?}", w.push);
        }
        if let Some(rest) = w.repo.strip_prefix("~/") {
            let home = std::env::var("HOME").context("HOME が無いので、repo の ~ を読めない")?;
            w.repo = format!("{home}/{rest}");
        }
        if !Path::new(&w.repo).is_absolute() {
            bail!("repo は、この Mac にあるリポジトリの場所を、絶対パスか ~/ で書く");
        }
    }
    Ok(all)
}

/// 動いた1回
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// ワークフローの中での番号(新しいほど大きい)
    pub number: u64,
    pub database_id: u64,
    pub status: String,
    #[serde(default)]
    pub conclusion: String,
}

impl Run {
    /// 成功しなかったなら、どう終わったか。動かすものが無くて飛ばした回は、成功と同じに扱う
    fn trouble(&self) -> Option<&'static str> {
        match self.conclusion.as_str() {
            "success" | "skipped" | "neutral" => None,
            "failure" => Some("失敗した"),
            "timed_out" => Some("時間切れで止まった"),
            "cancelled" => Some("途中で取り消された"),
            "startup_failure" => Some("始められなかった"),
            _ => Some("成功しなかった"),
        }
    }
}

/// 前に見たところ `last` から後に終わった回を、古い順に。成功しなかったものには、どう終わったかを付ける。
/// 終わっていない回は `open` に残し、あとの回は待たせない。返す [`Looked`] は、全部を伝え終えたあとのもの(`at_ms` は `now`)。
/// 初めて見るとき(番号が前より小さくなり、数え直されたときも)は、終わった中でいちばん新しい回だけを見る
/// (前からある失敗を、まとめて伝えない)
pub fn fresh(mut runs: Vec<Run>, last: Option<&Looked>, now: u64) -> (Vec<(Run, Option<&'static str>)>, Looked) {
    let done = |r: &Run| r.status == "completed";
    runs.sort_by_key(|r| r.number);
    // 番号が戻ったのに ID が進んでいれば、数え直し。ID も戻っていれば、新しい回が消されただけなので、続きから見る
    let restarted = |l: &Looked| runs.last().is_some_and(|r| r.number < l.number && r.database_id > l.id);
    let last = last.filter(|l| !restarted(l));
    let first = runs.iter().rfind(|r| done(r)).map(|r| r.number);
    let new = |r: &Run| match last {
        Some(l) => r.number > l.number || l.open.contains(&r.number),
        None => Some(r.number) == first,
    };
    let mut open: BTreeSet<u64> =
        runs.iter().filter(|r| !done(r) && (last.is_none() || new(r))).map(|r| r.number).collect();
    let mut looked = Looked { at_ms: now, ..last.cloned().unwrap_or_default() };
    // 待っていた回が一覧に出てこなければ、まだ待つ。一覧のいちばん古い回より前のものは、もう出てこないので、あきらめる
    let oldest = runs.first().map_or(0, |r| r.number);
    open.extend(looked.open.iter().filter(|n| **n > oldest && runs.iter().all(|r| r.number != **n)));
    looked.open = open;
    if let Some(r) = runs.last().filter(|r| r.number >= looked.number) {
        (looked.number, looked.id) = (r.number, r.database_id);
    }
    let over = runs.iter().filter(|r| done(r) && new(r)).map(|r| (r.clone(), r.trouble())).collect();
    (over, looked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(number: u64, conclusion: &str) -> Run {
        let status = if conclusion.is_empty() { "in_progress" } else { "completed" };
        Run { number, database_id: number + 1000, status: status.into(), conclusion: conclusion.into() }
    }

    fn at(number: u64, open: &[u64]) -> Looked {
        let id = if number == 0 { 0 } else { number + 1000 };
        Looked { number, id, open: open.iter().copied().collect(), at_ms: 1, ..Looked::default() }
    }

    /// 伝える回(番号と、どう終わったか)と、次に渡す様子
    fn look(runs: &[Run], last: Option<&Looked>) -> (Vec<(u64, Option<&'static str>)>, Looked) {
        let (over, next) = fresh(runs.to_vec(), last, 1);
        (over.into_iter().map(|(r, t)| (r.number, t)).collect(), next)
    }

    #[test]
    fn each_run_is_looked_at_once_in_order() {
        let runs = [run(4, "cancelled"), run(3, "success"), run(2, "failure"), run(1, "failure")];
        let all = vec![(2, Some("失敗した")), (3, None), (4, Some("途中で取り消された"))];
        assert_eq!(look(&runs, Some(&at(1, &[]))), (all, at(4, &[])), "見ていない回を、古い順に");
        assert_eq!(look(&runs, Some(&at(4, &[]))), (vec![], at(4, &[])));
        assert_eq!(look(&runs, None), (vec![(4, Some("途中で取り消された"))], at(4, &[])), "初めは、新しい回だけ");
        assert_eq!(look(&[], Some(&at(4, &[]))), (vec![], at(4, &[])));
    }

    #[test]
    fn a_run_that_is_not_over_waits_without_holding_others() {
        let runs = [run(3, "failure"), run(4, ""), run(5, "failure")];
        let (over, next) = look(&runs, Some(&at(2, &[])));
        assert_eq!((over, &next), (vec![(3, Some("失敗した")), (5, Some("失敗した"))], &at(5, &[4])));
        assert_eq!(look(&runs, Some(&next)), (vec![], at(5, &[4])));
        let runs = [run(3, "failure"), run(4, "failure"), run(5, "failure")];
        assert_eq!(look(&runs, Some(&next)), (vec![(4, Some("失敗した"))], at(5, &[])));
    }

    #[test]
    fn nothing_is_lost_when_nothing_was_over_at_first() {
        let two = [run(1, "failure"), run(2, "success")];
        let all = vec![(1, Some("失敗した")), (2, None)];
        for (first, begun) in [(vec![run(1, "")], at(1, &[1])), (vec![], at(0, &[]))] {
            assert_eq!(look(&first, None), (vec![], begun.clone()));
            assert_eq!(look(&two, Some(&begun)), (all.clone(), at(2, &[])));
        }
    }

    #[test]
    fn numbers_that_start_over_are_seen_as_new() {
        let again = Run { database_id: 5000, ..run(1, "failure") };
        let next = Looked { id: 5000, ..at(1, &[]) };
        assert_eq!(look(&[again], Some(&at(120, &[118]))), (vec![(1, Some("失敗した"))], next));
    }

    #[test]
    fn a_deleted_run_does_not_start_over() {
        let runs = [run(117, "failure"), run(118, "failure"), run(119, "failure")];
        let all = vec![(118, Some("失敗した")), (119, Some("失敗した"))];
        assert_eq!(look(&runs, Some(&at(120, &[118, 119]))), (all, at(120, &[])));
        assert_eq!(look(&runs, Some(&at(120, &[]))), (vec![], at(120, &[])));
    }

    #[test]
    fn a_waited_run_missing_from_the_list_is_kept() {
        assert_eq!(look(&[], Some(&at(5, &[4]))), (vec![], at(5, &[4])));
        assert_eq!(look(&[run(3, "success"), run(5, "success")], Some(&at(5, &[4]))), (vec![], at(5, &[4])));
        assert_eq!(look(&[run(5, "success")], Some(&at(5, &[4]))), (vec![], at(5, &[])), "古くて、もう出てこない");
    }

    #[test]
    fn looks_once_after_each_time_even_if_the_mac_was_asleep() {
        let w = Watched { name: "x".into(), repo: "/r".into(), file: "a.yml".into(), push: None, when: None };
        let day = 24 * 3600 * 1000;
        let six = w.when().next_after(1_798_000_000_000).unwrap();
        let at = |at_ms| Looked { at_ms, ..Looked::default() };
        assert!(w.due(None, six), "見たことが無い");
        assert!(!w.due(Some(&at(six - 1)), six - 1));
        assert!(w.due(Some(&at(six - 1)), six));
        assert!(!w.due(Some(&at(six)), six + day / 2), "同じ朝に、2度は見ない");
        assert!(w.due(Some(&at(six)), six + 3 * day), "寝ていて過ぎた分");
        let push = Watched { push: Some("main".into()), ..w };
        assert!(!push.due(Some(&at(six)), six + day / 24 - 1) && push.due(Some(&at(six)), six + day / 24), "1時間ごと");
    }

    #[test]
    fn the_wait_doubles_up_to_an_hour() {
        let waits: Vec<u64> = (1..=8).map(|n| backoff(Duration::from_secs(60), n).as_secs() / 60).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(backoff(Duration::from_secs(60), u32::MAX).as_secs(), 3600);
    }

    #[test]
    fn settings_name_a_file_in_a_repository() {
        let one = |repo: &str, file: &str| {
            parse(&format!("[[workflow]]\nname = \"夜のテスト\"\nrepo = {repo:?}\nfile = {file:?}\n"))
        };
        assert_eq!(one("/r", "a.yml").unwrap()[0].file, "a.yml");
        assert!(one("r", "a.yml").is_err());
        assert!(one("/r", "../a.yml").is_err());
        assert!(one("/r", "a").is_err());
        assert_eq!(one("/r", "a.yml").unwrap()[0].when().label(), "毎日 6:00");
        assert!(parse("[[workflow]]\nname = \"\"\nrepo = \"/r\"\nfile = \"a.yml\"\n").is_err());
        assert_eq!(parse("").unwrap(), []);
    }

    #[test]
    fn runs_of_a_push_are_told_apart_from_scheduled_ones() {
        let one = |more: &str| {
            parse(&format!("[[workflow]]\nname = \"CI\"\nrepo = \"/r\"\nfile = \"ci.yml\"\n{more}"))
                .map(|mut w| w.remove(0))
        };
        let (night, push) = (one("").unwrap(), one("push = \"main\"\n").unwrap());
        assert_eq!(night.filter(), ["--event=schedule"]);
        assert_eq!(push.filter(), ["--event=push", "--branch=main"]);
        // 前の版が残した名前を、変えない
        assert_eq!((night.key().as_str(), push.key().as_str()), ("/r ci.yml", "/r ci.yml push main"));
        assert!(push.label().starts_with("main に push すると") && night.label().contains("決まった時刻"));
        assert_eq!(one("push = \"main\"\nwhen = \"FREQ=DAILY;BYHOUR=9\"\n").unwrap().when().label(), "毎日 9:00");
        for good in ["o/x-1", "修正/通知", "release/1.0+fix"] {
            assert!(one(&format!("push = {good:?}\n")).is_ok(), "{good}");
        }
        for bad in ["", " ", "a b"] {
            assert!(one(&format!("push = {bad:?}\n")).is_err(), "{bad:?}");
        }
    }
}
