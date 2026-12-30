//! garenne の作業が使っているディスクの量と、この Mac の空き。
//!
//! 量るのは、garenne が始めた仕事の分(枠・試しの置き場・Claude の一時フォルダ)と、見るだけのもの(Claude と Codex の設定と記録の
//! フォルダ)。予算に数えるのは、始めた仕事の分だけ。全部のファイルを見るので時間がかかる。続けては量らず([`EVERY_MS`])、答えは
//! `<データの置き場>/disk.jsonl` に時刻つきで残し、ふだんは最後に量ったものを見せる。空きだけは、いつもその場で見る。
//!
//! ここは量るだけで、何も消さず、何も止めない。

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 続けて量らない長さ
const EVERY_MS: u64 = 3 * 3_600_000;
const GB: u64 = 1_000_000_000;

/// 線(`$XDG_CONFIG_HOME/garenne/disk.toml`)。Mac ごとに違ってよい
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// garenne の作業に割り当てる量(GB)
    pub budget_gb: u64,
    /// この Mac に残しておく空き(GB)
    pub free_gb: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { budget_gb: 100, free_gb: 30 }
    }
}

impl Limits {
    pub fn load() -> Result<Limits> {
        let Some(p) = crate::config_dir().map(|d| d.join("disk.toml")) else { return Ok(Limits::default()) };
        let what = || format!("{} が読めない", p.display());
        let Some(text) = crate::read_setting(&p).with_context(what)? else { return Ok(Limits::default()) };
        Self::parse(&text).with_context(what)
    }

    fn parse(text: &str) -> Result<Limits> {
        let l: Limits = toml::from_str(text)?;
        // 0 だと、いつも越えていることになる
        ensure!(l.budget_gb > 0, "budget_gb は 1 以上にする");
        Ok(l)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 仕事の枠
    Slot,
    /// 試しの置き場
    Trials,
    /// garenne が立てた Claude の一時フォルダ
    ClaudeTmp,
    /// Claude の設定と会話の記録(見るだけ)
    Claude,
    /// Codex の設定と会話の記録(見るだけ)
    Codex,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Slot => "仕事の枠",
            Kind::Trials => "試しの置き場",
            Kind::ClaudeTmp => "Claude の一時フォルダ",
            Kind::Claude => "Claude の設定と記録",
            Kind::Codex => "Codex の設定と記録",
        }
    }

    /// 予算に数えるか
    pub fn counts(self) -> bool {
        matches!(self, Kind::Slot | Kind::Trials | Kind::ClaudeTmp)
    }
}

/// 1か所の量
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    pub path: PathBuf,
    pub bytes: u64,
}

/// 量った記録の1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Look {
    v: u32,
    pub at_ms: u64,
    pub took_ms: u64,
    /// 量ったときの空き(取れなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free: Option<u64>,
    pub places: Vec<Place>,
}

impl Look {
    /// 予算に数える量
    pub fn used(&self) -> u64 {
        self.places.iter().filter(|p| p.kind.counts()).map(|p| p.bytes).sum()
    }
}

/// `p` のあるディスクの空き(ふつうの利用者が使える分)
pub fn free(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // 幅は OS で違う
    #[allow(clippy::unnecessary_cast)]
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

/// 量るところ(あるものだけ)
fn places() -> Vec<(Kind, PathBuf)> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = |own: &str, name: &str| env(own).or_else(|| Some(env("HOME")?.join(name)));
    let mut all: Vec<_> = crate::worktree::root().map(|r| slots(&r)).unwrap_or_default();
    all.sort();
    let mut all: Vec<_> = all.into_iter().map(|p| (Kind::Slot, p)).collect();
    all.push((Kind::Trials, crate::trial::root()));
    all.extend(crate::claude_tmp::root().map(|p| (Kind::ClaudeTmp, p)));
    all.extend(home("CLAUDE_CONFIG_DIR", ".claude").map(|p| (Kind::Claude, p)));
    all.extend(home("CODEX_HOME", ".codex").map(|p| (Kind::Codex, p)));
    all.retain(|(_, p)| p.is_dir());
    all
}

/// 枠の置き場所 `root` の、`<リポジトリ>/slot-<番号>`(人が置いたほかのものは数えない)
fn slots(root: &Path) -> Vec<PathBuf> {
    let dirs = |p: &Path| -> Vec<PathBuf> {
        let all = std::fs::read_dir(p).into_iter().flatten().flatten();
        all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
    };
    let slot = |p: &PathBuf| {
        let n = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("slot-"));
        n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    dirs(root).iter().flat_map(|r| dirs(r)).filter(slot).collect()
}

/// 中のファイルが、ディスクで使っている量。リンクはたどらず、同じ実体(ハードリンク)は1度だけ数える。写しと実体を分け合っている
/// もの(APFS の clone)は見分けられないので、消して空く量より多く出ることがある
fn size(p: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
    let mut sum = 0;
    let mut left = vec![p.to_path_buf()];
    while let Some(p) = left.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.is_dir() {
            left.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
        } else if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
            continue;
        }
        sum += m.blocks() * 512;
    }
    sum
}

/// いまの量を量り、記録に残す
pub fn measure(data: &Path) -> Result<Look> {
    let look = measure_at(places(), data);
    crate::store::append_json(&data.join("disk.jsonl"), &look)?;
    Ok(look)
}

fn measure_at(all: Vec<(Kind, PathBuf)>, data: &Path) -> Look {
    let (at_ms, from) = (crate::store::now_ms(), std::time::Instant::now());
    let mut seen = HashSet::new();
    let places = all.into_iter().map(|(kind, path)| Place { kind, bytes: size(&path, &mut seen), path }).collect();
    Look { v: 1, at_ms, took_ms: from.elapsed().as_millis() as u64, free: free(data), places }
}

