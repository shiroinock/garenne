//! マージの設定と、小さい指摘を issue に残す文(外には触らない)。
//!
//! 設定は `$XDG_CONFIG_HOME/garenne/merge.toml`。外に書いてよい先は人が決めることなので、リポジトリの中の方針には
//! 書けない(PR で変えられないように)。

use crate::flow::Flow;
use crate::github::Slug;
use crate::review::Severity;
use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// マージの前に聞くか(前の版からの設定。いまは読むだけで、どちらでも人に聞く)
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// 人に聞いてから
    Ask,
    /// 関門を通ったら、聞かずに(いまは効かない)
    Auto,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// いまは効かない(いつも人に聞く)。前の設定のファイルを、読めないとしないために残す
    pub merge: Option<When>,
    /// 小さい指摘を書く issue の番号(同じリポジトリのもの)
    pub nits: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    repo: std::collections::BTreeMap<String, Setting>,
}

/// 設定の文から、`at` のものを取り出す。名前は `owner/repo`(github.com のもの)か `host/owner/repo`
pub fn parse(text: &str, at: &Slug) -> Result<Setting> {
    let file: File = toml::from_str(text)?;
    let mut found = None;
    for (name, s) in file.repo {
        let full = match name.split('/').count() {
            2 => format!("github.com/{name}"),
            3 => name.clone(),
            _ => bail!("リポジトリは owner/repo か host/owner/repo で書く: {name:?}"),
        };
        if full.eq_ignore_ascii_case(&at.to_string()) && found.replace(s).is_some() {
            bail!("{at} が2回ある");
        }
    }
    Ok(found.unwrap_or_default())
}

/// `at` の設定。ファイルが無ければ、聞く・書かない
pub fn setting(at: &Slug) -> Result<Setting> {
    let Some(p) = crate::config_dir().map(|d| d.join("merge.toml")) else { return Ok(Setting::default()) };
    let what = || format!("マージの設定 {} が使えない", p.display());
    let text = crate::read_setting(&p).with_context(what)?;
    text.map_or(Ok(Setting::default()), |t| parse(&t, at)).with_context(what)
}

/// 残す指摘
#[derive(Debug, Clone, PartialEq)]
pub struct Nit {
    /// どの commit のレビューか
    pub head: String,
    pub file: String,
    pub line: Option<u32>,
    pub summary: String,
    pub scenario: String,
    /// 却下したわけ
    pub reason: Option<String>,
}

/// 採用しなかった小さい指摘(古い順。同じファイルの同じ指摘は、新しい方だけ)
pub fn nits(f: &Flow) -> Vec<Nit> {
    passed_over(f, Severity::Nit)
}

/// 重さ `of` の指摘のうち、採用しなかったもの(古い順。同じファイルの同じ指摘は、いちばん新しい判定だけを見る)
pub fn passed_over(f: &Flow, of: Severity) -> Vec<Nit> {
    let mut all: Vec<Nit> = Vec::new();
    for r in &f.runs {
        let Some(review) = &r.review else { continue };
        for (n, x) in review.numbered() {
            let judged = review.judgements.iter().find(|j| j.finding == n);
            all.retain(|o| (&o.file, &o.summary) != (&x.file, &x.summary));
            // あとで違う重さになったもの・採用したものは、数えない
            if x.severity != of || judged.is_some_and(|j| j.accept) {
                continue;
            }
            all.push(Nit {
                head: r.head.clone(),
                file: x.file.clone(),
                line: x.line,
                summary: x.summary.clone(),
                scenario: x.scenario.clone(),
                reason: judged.and_then(|j| j.reason.clone()),
            });
        }
    }
    all
}

/// この PR の指摘をもう書いたかを見分ける印
pub fn mark(pr: &str) -> String {
    format!("<!-- garenne-nits {pr} -->")
}

