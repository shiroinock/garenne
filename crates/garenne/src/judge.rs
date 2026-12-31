//! 方針の判定。外部への問い合わせは呼び出し側から渡す。返せるのは追加の停止理由だけ。
use crate::setup::{DAY, Feature, Step, made};
use crate::store::{append_json, read_only};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod measure;
pub use measure::measure;

pub(crate) const FILE: &str = "judge.jsonl";
pub(crate) const STEPS: &[Step] = &[
    Step {
        makes: &["judge.toml"],
        how: "[README の観点と上限](../../README.md#方針の判定)を参考に、設定フォルダに `judge.toml` を作る。今は手元の集計だけで、キーは要らない。",
    },
    Step {
        makes: &["project", "item"],
        how: "実際に送る段階で、この判定専用の OpenAI project のキーを 1Password に保存し、`op run` で `OPENAI_API_KEY` に渡す。送った文は既定で最大 30 日残り、学習には使われない。",
    },
];

pub(crate) fn setup() -> Feature {
    Feature {
        id: "judge".into(),
        name: "方針の判定".into(),
        files: vec!["judge.toml".into()],
        data: vec![FILE.into(), "judge.lock".into()],
        made: vec![
            made("project", "専用の API キー", "OpenAI の project", "発行した場合はキーを無効にする"),
            made("item", "判定用のアイテム", "1Password", "作った場合はアイテムを削除する"),
        ],
        by_hand: None,
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Design,
    Ticket,
    Reply,
    Question,
}

/// 公開と確認できた文だけを Public にする。質問には背景を含めない。
#[derive(Clone, Copy)]
pub enum Work<'a> {
    Public(Target, &'a str),
    Private,
    File,
    Terrier,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Viewpoint {
    name: String,
    ask: String,
    target: Target,
    threshold: f64,
    #[serde(default)]
    stop: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    daily: f64,
    monthly: f64,
    credit: f64,
    per_million: f64,
    viewpoint: Vec<Viewpoint>,
}

fn safe(text: &str) -> bool {
    !text.trim().is_empty()
        && !crate::far::has_secret(text.as_bytes())
        && !text.match_indices("sk-").any(|(i, _)| {
            let tail = &text[i + 3..];
            tail.bytes().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')).count() >= 20
        })
}

fn parse(text: &str) -> Option<Config> {
    let c: Config = toml::from_str(text).ok()?;
    let mut names = BTreeSet::new();
    let valid = [c.daily, c.monthly, c.credit, c.per_million].into_iter().all(|n| n.is_finite() && n >= 0.)
        && c.per_million >= 0.000001
        && !c.viewpoint.is_empty()
        && c.viewpoint.iter().all(|v| {
            safe(&v.name)
                && !v.name.contains(char::is_control)
                && names.insert(&v.name)
                && safe(&v.ask)
                && (0.0..=1.0).contains(&v.threshold)
        });
    valid.then_some(c)
}

fn load() -> Option<Config> {
    parse(&crate::read_setting(&crate::config_dir()?.join("judge.toml")).ok()??)
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
pub struct Answer {
    pub model: String,
    pub likelihood: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    name: String,
    threshold: f64,
    answer: Option<Answer>,
    cost: f64,
}

pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(1)
}
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(1))
}

#[derive(Default)]
struct Book(Vec<Line>);

impl Book {
    fn read(data: &Path) -> anyhow::Result<Self> {
        let bytes = read_only(&data.join(FILE))?.unwrap_or_default();
        let mut lines = Vec::new();
        for raw in bytes.split(|b| *b == b'\n').filter(|r| !r.is_empty()) {
            let line: Line = serde_json::from_slice(raw)?;
            anyhow::ensure!(line.v == 1 && line.cost >= 0., "判定の記録を読めない");
            lines.push(line);
        }
        Ok(Self(lines))
    }

