//! GitHub Actions で決まった時刻に動くワークフロー(毎晩のテストなど)のうち、結果を見るものの設定と、どの回を伝えるかの判定。
//! 見に行って伝えるのは `server/runs.rs`。

use crate::routine::When;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// `runs-seen.json` の中身(ワークフローごと)
pub type Seen = BTreeMap<String, Looked>;

/// 前に見たところ
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Looked {
    /// 最後に見た回の番号(終わった回がまだ無ければ、無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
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
    /// 見に行く時刻(routine の `when` と同じ書き方。この Mac の時刻)
    #[serde(default = "morning")]
    pub when: When,
}

fn morning() -> When {
    When::try_from("FREQ=DAILY;BYHOUR=6".to_string()).expect("読める書き方")
}

impl Watched {
    /// いま見に行くか。前に見たときより後に、見に行く時刻が来ていれば見る(Mac が寝ていて過ぎた分も。溜まっても1回)。
    /// まだ見たことが無ければ、すぐ見る(どこから後を伝えるかを決めるため)
    pub fn due(&self, last: Option<&Looked>, now: u64) -> bool {
        last.is_none_or(|l| self.when.next_after(l.at_ms).is_some_and(|t| t <= now))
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

/// 決まった時刻に動いた1回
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

/// 最後に見た回 `seen` より後の、終わった回を、古い順に。成功しなかったものには、どう終わったかを付ける。
/// 初めて見るときは、終わった中でいちばん新しい回だけにする(前からある失敗を、まとめて伝えない)。
/// まだ終わっていない回があれば、そこから先は次に見る(終わる前に通り過ぎて、結果を見落とさないように)
pub fn fresh(mut runs: Vec<Run>, seen: Option<u64>) -> Vec<(Run, Option<&'static str>)> {
    let done = |r: &Run| r.status == "completed";
    runs.sort_by_key(|r| r.number);
    let Some(from) = seen.or_else(|| Some(runs.iter().rfind(|r| done(r))?.number.saturating_sub(1))) else {
        return Vec::new();
    };
    let new = runs.into_iter().filter(|r| r.number > from).take_while(done);
    new.map(|r| (r.clone(), r.trouble())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(number: u64, conclusion: &str) -> Run {
        let status = if conclusion.is_empty() { "in_progress" } else { "completed" };
        Run { number, database_id: number + 1000, status: status.into(), conclusion: conclusion.into() }
    }

    fn seen(runs: &[Run], from: Option<u64>) -> Vec<(u64, Option<&'static str>)> {
        fresh(runs.to_vec(), from).into_iter().map(|(r, t)| (r.number, t)).collect()
    }

    #[test]
    fn each_run_is_looked_at_once_in_order() {
        let runs = [run(4, "cancelled"), run(3, "success"), run(2, "failure"), run(1, "failure")];
        assert_eq!(
            seen(&runs, Some(1)),
            [(2, Some("失敗した")), (3, None), (4, Some("途中で取り消された"))],
            "見ていない回を、古い順に"
        );
        assert_eq!(seen(&runs, Some(4)), []);
        assert_eq!(seen(&runs, None), [(4, Some("途中で取り消された"))], "初めては、いちばん新しい回だけ");
        assert_eq!(seen(&[], None), []);
    }

    #[test]
    fn a_run_that_is_not_over_is_left_for_later() {
        let runs = [run(5, "failure"), run(4, ""), run(3, "failure")];
        assert_eq!(seen(&runs, Some(2)), [(3, Some("失敗した"))]);
        assert_eq!(seen(&runs, Some(3)), []);
        assert_eq!(seen(&[run(1, "")], None), [], "1つも終わっていない");
    }

    #[test]
    fn looks_once_after_each_time_even_if_the_mac_was_asleep() {
        let w = Watched { name: "x".into(), repo: "/r".into(), file: "a.yml".into(), when: morning() };
        let day = 24 * 3600 * 1000;
        let six = w.when.next_after(1_798_000_000_000).unwrap();
        let at = |at_ms| Looked { number: None, at_ms };
        assert!(w.due(None, six), "見たことが無い");
        assert!(!w.due(Some(&at(six - 1)), six - 1));
        assert!(w.due(Some(&at(six - 1)), six));
        assert!(!w.due(Some(&at(six)), six + day / 2), "同じ朝に、2度は見ない");
        assert!(w.due(Some(&at(six)), six + 3 * day), "寝ていて過ぎた分");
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
        assert_eq!(one("/r", "a.yml").unwrap()[0].when.label(), "毎日 6:00");
        assert!(parse("[[workflow]]\nname = \"\"\nrepo = \"/r\"\nfile = \"a.yml\"\n").is_err());
        assert_eq!(parse("").unwrap(), []);
    }
}
