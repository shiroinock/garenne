//! 枠の cargo の置き場(`target`)を、小さく保つ。
//!
//! cargo は、依存や設定が変わって使わなくなった古い世代を消さない。同じ種類(部品・本体・試験ごと)の新しいものと、最近のものを
//! 残し、ほかを消す。直すたびに全部を消すと、次の組み立てが遅くなり、書き込みも増えるので、しない。消すのは、枠の中の部品の
//! ものだけで、外から取った依存は、1つの名前に使っている版がいくつもありうるので、触らない。
//!
//! 置き場の並びは cargo の約束ではない。知っている並び(1.99 まで)でなければ、何も消さない。

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 同じ種類のうち、いつも残す世代の数(`cargo check` と `cargo build` は、同じ種類の別の世代になる)
const UNITS: usize = 2;

/// 差分の組み立ての控えを、部品ごとに残す数。部品・本体・試験の見分けが付かないので、多めに残す
const INCREMENTAL: usize = 8;

/// これより新しいものは、数によらず残す(ブランチを行き来しているかもしれない)
const RECENT: Duration = Duration::from_secs(6 * 3600);

/// 1回で消したもの
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Swept {
    /// 途中のファイル(`.o`)
    pub objects: usize,
    /// 組み立てたものの、古い世代
    pub units: usize,
    /// 差分の組み立ての控え
    pub incremental: usize,
    /// 空いた量
    pub bytes: u64,
}

impl Swept {
    fn any(&self) -> bool {
        self.objects + self.units + self.incremental > 0
    }
}

/// 本体の枠 `slot` を片付けて、消したものがあれば `<data>/targets.jsonl` に1行残す。枠の置き場所の外(人のフォルダ)には触らない
pub fn tidy(slot: &Path, data: &Path) {
    if !crate::worktree::root().is_ok_and(|r| slot.starts_with(r)) {
        return;
    }
    let from = SystemTime::now();
    let got = sweep(slot, from);
    if !got.any() {
        return;
    }
    let ms = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let line = serde_json::json!({"v": 1, "at_ms": ms(from), "took_ms": from.elapsed().unwrap_or_default().as_millis() as u64,
        "slot": slot, "swept": got});
    let file = std::fs::OpenOptions::new().append(true).create(true).open(data.join("targets.jsonl"));
    let wrote = file.and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
    if let Err(e) = wrote {
        eprintln!("garenne: 片付けた記録を書けない: {e}");
    }
}

/// 枠 `slot` の `target` から、`now` に古いとみなすものを消す。組み立てているあいだは、触らない
pub fn sweep(slot: &Path, now: SystemTime) -> Swept {
    let target = slot.join("target");
    let mut got = Swept::default();
    // 枠の外を指すリンクや、cargo のものでない同じ名前のフォルダには、触らない
    let real = std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir());
    if !real || !target.join("CACHEDIR.TAG").is_file() {
        return got;
    }
    for profile in entries(&target) {
        let known = ["deps", ".fingerprint"].iter().all(|d| profile.join(d).is_dir());
        if known && let Some(_held) = Held::take(&profile) {
            sweep_profile(slot, &profile, now, &mut got);
        }
    }
    got
}

/// cargo が組み立てるあいだ掛ける鍵。取れたら、放すまで cargo は待つ
struct Held(Vec<std::fs::File>);

impl Held {
    fn take(profile: &Path) -> Option<Held> {
        // `.cargo-lock`(新しい版は `.cargo-build-lock` なども)。1つも無いか、1つでも取れなければ、触らない
        let is_lock = |p: &PathBuf| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".cargo") && n.ends_with("lock"))
        };
        let locks: Vec<_> = entries(profile).into_iter().filter(is_lock).collect();
        let mut held = Held(Vec::new());
        for l in &locks {
            let f = std::fs::File::open(l).ok()?;
            f.try_lock().ok()?;
            held.0.push(f);
        }
        (!locks.is_empty()).then_some(held)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // 閉じるだけだと、ちょうど立てている途中の子が、鍵を持ったままになることがある
        self.0.iter().for_each(|f| _ = f.unlock());
    }
}