    fn review(
        &mut self,
        config: Option<&Config>,
        work: Work<'_>,
        at_ms: u64,
        env: impl Fn(&str) -> Option<String>,
        ask: impl Fn(&str, &str, &str) -> Option<Answer>,
    ) -> Vec<String> {
        let mut reasons = Vec::new();
        let (Some(c), Work::Public(target, text)) = (config, work) else { return reasons };
        if !safe(text) {
            return reasons;
        }
        let key = env("OPENAI_API_KEY").filter(|s| !s.trim().is_empty());
        let totals = self.summary(c, at_ms);
        // 上限ちょうどで丸め誤差による追加の呼び出しが起きないよう、残りを整数で引く。
        let mut left = units(c.daily)
            .saturating_sub(units(totals.today))
            .min(units(c.monthly).saturating_sub(units(totals.month)))
            .min(units(totals.remaining));
        for view in c.viewpoint.iter().filter(|v| v.target == target) {
            let answer = key
                .as_deref()
                .filter(|_| left > 0)
                .and_then(|key| ask(key, &view.ask, text))
                .filter(|a| safe(&a.model) && (0.0..=1.0).contains(&a.likelihood));
            let cost = answer.as_ref().map_or(0., |a| c.cost(a.input_tokens));
            left = left.saturating_sub(units(cost));
            if view.stop && answer.as_ref().is_some_and(|a| a.likelihood >= view.threshold) {
                reasons.push(format!("「{}」に当たる見込み。わけの欄を書いてください。", view.name));
            }
            self.0.push(Line { v: 1, at_ms, name: view.name.clone(), threshold: view.threshold, answer, cost });
        }
        reasons
    }
}

/// 送信処理はまだ接続しない。上限の確認から記録までを直列にし、記録できないときも仕事を止めない。
pub fn review(data: &Path, work: Work<'_>, ask: impl Fn(&str, &str, &str) -> Option<Answer>) -> Vec<String> {
    let Some(c) = load() else { return vec![] };
    let attempt = || -> anyhow::Result<Vec<String>> {
        let _lock = crate::server::take_lock(&data.join("judge.lock"), "判定中")?;
        let mut book = Book::read(data)?;
        let start = book.0.len();
        let reasons = book.review(Some(&c), work, crate::store::now_ms(), |k| std::env::var(k).ok(), ask);
        for line in &book.0[start..] {
            append_json(&data.join(FILE), line)?;
        }
        Ok(reasons)
    };
    attempt().unwrap_or_default()
}

// 入力100万トークンの単価を小数第6位まで扱う。
const SCALE: f64 = 1_000_000_000_000.;
fn units(dollars: f64) -> u128 {
    (dollars * SCALE).round() as u128
}
fn dollars(value: u128) -> f64 {
    value as f64 / SCALE
}

impl Config {
    fn cost(&self, input: u64) -> f64 {
        dollars(units(self.per_million / 1_000_000.).saturating_mul(input.into()))
    }
}

#[derive(Default, Debug, Serialize)]
struct Usage {
    input: u64,
    output: u64,
    cost: f64,
    skipped: u64,
}

#[derive(Default, Debug, Serialize)]
pub struct Summary {
    days: BTreeMap<String, BTreeMap<String, Usage>>,
    month: f64,
    today: f64,
    average: f64,
    remaining: f64,
    until: Option<String>,
    skipped: u64,
}

fn date(at: u64) -> Option<String> {
    let t = crate::routine::local(at)?;
    Some(format!("{:04}-{:02}-{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday))
}

impl Book {
    fn summary(&self, c: &Config, now: u64) -> Summary {
        let mut s = Summary::default();
        let Some(today) = date(now) else { return s };
        let (mut spent, mut month, mut today_cost) = (0u128, 0u128, 0u128);
        for line in &self.0 {
            let amount = units(line.cost);
            spent = spent.saturating_add(amount);
            let Some(day) = date(line.at_ms) else { continue };
            if day[..7] != today[..7] {
                continue;
            }
            if day == today {
                today_cost = today_cost.saturating_add(amount);
            }
            month = month.saturating_add(amount);
            let u = s.days.entry(day).or_default().entry(line.name.clone()).or_default();
            if let Some(a) = &line.answer {
                u.input = u.input.saturating_add(a.input_tokens);
                u.output = u.output.saturating_add(a.output_tokens);
                u.cost += line.cost;
            } else {
                u.skipped += 1;
                s.skipped += 1;
            }
        }
        s.today = dollars(today_cost);
        s.month = dollars(month);
        s.remaining = dollars(units(c.credit).saturating_sub(spent));
        s.average = s.month / f64::from(crate::routine::local(now).unwrap().tm_mday);
        s.until = if s.remaining == 0. {
            Some(today)
        } else if s.average > 0. {
            date(now.saturating_add((s.remaining / s.average * DAY as f64) as u64))
        } else {
            None
        };
        s
    }
}

pub fn summary(data: &Path, now: u64) -> Option<Summary> {
    let c = load()?;
    Some(Book::read(data).ok()?.summary(&c, now))
}

impl Summary {
    pub fn label(&self) -> String {
        format!(
            "方針の判定　今月 ${:.6}　1日平均 ${:.6}　残高 ${:.6}　尽きる見込み {}　未判定 {} 件",
            self.month,
            self.average,
            self.remaining,
            self.until.as_deref().unwrap_or("不明"),
            self.skipped
        )
    }
}

#[cfg(test)]
mod tests;