/// 指摘の文は、レビューした LLM が書いたもの。人に通知が飛んだり(@)、ほかの issue に印が付いたり(#)、リンクや HTML に
/// なったりしない、1行の文にする
fn plain(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().take(500) {
        match c {
            c if c.is_control() => out.push(' '),
            '@' | '#' => out.extend([c, '\u{200b}']),
            '\\' | '[' | ']' | '<' | '>' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    // 裸の URL と GH-12 も、リンクになる
    out.replace("://", ":\u{200b}//").replace("GH-", "GH\u{200b}-")
}

/// URL の道に入れられる形
fn encode(path: &str) -> String {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
    path.bytes().map(|b| if ok(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// issue のコメントの上限(GitHub は 65536 文字)
const MAX: usize = 60_000;

/// PR `pr` の指摘を並べた、1つのコメント。リンクは、レビューした commit に固定する
pub fn comment(at: &Slug, pr: &str, nits: &[Nit]) -> String {
    let mut s = format!("{}\n{pr} のレビューで見送った、小さい指摘。\n\n", mark(pr));
    for (i, n) in nits.iter().enumerate() {
        let line = n.line.map(|l| format!("#L{l}")).unwrap_or_default();
        let link = format!("https://{at}/blob/{}/{}{line}", n.head, encode(&n.file));
        let mut one = format!(
            "- [ ] {}([{}]({link}))\n  - 起きる場面:{}\n",
            plain(&n.summary),
            plain(&n.file),
            plain(&n.scenario)
        );
        if let Some(r) = &n.reason {
            one.push_str(&format!("  - 見送ったわけ:{}\n", plain(r)));
        }
        if s.chars().count() + one.chars().count() > MAX {
            s.push_str(&format!("\nほかに {} 件(長いので省いた。タスクの記録には残っている)\n", nits.len() - i));
            break;
        }
        s.push_str(&one);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merging_without_asking_is_only_for_named_repositories() {
        let at = crate::github::slug("https://github.com/me/proj").unwrap();
        let of = |t: &str| parse(t, &at);
        assert_eq!(of("").unwrap(), Setting::default());
        let auto = Setting { merge: Some(When::Auto), nits: Some(2) };
        assert_eq!(of("[repo.\"Me/proj\"]\nmerge = \"auto\"\nnits = 2\n").unwrap(), auto);
        assert_eq!(of("[repo.\"me/other\"]\nmerge = \"auto\"\n").unwrap().merge, None);
        assert_eq!(of("[repo.\"ghe.example.com/me/proj\"]\nmerge = \"auto\"\n").unwrap().merge, None);
        for bad in [
            "[repo.proj]\n",
            "[repo.\"me/proj\"]\nmerg = \"auto\"\n",
            "[repo.\"me/proj\"]\nmerge = \"yes\"\n",
            "merge = \"auto\"\n",
        ] {
            assert!(of(bad).is_err(), "{bad}");
        }
        assert!(of("[repo.\"me/proj\"]\n[repo.\"github.com/me/proj\"]\n").is_err());
    }

    #[test]
    fn a_comment_does_not_notify_or_link_elsewhere() {
        let at = crate::github::slug("https://github.com/me/proj").unwrap();
        let nit = Nit {
            head: "abc".into(),
            file: "a b/(c).rs".into(),
            line: Some(3),
            summary: "@someone を見る\n- [x] <img> #1 https://example.com/x GH-1".into(),
            scenario: "場面".into(),
            reason: None,
        };
        let s = comment(&at, "https://github.com/me/proj/pull/7", &[nit]);
        assert!(s.contains("https://github.com/me/proj/blob/abc/a%20b/%28c%29.rs#L3"), "{s}");
        assert!(
            !s.contains("@s")
                && !s.contains("#1")
                && !s.contains("https://example")
                && !s.contains("GH-1")
                && s.contains("\\<img")
                && !s.contains("\n- [x]"),
            "{s}"
        );
    }

    /// 見送ったあとで採用した指摘は残さず、2回見送ったものは1つにする
    #[test]
    fn only_the_latest_judgement_of_a_finding_counts() {
        let run = |n: u32, found: &[(&str, bool)]| {
            let findings: Vec<_> = found
                .iter()
                .map(|(s, _)| serde_json::json!({"severity": "important", "file": "a.rs", "summary": s, "scenario": "x"}))
                .collect();
            let judged: Vec<_> = found
                .iter()
                .zip(1..)
                .map(|((_, ok), i)| serde_json::json!({"finding": i, "accept": ok, "reason": format!("{n}回目")}))
                .collect();
            serde_json::json!({"n": n, "step": "review", "head": "h", "started_ms": 0, "result": "passed",
                "review": {"agent": "claude", "tier": "heavy", "findings": findings, "judgements": judged}})
        };
        let f: Flow = serde_json::from_value(serde_json::json!({"name": "x", "def": "", "at": "merge",
            "status": {"state": "ready"}, "runs": [run(1, &[("直した", false), ("残した", false)]), run(2, &[("直した", true), ("残した", false)])]}))
        .unwrap();
        let left = passed_over(&f, Severity::Important);
        let left: Vec<_> = left.iter().map(|i| (i.summary.as_str(), i.reason.as_deref())).collect();
        assert_eq!(left, [("残した", Some("2回目"))]);
        assert!(nits(&f).is_empty());
    }
}
