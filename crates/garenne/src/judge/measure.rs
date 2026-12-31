//! 人の採点、同じ文に対する文字の検査と判定の結果を手元で比べる。
use super::*;
use anyhow::{Context, Result, ensure};
use std::fmt::Write;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    name: String,
    hit: bool,
    matched: bool,
    likelihood: f64,
    input_tokens: u64,
}

pub fn measure(path: &Path) -> Result<String> {
    let c = load().context("judge.toml が無いか、設定を読めない")?;
    table(&c, &std::fs::read_to_string(path)?)
}

fn table(c: &Config, text: &str) -> Result<String> {
    let mut samples = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let s: Sample = serde_json::from_str(line).ok().with_context(|| format!("{} 行目を読めない", i + 1))?;
        ensure!(
            c.viewpoint.iter().any(|v| v.name == s.name) && (0.0..=1.0).contains(&s.likelihood),
            "{} 行目の観点か見込みが不正",
            i + 1
        );
        samples.push(s);
    }
    let mut out = String::from(
        "観点\tしきい値\t当たり\t外れ\t検出\t見逃し\t誤検出\t文字の見逃し\t文字の誤検出\t候補\t600通の費用(ドル)\n",
    );
    for v in &c.viewpoint {
        let rows: Vec<_> = samples.iter().filter(|s| s.name == v.name).collect();
        if rows.is_empty() {
            continue;
        }
        let hits = rows.iter().filter(|s| s.hit).count();
        let negatives = rows.len() - hits;
        let missed = rows.iter().filter(|s| s.hit && !s.matched).count();
        let wrong = rows.iter().filter(|s| !s.hit && s.matched).count();
        let cost = rows.iter().map(|s| c.cost(s.input_tokens)).sum::<f64>() * 600. / rows.len() as f64;
        let mut thresholds: Vec<_> = (0..=10).map(|i| f64::from(i) / 10.).collect();
        thresholds.push(v.threshold);
        thresholds.sort_by(f64::total_cmp);
        thresholds.dedup();
        for t in thresholds {
            let found = rows.iter().filter(|s| s.hit && s.likelihood >= t).count();
            let fp = rows.iter().filter(|s| !s.hit && s.likelihood >= t).count();
            let lost = hits - found;
            let candidate =
                if hits >= 20 && negatives >= 20 && lost < missed && fp * 20 <= negatives { "○" } else { "-" };
            writeln!(
                out,
                "{}\t{t}\t{hits}\t{negatives}\t{found}\t{lost}\t{fp}\t{missed}\t{wrong}\t{candidate}\t{cost:.6}",
                v.name
            )?;
        }
    }
    ensure!(!samples.is_empty(), "採点結果が無い");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fewer_misses_and_at_most_five_percent_false_positives() {
        let mut c = crate::judge::tests::config();
        c.viewpoint[0].threshold = 0.85;
        for (n, fp, matched, want) in
            [(19, 0, false, "-"), (20, 1, false, "○"), (20, 2, false, "-"), (20, 0, true, "-")]
        {
            let mut input = String::new();
            for i in 0..2 * n {
                let row = serde_json::json!({
                    "name":"時間", "hit":i<n, "matched":matched,
                    "likelihood":if i<n+fp{0.85}else{0.2}, "input_tokens":1000
                });
                writeln!(input, "{row}").unwrap();
            }
            let result = table(&c, &input).unwrap();
            let row = result.lines().find(|s| s.starts_with("時間\t0.85\t")).unwrap();
            assert!(row.ends_with(&format!("\t{want}\t0.060000")), "{row}");
        }
    }
}