fn sweep_profile(slot: &Path, profile: &Path, now: SystemTime, got: &mut Swept) {
    let old = |t: SystemTime| now.duration_since(t).is_ok_and(|d| d > RECENT);
    let mut by: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for p in entries(&profile.join("deps")) {
        // macOS の既定で、組み立てるたびに名前を変えて残る。行を引くのに使うだけなので、消しても組み立て直しは起きない
        if p.extension().is_some_and(|e| e == "o") {
            if old(changed(&p)) {
                let size = size(&p);
                if std::fs::remove_file(&p).is_ok() {
                    got.objects += 1;
                    got.bytes += size;
                }
            }
        } else if let Some(h) = hash_of(&p) {
            by.entry(h).or_default().push(p);
        }
    }
    let mut kinds: BTreeMap<(String, String), Vec<(SystemTime, PathBuf, Vec<PathBuf>)>> = BTreeMap::new();
    for f in entries(&profile.join(".fingerprint")) {
        let Some(hash) = hash_of(&f) else { continue };
        let (Some(kind), Some(files)) = (kind_of(&f), by.remove(&hash)) else { continue };
        if !files.iter().any(|p| ours(slot, p)) {
            continue;
        }
        let name = file_name(&f).trim_end_matches(&hash).to_string();
        let stamp = f.join("invoked.timestamp");
        let at = changed(if stamp.exists() { &stamp } else { &f });
        kinds.entry((name, kind)).or_default().push((at, f, files));
    }
    for (_, f, files) in kinds.into_values().flat_map(|v| surplus(v, UNITS, old)) {
        // 記録から先に消す(途中で落ちても、cargo が「できている」と思い違えない)
        let sum: u64 = files.iter().chain([&f]).map(|p| size(p)).sum();
        if std::fs::remove_dir_all(&f).is_ok() {
            files.iter().for_each(|p| _ = std::fs::remove_file(p));
            got.units += 1;
            got.bytes += sum;
        }
    }
    let mut kept: BTreeMap<String, Vec<(SystemTime, PathBuf, Vec<PathBuf>)>> = BTreeMap::new();
    for p in entries(&profile.join("incremental")) {
        let Some((name, _)) = file_name(&p).rsplit_once('-').map(|(a, b)| (a.to_string(), b)) else { continue };
        let at = entries(&p).iter().chain([&p]).map(|x| changed(x)).max().unwrap_or(now);
        kept.entry(name).or_default().push((at, p, Vec::new()));
    }
    for (_, p, _) in kept.into_values().flat_map(|v| surplus(v, INCREMENTAL, old)) {
        let size = size(&p);
        if std::fs::remove_dir_all(&p).is_ok() {
            got.incremental += 1;
            got.bytes += size;
        }
    }
}

type Made = (SystemTime, PathBuf, Vec<PathBuf>);

/// 新しいほうから `keep` 個と、古くないものを除いた残り
fn surplus(mut all: Vec<Made>, keep: usize, old: impl Fn(SystemTime) -> bool) -> Vec<Made> {
    all.sort_by(|a, b| b.0.cmp(&a.0));
    all.into_iter().skip(keep).filter(|(at, ..)| old(*at)).collect()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn file_name(p: &Path) -> &str {
    p.file_name().and_then(|n| n.to_str()).unwrap_or_default()
}

/// `名前-<16桁の16進>` か `名前-<16桁の16進>.拡張子` の、16桁
fn hash_of(p: &Path) -> Option<String> {
    let name = file_name(p);
    let stem = name.split_once('.').map_or(name, |(a, _)| a);
    let (_, h) = stem.rsplit_once('-')?;
    (h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h.to_string())
}

/// 記録のフォルダが、何の種類のものか(`lib-…`・`bin-…`・`test-lib-…` など)。`build.rs` のものは、置き場が別なので触らない
fn kind_of(f: &Path) -> Option<String> {
    let mark = |n: &String| {
        !["dep-", "output-", "invoked"].iter().any(|p| n.starts_with(p)) && !n.ends_with(".json") && !n.is_empty()
    };
    let mut names: Vec<String> = entries(f).iter().map(|p| file_name(p).to_string()).filter(mark).collect();
    names.sort();
    names.into_iter().next().filter(|n| !n.contains("build-script"))
}

/// `.d` の、はじめの元のファイルが、枠の中のものか(枠の中の部品は、枠からの相対で書かれる)
fn ours(slot: &Path, p: &Path) -> bool {
    if p.extension().is_none_or(|e| e != "d") {
        return false;
    }
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let first = text.lines().next().and_then(|l| l.split_once(": ")).and_then(|(_, s)| s.split(' ').next());
    first.is_some_and(|s| !s.is_empty() && (Path::new(s).is_relative() || Path::new(s).starts_with(slot)))
}

fn changed(p: &Path) -> SystemTime {
    std::fs::symlink_metadata(p).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now())
}

