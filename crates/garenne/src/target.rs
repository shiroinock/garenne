//! 枠の cargo の置き場(`target`)を、小さく保つ。
//!
//! cargo は、依存や設定が変わって使わなくなった古い世代を消さない。同じ種類(部品・本体・試験ごと)の新しいものと、最近のものを
//! 残し、ほかを消す。直すたびに全部を消すと、次の組み立てが遅くなり、書き込みも増えるので、しない。消すのは、枠の中の部品の
//! ものだけで、外から取った依存は、1つの名前に使っている版がいくつもありうるので、触らない。
//!
//! 置き場の並びは cargo の約束ではない。知っている並び(1.99 まで)でなければ、何も消さない。

use crate::discard;
use crate::disk::Keep;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// 残す数と長さは [`Keep`]。`cargo check`・`cargo clippy`・`cargo build`(と `test`)・機能の組み合わせの違いは、同じ種類の別の世代に
// なり、並べて使う。cargo は使っただけでは時刻を進めないので、いま使っているかは分からない。差分の組み立ての控えは、部品・本体・試験の
// 見分けが付かない。だから、ふだんは多めに残す。新しく組み立てたものは、数によらず残す(ブランチを行き来しているかもしれない)

/// 1回で消したもの
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swept {
    /// 途中のファイル(`.o`)
    pub objects: usize,
    /// 組み立てたものの、古い世代
    pub units: usize,
    /// 差分の組み立ての控え
    pub incremental: usize,
    /// 空いた量
    pub bytes: u64,
    /// 消した世代と控えの、`target` からの場所。次のときに、また現れたか(消したせいで組み立て直したか)を数える
    pub gone: Vec<PathBuf>,
}

/// 片付けた記録の1行
#[derive(Debug, Serialize, Deserialize)]
struct Line {
    v: u32,
    at_ms: u64,
    took_ms: u64,
    slot: PathBuf,
    /// 前に消したもののうち、また組み立てられていた数。多ければ、消し方がきつすぎる
    back: usize,
    swept: Swept,
}

impl Swept {
    fn any(&self) -> bool {
        self.objects + self.units + self.incremental > 0
    }
}

/// 本体の枠 `slot` を片付けて、消したものがあれば `<data>/targets.jsonl` に1行残す。枠の置き場所の外(人のフォルダ)には触らない
pub fn tidy(slot: &Path, data: &Path, keep: Keep) {
    // 途中にリンクがあっても、本当の場所どうしで比べる
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let root = crate::worktree::root().ok().and_then(|r| real(&r));
    if !real(slot).zip(root).is_some_and(|(s, r)| s.starts_with(r)) {
        return;
    }
    let from = SystemTime::now();
    let file = data.join("targets.jsonl");
    let back = back(slot, &file);
    let swept = sweep(slot, from, keep, &|| building(slot));
    if !swept.any() && back == 0 {
        return;
    }
    let ms = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let took_ms = from.elapsed().unwrap_or_default().as_millis() as u64;
    let line = Line { v: 1, at_ms: ms(from), took_ms, slot: slot.into(), back, swept };
    let Ok(line) = serde_json::to_string(&line) else { return };
    let file = std::fs::OpenOptions::new().append(true).create(true).open(&file);
    let wrote = file.and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
    if let Err(e) = wrote {
        eprintln!("garenne: 片付けた記録を書けない: {e}");
    }
}

/// 枠 `slot` で前に消したもののうち、また現れたものの数
fn back(slot: &Path, file: &Path) -> usize {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines = text.lines().rev().filter_map(|l| serde_json::from_str::<Line>(l).ok());
    let last = lines.find(|l| l.slot == slot);
    last.map_or(0, |l| l.swept.gone.iter().filter(|p| slot.join("target").join(p).exists()).count())
}

/// 枠 `slot` の `target` から、`now` に古いとみなすものを消す。組み立てているあいだは、触らない
///
/// `busy` は、組み立てているか、組み立てたものを動かしているか。鍵を取ってから聞く(取ったあとは、cargo は始められない。先に聞くと、
/// 聞いてから取るまでに始まった試験が、これから動かすものを消しうる)
fn sweep(slot: &Path, now: SystemTime, keep: Keep, busy: &dyn Fn() -> bool) -> Swept {
    let target = slot.join("target");
    let mut got = Swept::default();
    // 枠の外を指すリンクや、cargo のものでない同じ名前のフォルダには、触らない
    if !real_dir(&target) || !target.join("CACHEDIR.TAG").is_file() {
        return got;
    }
    for profile in profiles(&target) {
        let known = ["deps", ".fingerprint"].iter().all(|d| real_dir(&profile.join(d)));
        if known
            && let Some(_held) = Held::take(&profile)
            && !busy()
        {
            sweep_profile(slot, &profile, now, keep, &mut got);
        }
    }
    got
}