/// 最後に量ったもの
pub fn last(data: &Path) -> Option<Look> {
    let text = std::fs::read_to_string(data.join("disk.jsonl")).ok()?;
    text.lines().rev().find_map(|l| serde_json::from_str(l).ok())
}

/// しばらく量っていなければ、量る
pub fn note(data: &Path) {
    let fresh = |l: &Look| crate::store::now_ms().saturating_sub(l.at_ms) < EVERY_MS;
    if !last(data).as_ref().is_some_and(fresh)
        && let Err(e) = measure(data)
    {
        eprintln!("garenne: ディスクの量を記録できない: {e:#}");
    }
}

/// 人に見せる文。`free` は、いまの空き
pub fn text(look: &Look, limits: &Limits, free: Option<u64>, now: u64) -> String {
    let gb = |b: u64| format!("{:.1} GB", b as f64 / GB as f64);
    let over = |bad: bool| if bad { "(越えている)" } else { "" };
    let used = look.used();
    let mut out = format!(
        "garenne の作業: {}(割り当て {} GB){}\n",
        gb(used),
        limits.budget_gb,
        over(used > limits.budget_gb * GB)
    );
    out.push_str(&match free {
        Some(f) => {
            let low = if f < limits.free_gb * GB { "(足りない)" } else { "" };
            format!("この Mac の空き: {}(残しておく {} GB){low}\n", gb(f), limits.free_gb)
        }
        None => "この Mac の空き: 分からない\n".into(),
    });
    for counts in [true, false] {
        out.push_str(if counts { "\n予算に数えるもの:\n" } else { "\n見るだけのもの:\n" });
        let mut all: Vec<_> = look.places.iter().filter(|p| p.kind.counts() == counts).collect();
        all.sort_by_key(|p| std::cmp::Reverse(p.bytes));
        for p in all {
            out.push_str(&format!(
                "  {}\t{}\t{}\n",
                gb(p.bytes),
                p.kind.label(),
                crate::visible_line(&p.path.to_string_lossy())
            ));
        }
    }
    let ago = now.saturating_sub(look.at_ms) / 60_000;
    out.push_str(&format!(
        "\n{ago} 分前に量った({} 秒かかった)。量り直すなら: garenne disk --now\n",
        look.took_ms.div_ceil(1000)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-disk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 枠だけを数え、リンクの先と、同じ実体の2つ目は数えない
    #[test]
    fn what_is_counted() {
        let d = dir("size");
        let write = |p: &str, n: usize| {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), vec![1; n]).unwrap();
        };
        write("repo/slot-1/target/a", 400_000);
        write("repo/slot-2/b", 100_000);
        write("repo/slot-x/c", 100_000);
        write("mine/notes/d", 100_000);
        write("far/e", 900_000);
        std::fs::hard_link(d.join("repo/slot-1/target/a"), d.join("repo/slot-1/again")).unwrap();
        std::os::unix::fs::symlink(d.join("far"), d.join("repo/slot-2/link")).unwrap();
        std::os::unix::fs::symlink(d.join("far"), d.join("repo/slot-3")).unwrap();
        let mut all = slots(&d);
        all.sort();
        assert_eq!(all, [d.join("repo/slot-1"), d.join("repo/slot-2")]);
        let all = all.into_iter().map(|p| (Kind::Slot, p)).chain([(Kind::Claude, d.join("far"))]).collect();
        let look = measure_at(all, &d);
        let near = |got: u64, want: u64| got >= want && got < want + 100_000;
        assert!(near(look.places[0].bytes, 400_000) && near(look.places[1].bytes, 100_000), "{look:?}");
        assert!(near(look.used(), 500_000) && look.places[2].bytes >= 900_000 && look.free.unwrap() > 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_last_look_is_kept_and_reused() {
        let d = dir("last");
        assert!(last(&d).is_none());
        let old = Look { v: 1, at_ms: 5, took_ms: 1, free: None, places: vec![] };
        let new = Look { at_ms: crate::store::now_ms(), ..old.clone() };
        let file = d.join("disk.jsonl");
        crate::store::append_json(&file, &new).unwrap();
        assert_eq!(last(&d), Some(new));
        // 量ったばかりなら、量り直さない
        note(&d);
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn limits_and_the_text() {
        assert_eq!(Limits::parse("").unwrap(), Limits { budget_gb: 100, free_gb: 30 });
        assert_eq!(Limits::parse("budget_gb = 60").unwrap(), Limits { budget_gb: 60, free_gb: 30 });
        assert!(Limits::parse("budget_gb = 0").is_err() && Limits::parse("budget = 1").is_err());
        let place = |kind, gb: u64| Place { kind, path: "/p".into(), bytes: gb * GB };
        let places = vec![place(Kind::Slot, 70), place(Kind::Trials, 31), place(Kind::Claude, 500)];
        let look = Look { v: 1, at_ms: 0, took_ms: 1500, free: None, places };
        let t = |free| text(&look, &Limits::default(), free, 600_000);
        assert!(t(Some(29 * GB)).contains("101.0 GB(割り当て 100 GB)(越えている)"), "{}", t(None));
        assert!(t(Some(29 * GB)).contains("29.0 GB(残しておく 30 GB)(足りない)"));
        assert!(!t(Some(30 * GB)).contains("足りない") && t(None).contains("分からない"));
        assert!(t(None).contains("10 分前に量った(2 秒かかった)"));
    }
}