/// 消すと空く量。ほかからもリンクされているもの(リンクが2つ以上)は、消しても空かない
fn size(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => entries(p).iter().map(|x| size(x)).sum(),
        Ok(m) if m.nlink() == 1 => m.blocks() * 512,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slot(PathBuf);

    impl Drop for Slot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Slot {
        fn new(name: &str) -> Slot {
            let dir = std::env::temp_dir().join(format!("garenne-target-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let s = Slot(dir);
            s.write("CACHEDIR.TAG", "x", 0);
            s.write("debug/.cargo-lock", "", 0);
            std::fs::create_dir_all(s.at("debug/deps")).unwrap();
            std::fs::create_dir_all(s.at("debug/.fingerprint")).unwrap();
            s
        }

        fn at(&self, p: &str) -> PathBuf {
            self.0.join("target").join(p)
        }

        /// `hours` 時間前に書いたファイル
        fn write(&self, p: &str, text: &str, hours: u64) {
            let p = self.at(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            let at = SystemTime::now() - Duration::from_secs(hours * 3600);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap();
        }

        /// 部品 `name` の種類 `kind` の世代 `n`
        fn unit(&self, name: &str, kind: &str, n: u64, source: &str, hours: u64) {
            let f = format!("debug/.fingerprint/{name}-{n:016x}");
            for (x, t) in [(kind, "h"), (&*format!("{kind}.json"), "{}"), (&*format!("dep-{kind}"), "")] {
                self.write(&format!("{f}/{x}"), t, hours);
            }
            self.write(&format!("{f}/invoked.timestamp"), "", hours);
            self.write(&format!("debug/deps/{name}-{n:016x}.d"), &format!("/x/{name}: {source} b.rs\n"), hours);
            self.write(&format!("debug/deps/lib{name}-{n:016x}.rlib"), &"x".repeat(50_000), hours);
        }

        /// 残っている世代
        fn units(&self) -> Vec<String> {
            let mut v: Vec<_> =
                entries(&self.at("debug/.fingerprint")).iter().map(|p| file_name(p).to_string()).collect();
            v.sort();
            for u in &v {
                let (n, h) = u.rsplit_once('-').unwrap();
                assert!(self.at(&format!("debug/deps/lib{n}-{h}.rlib")).exists(), "{u}");
            }
            let files = entries(&self.at("debug/deps")).iter().filter(|p| file_name(p).ends_with(".rlib")).count();
            assert_eq!(files, v.len());
            v.iter().map(|u| u.replace("-000000000000000", "-")).collect()
        }

        fn sweep(&self) -> Swept {
            sweep(&self.0, SystemTime::now())
        }
    }

    /// 種類ごとに、新しい2世代と、最近のものを残す。外から取った依存と `build.rs` のものは、古くても残す
    #[test]
    fn old_generations_of_each_kind_go() {
        let s = Slot::new("units");
        let src = "crates/a/src/lib.rs";
        for (n, h) in [(1, 9), (2, 8), (3, 7), (4, 30)] {
            s.unit("a", "lib-a", n, src, h);
        }
        // 同じ名前でも、種類が違えば別に数える
        s.unit("a", "test-lib-a", 5, src, 40);
        s.unit("a", "test-lib-a", 6, src, 50);
        // 最近のものは、数によらず残す
        for n in 7..=9 {
            s.unit("b", "lib-b", n, src, n - 5);
        }
        for n in 0xa..=0xd {
            s.unit("syn", "lib-syn", n, "/home/.cargo/registry/src/syn/lib.rs", 90);
        }
        let got = s.sweep();
        assert_eq!(s.units(), ["a-2", "a-3", "a-5", "a-6", "b-7", "b-8", "b-9", "syn-a", "syn-b", "syn-c", "syn-d"]);
        assert_eq!((got.units, got.objects, got.incremental), (2, 0, 0));
        assert!(got.bytes >= 100_000, "{got:?}");
        // もう1度流しても、減らない
        assert!(!s.sweep().any());
    }

    #[test]
    fn a_build_script_is_left_alone() {
        let s = Slot::new("script");
        for n in 1..=4 {
            s.unit("a", "build-script-build-script-build", n, "build.rs", 90);
        }
        assert!(!s.sweep().any());
    }

    /// 途中のファイルと、差分の組み立ての控え
    #[test]
    fn old_objects_and_incremental_caches_go() {
        let s = Slot::new("inc");
        s.write("debug/deps/a-0000000000000001.x.rcgu.o", "x", 7);
        s.write("debug/deps/a-0000000000000002.x.rcgu.o", "x", 1);
        for n in 0..10 {
            s.write(&format!("debug/incremental/a-{n}/s-1/x.bin"), "x", 0);
            let at = SystemTime::now() - Duration::from_secs((20 + n) * 3600);
            for p in ["/s-1", ""] {
                let d = std::fs::File::open(s.at(&format!("debug/incremental/a-{n}{p}"))).unwrap();
                d.set_modified(at).unwrap();
            }
        }
        let got = s.sweep();
        assert_eq!((got.objects, got.incremental), (1, 2));
        assert!(s.at("debug/deps/a-0000000000000002.x.rcgu.o").exists());
        assert!(s.at("debug/incremental/a-7").exists() && !s.at("debug/incremental/a-8").exists());
    }

    /// 組み立てているあいだ・知らない並び・cargo の置き場でないもの・枠の外を指すリンクには、触らない
    #[test]
    fn nothing_goes_when_it_is_not_safe() {
        let s = Slot::new("safe");
        s.write("debug/deps/a-0000000000000001.x.rcgu.o", "x", 9);
        let build = std::fs::File::open(s.at("debug/.cargo-lock")).unwrap();
        build.lock().unwrap();
        assert!(!s.sweep().any());
        build.unlock().unwrap();
        for need in ["CACHEDIR.TAG", "debug/.cargo-lock", "debug/.fingerprint"] {
            let away = s.at("away");
            std::fs::rename(s.at(need), &away).unwrap();
            assert!(!s.sweep().any(), "{need}");
            std::fs::rename(&away, s.at(need)).unwrap();
        }
        let link = Slot::new("safe-link");
        std::fs::remove_dir_all(link.at("")).unwrap();
        std::os::unix::fs::symlink(s.at(""), link.0.join("target")).unwrap();
        assert!(!link.sweep().any());
        assert_eq!(s.sweep().objects, 1);
    }
}