/// 枠 `slot` の `target` で、組み立てているか、組み立てたものを動かしているものがあるか(cargo は、試験を流すあいだは鍵を放している)
fn building(slot: &Path) -> bool {
    // 確かめられなければ、動かしているとみなす
    let Ok(now) = crate::process::Now::look() else { return true };
    let real = std::fs::canonicalize(slot).unwrap_or_else(|_| slot.into());
    now.uses(&slot.join("target"))
        || now.all.iter().any(|p| {
            let tool = p.argv.first().and_then(|a| a.rsplit('/').next()).unwrap_or_default();
            let tool = ["cargo", "rustc", "rustdoc", "nix", "clippy"].iter().any(|t| tool.starts_with(t));
            let inside = p.cwd.as_ref().is_some_and(|d| d.starts_with(&real));
            // 枠の外から、枠のものを組み立てていることもある
            let aimed = || p.argv.iter().filter_map(|a| p.place(a)).any(|a| a.starts_with(&real));
            (tool && (inside || aimed())) || (inside && p.argv.iter().any(|a| a.contains("target/")))
        })
}

fn is_lock(p: &Path) -> bool {
    let name = file_name(p);
    name.starts_with(".cargo") && name.ends_with("lock")
}

/// `target/debug` と、`--target` を付けたときの `target/<環境>/debug` など
fn profiles(target: &Path) -> Vec<PathBuf> {
    let top = entries(target).into_iter().filter(|p| real_dir(p));
    top.flat_map(|p| entries(&p).into_iter().chain([p])).filter(|p| real_dir(p)).collect()
}

/// cargo が組み立てるあいだ掛ける鍵。取れたら、放すまで cargo は待つ
struct Held(Vec<std::fs::File>);

impl Held {
    fn take(profile: &Path) -> Option<Held> {
        // `.cargo-lock`(新しい版は `.cargo-build-lock` なども)。1つも無いか、1つでも取れなければ、触らない
        let locks: Vec<_> = entries(profile).into_iter().filter(|p| is_lock(p)).collect();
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

fn sweep_profile(slot: &Path, profile: &Path, now: SystemTime, keep: Keep, got: &mut Swept) {
    let old = |t: SystemTime| now.duration_since(t).is_ok_and(|d| d > keep.built);
    let mut by: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for p in entries(&profile.join("deps")) {
        // macOS の既定で、組み立てるたびに名前を変えて残る。行を引くのに使うだけなので、消しても組み立て直しは起きない。いまの
        // 実行ファイルが指すものは、差分の組み立ての控えと同じ実体(リンクが2つ以上)なので残す
        if file_name(&p).ends_with(".rcgu.o") && hash_of(&p).is_some() {
            let size = size(&p);
            if size > 0 && old(changed(&p)) && discard::file(&p).is_ok() {
                got.objects += 1;
                got.bytes += size;
            }
        } else if let Some(h) = hash_of(&p) {
            by.entry(h).or_default().push(p);
        }
    }
    let mut kinds: BTreeMap<(String, String), Vec<(SystemTime, PathBuf, Vec<PathBuf>)>> = BTreeMap::new();
    for f in entries(&profile.join(".fingerprint")) {
        let Some(hash) = hash_of(&f) else { continue };
        let (Some(kind), Some(files)) = (kind_of(&f), by.remove(&hash)) else { continue };
        let Some(files) = made(slot, files) else { continue };
        let name = file_name(&f).trim_end_matches(&hash).to_string();
        let stamp = f.join("invoked.timestamp");
        let at = changed(if stamp.exists() { &stamp } else { &f });
        kinds.entry((name, kind)).or_default().push((at, f, files));
    }
    for (_, f, files) in kinds.into_values().flat_map(|v| surplus(v, keep.units, old)) {
        // 記録から先に消す(途中で落ちても、cargo が「できている」と思い違えない)
        let sum: u64 = files.iter().chain([&f]).map(|p| size(p)).sum();
        if discard::unit(&slot.join("target"), &f).is_ok() {
            files.iter().for_each(|p| _ = discard::file(p));
            got.units += 1;
            got.bytes += sum;
            got.gone.extend(under(slot, &f));
        }
    }
    let mut kept: BTreeMap<String, Vec<(SystemTime, PathBuf, Vec<PathBuf>)>> = BTreeMap::new();
    let incremental = Some(profile.join("incremental")).filter(|p| real_dir(p));
    for p in incremental.iter().flat_map(|p| entries(p)) {
        let Some((name, _)) = file_name(&p).rsplit_once('-').map(|(a, b)| (a.to_string(), b)) else { continue };
        if !is_cache(&p) {
            continue;
        }
        let at = entries(&p).iter().chain([&p]).map(|x| changed(x)).max().unwrap_or(now);
        kept.entry(name).or_default().push((at, p, Vec::new()));
    }
    for (_, p, _) in kept.into_values().flat_map(|v| surplus(v, keep.incremental, old)) {
        let size = size(&p);
        if discard::unit(&slot.join("target"), &p).is_ok() {
            got.incremental += 1;
            got.bytes += size;
            got.gone.extend(under(slot, &p));
        }
    }
}

type Made = (SystemTime, PathBuf, Vec<PathBuf>);

/// 新しいほうから `keep` 個と、古くないものを除いた残り
fn surplus(mut all: Vec<Made>, keep: usize, old: impl Fn(SystemTime) -> bool) -> Vec<Made> {
    all.sort_by(|a, b| b.0.cmp(&a.0));
    all.into_iter().skip(keep).filter(|(at, ..)| old(*at)).collect()
}

/// リンクでない、本物のフォルダか(リンクの先は、枠の外かもしれない)
fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn under(slot: &Path, p: &Path) -> Option<PathBuf> {
    p.strip_prefix(slot.join("target")).ok().map(Into::into)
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

/// `files` のうち、cargo が作ったもの(`.d` と、そこに作ったと書いてあるもの)。枠の中の部品のものでなければ、None。
/// 同じ名前の形をしていても、ほかのもの(人が置いたログなど)は入れない
fn made(slot: &Path, files: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
    let d = files.iter().find(|p| ours(slot, p))?.clone();
    let text = std::fs::read_to_string(&d).ok()?;
    let line =
        |l: &str| Some(l.split_once(": ").map(|(a, _)| a).or(l.strip_suffix(':'))?.rsplit('/').next()?.to_string());
    let names: std::collections::BTreeSet<String> = text.lines().filter_map(line).collect();
    Some(files.into_iter().filter(|p| *p == d || names.contains(file_name(p))).collect())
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

/// 差分の組み立ての控えか:中が、`s-…` のフォルダと、その鍵のファイルだけ
fn is_cache(p: &Path) -> bool {
    let all = entries(p);
    let one = |p: &PathBuf| file_name(p).starts_with("s-") && (real_dir(p) || file_name(p).ends_with(".lock"));
    !all.is_empty() && all.iter().all(one)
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
    use std::time::Duration;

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
            self.write(
                &format!("debug/deps/{name}-{n:016x}.d"),
                &format!("/x/lib{name}-{n:016x}.rlib: {source} b.rs\n\n/x/{name}-{n:016x}.d: {source}\n"),
                hours,
            );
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
            v.iter()
                .map(|u| u.split_once('-').unwrap())
                .map(|(n, h)| format!("{n}-{}", h.trim_start_matches('0')))
                .collect()
        }

        fn sweep(&self) -> Swept {
            self.sweep_as(crate::disk::Level::Fine)
        }

        fn sweep_as(&self, level: crate::disk::Level) -> Swept {
            sweep(&self.0, SystemTime::now(), level.keep(), &|| false)
        }
    }

    /// 種類ごとに、新しい4世代と、最近のものを残す。外から取った依存と `build.rs` のものは、古くても残す
    #[test]
    fn old_generations_of_each_kind_go() {
        let s = Slot::new("units");
        let src = "crates/a/src/lib.rs";
        for (n, h) in [(1, 9), (2, 8), (3, 7), (4, 30), (0xe, 10), (0xf, 11)] {
            s.unit("a", "lib-a", n, src, h);
        }
        // 同じ名前でも、種類が違えば別に数える
        s.unit("a", "test-lib-a", 5, src, 40);
        s.unit("a", "test-lib-a", 6, src, 50);
        // 最近のものは、数によらず残す
        for (n, h) in [(0x11, 1), (0x12, 2), (0x13, 3), (0x14, 4), (0x15, 5)] {
            s.unit("b", "lib-b", n, src, h);
        }
        for n in 0x21..=0x25 {
            s.unit("syn", "lib-syn", n, "/home/.cargo/registry/src/syn/lib.rs", 90);
        }
        let got = s.sweep();
        assert_eq!(
            s.units(),
            [
                "a-1", "a-2", "a-3", "a-5", "a-6", "a-e", "b-11", "b-12", "b-13", "b-14", "b-15", "syn-21", "syn-22",
                "syn-23", "syn-24", "syn-25"
            ]
        );
        assert_eq!((got.units, got.objects, got.incremental), (2, 0, 0));
        assert!(got.bytes >= 100_000, "{got:?}");
        // もう1度流しても、減らない
        assert!(!s.sweep().any());
    }

    /// 前に消したものがまた現れたら、組み立て直しとして数える
    #[test]
    fn what_comes_back_is_counted() {
        let s = Slot::new("back");
        let file = s.0.join("targets.jsonl");
        for n in 1..=6 {
            s.unit("a", "lib-a", n, "a.rs", 10 + n);
        }
        let swept = s.sweep();
        assert_eq!(swept.gone.len(), 2);
        let line = Line { v: 1, at_ms: 1, took_ms: 1, slot: s.0.clone(), back: 0, swept };
        std::fs::write(&file, format!("{{broken\n{}\n", serde_json::to_string(&line).unwrap())).unwrap();
        assert_eq!(back(&s.0, &file), 0);
        s.unit("a", "lib-a", 6, "a.rs", 0);
        assert_eq!(back(&s.0, &file), 1);
        assert_eq!(back(Path::new("/other"), &file), 0);
    }

    #[test]
    fn a_build_script_is_left_alone() {
        let s = Slot::new("script");
        for n in 1..=6 {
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
        // いまの実行ファイルが指すものは、控えと同じ実体
        s.write("debug/deps/a-0000000000000003.x.rcgu.o", "x", 9);
        std::fs::hard_link(s.at("debug/deps/a-0000000000000003.x.rcgu.o"), s.at("debug/linked")).unwrap();
        s.write("aarch64-apple-darwin/debug/.cargo-lock", "", 0);
        s.write("aarch64-apple-darwin/debug/.fingerprint/x", "", 0);
        s.write("aarch64-apple-darwin/debug/deps/a-0000000000000004.x.rcgu.o", "x", 9);
        for n in 0..10 {
            s.write(&format!("debug/incremental/a-06gdfbme9qus{n}/s-1/x.bin"), "x", 0);
            let at = SystemTime::now() - Duration::from_secs((20 + n) * 3600);
            for p in ["/s-1", ""] {
                let d = std::fs::File::open(s.at(&format!("debug/incremental/a-06gdfbme9qus{n}{p}"))).unwrap();
                d.set_modified(at).unwrap();
            }
        }
        let got = s.sweep();
        assert_eq!((got.objects, got.incremental), (2, 2));
        assert!([2, 3].iter().all(|n| s.at(&format!("debug/deps/a-000000000000000{n}.x.rcgu.o")).exists()));
        assert!(
            s.at("debug/incremental/a-06gdfbme9qus7").exists() && !s.at("debug/incremental/a-06gdfbme9qus8").exists()
        );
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
        // `target` は本物で、中がリンク
        for inner in ["debug", "debug/deps", "debug/.fingerprint"] {
            let link = Slot::new("safe-inner");
            let _ = std::fs::remove_dir_all(link.at(inner));
            std::os::unix::fs::symlink(s.at(inner), link.at(inner)).unwrap();
            assert!(!link.sweep().any(), "{inner}");
        }
        assert_eq!(s.sweep().objects, 1);
    }

    /// 線を越えたときは、残す世代が減る
    #[test]
    fn a_tight_disk_keeps_less() {
        use crate::disk::Level;
        let s = Slot::new("tight");
        for n in 1..=5 {
            s.unit("a", "lib-a", n, "src/lib.rs", 10 * n);
        }
        let left = |s: &Slot| std::fs::read_dir(s.at("debug/.fingerprint")).unwrap().count();
        assert!(s.sweep().any() && left(&s) == 4);
        s.sweep_as(Level::Over);
        assert_eq!(left(&s), 2);
        s.sweep_as(Level::Low);
        assert_eq!(left(&s), 1);
    }

    /// 動かしているかは、cargo の鍵を取ってから見る。動かしていれば、何も消さない
    #[test]
    fn use_is_checked_while_cargo_is_locked_out() {
        let s = Slot::new("order");
        for n in 1..=5 {
            s.unit("a", "lib-a", n, "src/lib.rs", 10 * n);
        }
        let asked = std::cell::Cell::new(0);
        let busy = || {
            asked.set(asked.get() + 1);
            let lock = std::fs::File::open(s.at("debug/.cargo-lock")).unwrap();
            assert!(lock.try_lock().is_err(), "鍵を取る前に見ている");
            true
        };
        assert!(!sweep(&s.0, SystemTime::now(), crate::disk::Level::Low.keep(), &busy).any());
        assert!(asked.get() > 0 && s.units().len() == 5);
    }

    /// 枠の外の、別の名前のリンクから動かしている実行ファイルも、動かしているとみなす
    #[test]
    fn a_program_started_through_a_link_counts_as_running() {
        let s = Slot::new("link");
        let slot = std::fs::canonicalize(&s.0).unwrap();
        let exe = slot.join("target/debug/tool");
        crate::process::tests::copy_exe(&std::env::current_exe().unwrap(), &exe);
        let link = std::env::temp_dir().join(format!("garenne-link-tool-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        assert!(!building(&slot));
        let kid = crate::process::tests::Kid::waiting(&link, &[]);
        let running = building(&slot);
        drop(kid);
        std::fs::remove_file(&link).unwrap();
        assert!(running, "動かしているのに、気付かない");
    }

    /// cargo が作ったと書いていないものは、名前の形が同じでも残す
    #[test]
    fn files_cargo_did_not_make_are_kept() {
        let s = Slot::new("foreign");
        for n in 1..=5 {
            s.unit("a", "lib-a", n, "src/lib.rs", 10 * n);
        }
        let mine = ["a-0000000000000005.log", "a-0000000000000005", "liba-0000000000000005.rlib.bak", "notes.o"];
        mine.iter().for_each(|f| s.write(&format!("debug/deps/{f}"), "x", 100));
        assert!(s.sweep().any());
        assert!(!s.at("debug/deps/liba-0000000000000005.rlib").exists());
        let left: Vec<_> = mine.iter().filter(|f| s.at(&format!("debug/deps/{f}")).exists()).collect();
        assert_eq!(left.len(), mine.len(), "cargo の作っていないものを消した: 残り {left:?}");
    }

    /// 枠の外から、枠のものを組み立てている cargo も数える
    #[test]
    fn a_cargo_started_outside_the_slot_counts() {
        let s = Slot::new("outside");
        std::fs::write(s.0.join("Cargo.toml"), "").unwrap();
        let link = std::env::temp_dir().join(format!("garenne-outside-{}", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&s.0, &link).unwrap();
        assert!(!building(&s.0));
        let arg = format!("--manifest-path={}", link.join("Cargo.toml").display());
        let kid = crate::process::tests::Kid::named("cargo", &arg);
        let running = building(&s.0);
        drop(kid);
        std::fs::remove_file(&link).unwrap();
        assert!(running, "外からの cargo に気付かない");
    }

    /// 名前の形が控えと同じでも、中が cargo の作る形でなければ残す
    #[test]
    fn a_folder_named_like_cargos_is_kept() {
        let s = Slot::new("named");
        let age = |p: &str| {
            let at = SystemTime::now() - Duration::from_secs(90 * 3600);
            std::fs::File::open(s.at(p)).unwrap().set_modified(at).unwrap();
        };
        for n in ["1", "2", "3"] {
            s.write(&format!("debug/incremental/a-06gdfbme9qus{n}/s-1/x.bin"), "x", 90);
            age(&format!("debug/incremental/a-06gdfbme9qus{n}/s-1"));
            age(&format!("debug/incremental/a-06gdfbme9qus{n}"));
        }
        for d in ["a-experiment1/notes.md", "a-experiment2/s-1/x.bin", "a-experiment2/notes.md"] {
            s.write(&format!("debug/incremental/{d}"), "x", 90);
        }
        ["a-experiment1", "a-experiment2/s-1", "a-experiment2"]
            .iter()
            .for_each(|d| age(&format!("debug/incremental/{d}")));
        assert_eq!(s.sweep_as(crate::disk::Level::Low).incremental, 2);
        let kept = ["1", "2"].map(|n| s.at(&format!("debug/incremental/a-experiment{n}/notes.md")).exists());
        assert_eq!(kept, [true; 2], "人のフォルダを、控えとして消した");
    }
}
