//! 人が手で作る設定(Apple の鍵・1Password のアイテム・設定のファイルなど)の一覧と、使わなくなったときの片付け方。
//!
//! 一覧は、それを使う機能のコードの隣に書き(`push::setup` など)、`FEATURES` に並べる。用意の手順(`docs/setup/<機能>.md`)・
//! `garenne doctor`・`garenne setup` は、どれもここから出す。使っているかと、どこまで片付けたかは `<データの置き場>/setup.json` に
//! 残す。一覧も写しておくので、機能のコードが先に消えても、残った設定は出続ける。鍵や番号の値は、一覧にも記録にも入れない。

use crate::store::now_ms;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const DAY: u64 = 24 * 3600 * 1000;
/// 使わなくなってから、窓口に知らせるまで(用意の途中や、しばらく止めているだけのときに知らせない)
const GRACE: u64 = 3 * DAY;
/// 試験で、知らせるまでを替える(ミリ秒)
const GRACE_ENV: &str = "GARENNE_SETUP_GRACE_MS";

/// 人にしか片付けられないもの
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Made {
    /// 済んだ印を付けるときの名前
    pub key: String,
    pub what: String,
    pub place: String,
    /// 片付け方
    pub undo: String,
}

/// 用意の手順の1つ
pub struct Step {
    /// ここで作るもの(`Made` の名前か、設定のファイルの名前)
    pub makes: &'static [&'static str],
    /// Markdown
    pub how: &'static str,
}

/// 1つの機能のために、人が作るもの
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Feature {
    pub id: String,
    pub name: String,
    /// `$XDG_CONFIG_HOME/garenne/` に置くファイル。どれか1つでも無ければ、機能は動かない
    pub files: Vec<String>,
    /// 一緒に消す、データの置き場の記録
    pub data: Vec<String>,
    /// 片付ける順
    pub made: Vec<Made>,
    /// 設定のファイルにほかの設定も入っているときの、手での外し方(無ければ、ファイルごと消してよい)
    #[serde(default)]
    pub by_hand: Option<String>,
}

/// 一覧の1行
pub fn made(key: &str, what: &str, place: &str, undo: &str) -> Made {
    Made { key: key.into(), what: what.into(), place: place.into(), undo: undo.into() }
}

struct Known {
    feature: fn() -> Feature,
    /// `docs/setup/` に書き出す(試験がする)
    #[cfg_attr(not(test), expect(dead_code))]
    steps: &'static [Step],
    /// 設定はあるのに、使っていないわけ
    unused: fn(&Path, &Rec, u64) -> Option<String>,
    /// 設定のファイル1つに、この機能のことが書いてあるか(読めない形なら None)
    about: fn(&str) -> Option<bool>,
    /// 設定のファイル1つに書いてある、ほかに作ったものの場所(鍵や番号の値は返さない)
    places: fn(&str) -> Vec<String>,
}

/// 機能のコードを消すときは、先に `garenne setup` で残りを片付けてもらい、`docs/setup/` の手順と一緒に消す
const FEATURES: &[Known] = &[
    Known {
        feature: crate::push::setup,
        steps: crate::push::STEPS,
        unused: crate::push::unused,
        about: |_| Some(true),
        places: crate::push::places,
    },
    Known {
        feature: crate::far::setup,
        steps: crate::far::STEPS,
        // 使ったかは残していないので、設定を外したときだけ出す
        unused: |_, _, _| None,
        about: |t| Some(!crate::places::over_ssh(t)?.is_empty()),
        places: crate::far::places,
    },
    Known {
        feature: crate::terms::setup,
        steps: crate::terms::STEPS,
        // 質問のたびに使うので、設定を外したときだけ出す
        unused: |_, _, _| None,
        about: |_| Some(true),
        places: crate::terms::places,
    },
    Known {
        feature: crate::environment::setup,
        steps: crate::environment::STEPS,
        // 使ったかは残していないので、設定を外したときだけ出す
        unused: |_, _, _| None,
        about: crate::environment::about,
        places: crate::environment::made_for,
    },
];

/// 1つの機能の、使っている様子と、片付けたところ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Rec {
    feature: Feature,
    /// 初めて見た時刻
    pub first_ms: u64,
    /// 最後に働いた時刻
    #[serde(default)]
    pub used_ms: Option<u64>,
    /// 続けて鍵を読めないあいだの、初めと最後の時刻(読めたら消す)
    #[serde(default)]
    pub bad_ms: Option<(u64, u64)>,
    /// 設定を外してある
    #[serde(default)]
    off: bool,
    /// 設定のファイルに書いてあった場所
    #[serde(default)]
    places: Vec<String>,
    /// 使わなくなったと分かった時刻
    #[serde(default)]
    unused_ms: Option<u64>,
    /// 窓口に知らせた
    #[serde(default)]
    told: bool,
    /// 片付けた時刻
    #[serde(default)]
    done: BTreeMap<String, u64>,
    /// 止めているが、のちに使うので残すと人が決めたわけ
    #[serde(default)]
    kept: Option<String>,
}

type Book = BTreeMap<String, Rec>;

/// ファイルの形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Book>(0)
}

/// 使っていないのに残っている設定
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Unused {
    pub id: String,
    pub name: String,
    pub why: String,
    /// この Mac に残っている、設定のファイルと記録
    pub files: Vec<PathBuf>,
    /// 人が片付けるもの(順番どおり。済んだものは入れない)
    pub left: Vec<Made>,
    /// 設定の、手での外し方(無ければ `garenne setup remove` で消す)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<String>,
    /// 設定のファイルに書いてあった、ほかに作ったものの場所(ファイルを消したあとも、片付ける相手が分かるように)
    pub places: Vec<String>,
    /// 残すと人が決めたわけ(片付けるものとしては数えず、窓口にも知らせない)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

fn path(data: &Path) -> PathBuf {
    data.join("setup.json")
}

fn read(data: &Path) -> Result<Book> {
    let Some(b) = crate::store::read_only(&path(data))? else { return Ok(Book::new()) };
    serde_json::from_slice(&b).context("手で作った設定の記録(setup.json)を読めない")
}

/// 記録を書き換える。本体と CLI の両方が書くので、1つずつにする
fn edit<T>(data: &Path, f: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
    use std::os::fd::AsRawFd;
    let lock = std::fs::File::create(data.join("setup.lock")).context("手で作った設定の記録を書けない")?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error()).context("手で作った設定の記録を書けない");
    }
    let before = read(data)?;
    let mut book = before.clone();
    let got = f(&mut book)?;
    if book != before {
        let tmp = data.join("setup.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&book)?)?;
        std::fs::File::open(&tmp)?.sync_all()?;
        crate::discard::swap(&tmp, &path(data)).context("手で作った設定の記録を書けない")?;
    }
    Ok(got)
}

/// ファイルの場所の形か。鍵やトークンを書き間違えて入れていることがあるので、控える前に見る
pub fn is_path(s: &str) -> bool {
    (s.starts_with('/') || s.starts_with("~/")) && s.len() <= 300 && !s.contains(|c: char| c.is_control())
}

/// 残っている設定のファイル。`on` は、さっきまで使っていたか。名前を変えて外したもの(`push.toml.off` など)も数える
fn files(config: Option<&Path>, f: &Feature, on: bool) -> Result<Vec<PathBuf>> {
    let Some(dir) = config else { return Ok(Vec::new()) };
    let all = match std::fs::read_dir(dir) {
        Ok(d) => d,
        // リンクの先に届かないだけなら(外したディスクなど)、設定を外したとは言わない
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && !dir.ancestors().any(|a| a.symlink_metadata().is_ok_and(|m| m.is_symlink()) && !a.exists()) =>
        {
            return Ok(Vec::new());
        }
        Err(e) => return Err(e).with_context(|| format!("{} を読めない", dir.display())),
    };
    let mut out = Vec::new();
    for e in all {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        // `push.toml` は `push.toml.off` に当たり、`push.tomlx` には当たらない
        let ours = |f: &String| {
            // 大文字と小文字を区別しないボリュームでは、違う書き方でも本体が読む
            name.to_ascii_lowercase()
                .strip_prefix(f.as_str())
                .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        };
        if !f.files.iter().any(ours) || e.file_type()?.is_dir() {
            continue;
        }
        // 手で直すファイルの控え(`places.toml.bak` など)は、本体が読まないので数えない
        if f.by_hand.is_some() && !f.files.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            continue;
        }
        // ほかの機能の設定だけが書いてあるものは、数えない。書き間違えていて分からなければ、さっきまでと同じとみなす
        let about = FEATURES.iter().find(|k| (k.feature)().id == f.id).map(|k| k.about);
        let ours = match (about, std::fs::read_to_string(e.path())) {
            (Some(about), Ok(t)) => about(&t).unwrap_or(on),
            // 機能のコードが無くなると、中身を見分けられない。ほかの設定も入っているファイルは、人に任せる
            (None, _) if f.by_hand.is_some() => false,
            (Some(_), Err(_)) if f.by_hand.is_some() => on,
            _ => true,
        };
        if ours {
            out.push(e.path());
        }
    }
    out.sort();
    Ok(out)
}

/// 残っている、データの置き場の記録(書いている途中で落ちて残った `.tmp` も)
fn records(data: &Path, f: &Feature) -> Vec<PathBuf> {
    let names = f.data.iter().filter(|n| !n.contains('/')).flat_map(|n| [n.clone(), format!("{n}.tmp")]);
    names.map(|n| data.join(n)).filter(|p| p.exists()).collect()
}

/// いまの様子に合わせ、使っていないものを返す。片付け終えたものは、記録から消す
fn refresh(book: &mut Book, config: Option<&Path>, data: &Path, now: u64) -> Result<Vec<Unused>> {
    let known: BTreeMap<String, (&Known, Feature)> =
        FEATURES.iter().map(|k| (k, (k.feature)())).map(|(k, f)| (f.id.clone(), (k, f))).collect();
    let mut out = Vec::new();
    let ids: BTreeSet<String> = known.keys().chain(book.keys()).cloned().collect();
    for id in ids {
        let k = known.get(&id);
        let Some(feature) = k.map(|(_, f)| f.clone()).or_else(|| Some(book.get(&id)?.feature.clone())) else {
            continue;
        };
        let files = files(config, &feature, book.get(&id).is_some_and(|r| !r.off))?;
        if files.is_empty() && !book.contains_key(&id) {
            continue;
        }
        let rec = book.entry(id.clone()).or_insert_with(|| Rec {
            feature: feature.clone(),
            first_ms: now,
            used_ms: None,
            bad_ms: None,
            off: false,
            places: Vec::new(),
            unused_ms: None,
            told: false,
            done: BTreeMap::new(),
            kept: None,
        });
        rec.feature = feature;
        let there = |f: &&String| files.iter().any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(f)));
        let missing = rec.feature.files.iter().find(|f| !there(f)).cloned();
        let on = missing.is_none();
        if on && rec.off {
            // また使い始めた。前に使っていたころの時刻と、片付けた印・残す印は、当てにならない
            (rec.first_ms, rec.used_ms, rec.bad_ms, rec.unused_ms) = (now, None, None, None);
            (rec.told, rec.kept) = (false, None);
            rec.done.clear();
        }
        rec.off = !on;
        // 替えた場所も足していく。前の場所に作ったものも、片付けるまでは残っている
        for p in files.iter().filter_map(|p| std::fs::read_to_string(p).ok()) {
            for place in k.map(|(k, _)| (k.places)(&p)).unwrap_or_default() {
                if !rec.places.contains(&place) && !crate::far::has_secret(place.as_bytes()) {
                    rec.places.push(place);
                }
            }
        }
        let why = match k {
            None => Some("この版の garenne には、もう無い機能".into()),
            Some(_) if !on => Some(format!("設定({})を外してある", missing.unwrap_or_default())),
            Some((k, _)) => (k.unused)(data, rec, now),
        };
        let Some(why) = why else {
            (rec.unused_ms, rec.told, rec.kept) = (None, false, None);
            continue;
        };
        rec.unused_ms.get_or_insert(now);
        let left: Vec<Made> = rec.feature.made.iter().filter(|m| !rec.done.contains_key(&m.key)).cloned().collect();
        let files: Vec<PathBuf> = files.into_iter().chain(records(data, &rec.feature)).collect();
        if files.is_empty() && left.is_empty() {
            book.remove(&id);
            continue;
        }
        out.push(Unused {
            id,
            name: rec.feature.name.clone(),
            why,
            files,
            left,
            by_hand: rec.feature.by_hand.clone(),
            places: rec.places.clone(),
            kept: rec.kept.clone(),
        });
    }
    Ok(out)
}

/// 使っていないのに残っている設定(見るだけで、何も書かない)
pub fn look(data: &Path) -> Result<Vec<Unused>> {
    refresh(&mut read(data)?, crate::config_dir().as_deref(), data, now_ms())
}

/// 本体が、ときどき見て記録する。返すのは、窓口にまだ知らせていないもの
pub fn watch(data: &Path) -> Result<Vec<Unused>> {
    let grace = std::env::var(GRACE_ENV).ok().and_then(|v| v.parse().ok()).unwrap_or(GRACE);
    let now = now_ms();
    edit(data, |book| {
        let mut all = refresh(book, crate::config_dir().as_deref(), data, now)?;
        all.retain(|u| {
            u.kept.is_none()
                && book
                    .get(&u.id)
                    .is_some_and(|r| !r.told && r.unused_ms.is_some_and(|t| now.saturating_sub(t) >= grace))
        });
        Ok(all)
    })
}

/// 窓口に知らせ終えた
pub fn told(data: &Path, id: &str) -> Result<()> {
    edit(data, |book| {
        // 知らせるあいだに、また使い始めたか、片付け終えたなら、書かない
        if let Some(r) = book.get_mut(id).filter(|r| r.unused_ms.is_some()) {
            r.told = true;
        }
        Ok(())
    })
}

/// 機能が働いたか、鍵を読めたかを残す(まだ見ていない設定なら、何もしない)。書けなくても、機能は止めない
pub fn note(data: &Path, id: &str, f: impl FnOnce(&mut Rec)) {
    let r = edit(data, |book| {
        if let Some(r) = book.get_mut(id) {
            f(r);
        }
        Ok(())
    });
    if let Err(e) = r {
        eprintln!("garenne: {e:#}");
    }
}

/// `garenne setup`:手で作った設定と、その様子。本体が止まっているか前の版でも、見せたあとに外された設定を追えるように、書いておく
pub fn list(data: &Path) -> Result<String> {
    let see = |book: &mut Book| {
        let unused = refresh(book, crate::config_dir().as_deref(), data, now_ms())?;
        Ok((book.clone(), unused))
    };
    let (book, unused) = if data.is_dir() { edit(data, see)? } else { see(&mut read(data)?)? };
    let mut out = String::new();
    for r in book.values().filter(|r| !unused.iter().any(|u| u.id == r.feature.id)) {
        let f = &r.feature;
        let how = f.by_hand.clone().unwrap_or_else(|| format!("garenne setup remove {}(消すものを見せるだけ)", f.id));
        out += &format!("{}({}): 設定してある\n  やめるなら: {how}\n", f.name, f.id);
    }
    for u in &unused {
        out += &(lines(u).join("\n") + "\n");
    }
    Ok(if out.is_empty() { "手で作った設定は無い\n".into() } else { out })
}

/// 使っていない設定1つの、残りと片付け方
pub fn lines(u: &Unused) -> Vec<String> {
    if let Some(k) = &u.kept {
        // 残すと決めたものの片付け方は、片付けると決めてから見せる
        return vec![
            format!("{}({}): 止めているが、残す({k})", u.name, u.id),
            format!("  やめるなら: garenne setup drop {}", u.id),
        ];
    }
    let mut out = vec![format!("{}({}): {}", u.name, u.id, u.why)];
    if !u.files.is_empty() {
        out.push("  この Mac のファイル:".into());
        out.extend(u.files.iter().map(|p| format!("    {}", p.display())));
        out.push(match &u.by_hand {
            Some(how) => format!("    片付けるなら: {how}"),
            None => format!("    片付けるなら: garenne setup remove {}(消すものを見せるだけ。--yes で消す)", u.id),
        });
    }
    if !u.left.is_empty() && !u.places.is_empty() {
        out.push("  設定に書いてあった場所(片付ける相手は、ここから分かる):".into());
        out.extend(u.places.iter().map(|p| format!("    {p}")));
    }
    if !u.left.is_empty() {
        out.push("  人が片付けるもの(この順に):".into());
        for m in &u.left {
            out.push(format!("    {}(場所: {})", m.what, m.place));
            out.push(format!("      {}", m.undo));
            out.push(format!("      済んだら: garenne setup done {} {}", u.id, m.key));
        }
    }
    out
}

/// `garenne setup remove`:この Mac の設定のファイルと記録を消す。`yes` でなければ、消すものを見せるだけ
pub fn remove(data: &Path, id: &str, yes: bool) -> Result<String> {
    let config = crate::config_dir();
    let run = |book: &mut Book| {
        refresh(book, config.as_deref(), data, now_ms())?;
        let f = book.get(id).with_context(|| format!("{id} という設定は無い(`garenne setup` で見る)"))?.feature.clone();
        if let Some(how) = &f.by_hand {
            bail!("ほかの設定も入っているので、garenne からは消さない。{how}");
        }
        // 使っているかを決める始めの1つから消す(途中でしくじっても、機能は止まっている)
        let mut all = files(config.as_deref(), &f, true)?;
        let main = f.files.first().cloned().unwrap_or_default();
        all.sort_by_key(|p| p.file_name().is_none_or(|n| !n.eq_ignore_ascii_case(&main)));
        all.extend(records(data, &f));
        let names: String = all.iter().map(|p| format!("  {}\n", p.display())).collect();
        if !yes {
            return Ok(if all.is_empty() {
                "この Mac には、消すものが無い\n".into()
            } else {
                format!("消すもの(まだ消していない):\n{names}消すなら: garenne setup remove {id} --yes\n")
            });
        }
        for p in &all {
            crate::discard::file(p).with_context(|| format!("{} を消せない", p.display()))?;
        }
        let rest = refresh(book, config.as_deref(), data, now_ms())?;
        let rest: Vec<String> = rest.iter().filter(|u| u.id == id).flat_map(lines).map(|l| l + "\n").collect();
        Ok(format!("消した:\n{names}{}", rest.concat()))
    };
    if !yes {
        return run(&mut read(data)?);
    }
    // 消している途中で落ちても、人が片付けるものの一覧を失わないように、先に記録だけを書く
    edit(data, |book| {
        refresh(book, config.as_deref(), data, now_ms())?;
        // 片付けると決めたので、残す印は外す(garenne から消せないものは、このあと断るので、そのまま)
        if let Some(r) = book.get_mut(id).filter(|r| r.feature.by_hand.is_none()) {
            r.kept = None;
        }
        Ok(())
    })?;
    edit(data, run)
}

/// `garenne setup keep` と `drop`:止めているが残す、という人の決めごとを書く(`why`)か、外す(None)。また使い始めたら、自分で外れる
pub fn keep(data: &Path, id: &str, why: Option<&str>) -> Result<String> {
    let why = why.map(|w| crate::question::one_line(w, "残すわけ")).transpose()?;
    let config = crate::config_dir();
    edit(data, |book| {
        let now = now_ms();
        let unused = refresh(book, config.as_deref(), data, now)?;
        if !unused.iter().any(|u| u.id == id) {
            bail!("{id} は、使っているか、無い(`garenne setup` で見る)");
        }
        if let Some(r) = book.get_mut(id) {
            r.kept = why;
        }
        let all = refresh(book, config.as_deref(), data, now)?;
        Ok(all.iter().filter(|u| u.id == id).flat_map(lines).map(|l| l + "\n").collect())
    })
}

/// `garenne setup done`:人が片付けたものに、済んだ印を付ける
pub fn done(data: &Path, id: &str, key: &str) -> Result<String> {
    let config = crate::config_dir();
    edit(data, |book| {
        let now = now_ms();
        refresh(book, config.as_deref(), data, now)?;
        let r = book.get_mut(id).with_context(|| format!("{id} という設定は無い(`garenne setup` で見る)"))?;
        let Some(m) = r.feature.made.iter().find(|m| m.key == key) else {
            let keys: Vec<&str> = r.feature.made.iter().map(|m| m.key.as_str()).collect();
            bail!("{key} というものは無い({} のどれか)", keys.join("・"));
        };
        if !files(config.as_deref(), &r.feature, !r.off)?.is_empty() {
            let how = r.feature.by_hand.clone().unwrap_or_else(|| format!("`garenne setup remove {id}`"));
            bail!("先に、この Mac の設定を片付ける({how})");
        }
        // 順番を守る(鍵を無効にする前に、鍵の写しを消したことにしない、など)
        if let Some(first) = r.feature.made.iter().take_while(|m| m.key != key).find(|m| !r.done.contains_key(&m.key)) {
            bail!("先に「{}」を片付ける(`garenne setup done {id} {}`)", first.what, first.key);
        }
        let said = format!("片付けた: {}\n", m.what);
        r.done.insert(key.into(), now);
        let rest = refresh(book, config.as_deref(), data, now)?;
        Ok(match rest.iter().find(|u| u.id == id) {
            Some(u) => format!("{said}残り:\n{}\n", lines(u).join("\n")),
            None => format!("{said}全部片付いた\n"),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(k: &Known) -> String {
        let f = (k.feature)();
        let mut out = format!(
            "<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->\n\n# {}の用意と片付け\n\n## 用意\n\n",
            f.name
        );
        for (i, s) in k.steps.iter().enumerate() {
            out += &format!("{}. {}\n", i + 1, s.how.trim().replace('\n', "\n   ").replace("\n   \n", "\n\n"));
        }
        out += &format!(
            "\n## 片付け\n\n設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、\
             `garenne setup keep {0} \"<わけ>\"` で、残すと書いておく。\n\n1. {1}\n",
            f.id,
            f.by_hand.clone().unwrap_or_else(|| format!(
                "`garenne setup remove {}` で、この Mac から消すもの({})を見て、`--yes` を付けて消す。",
                f.id,
                f.files.iter().chain(&f.data).map(|n| format!("`{n}`")).collect::<Vec<_>>().join("・")
            ))
        );
        for (i, m) in f.made.iter().enumerate() {
            out += &format!(
                "{}. **{}**({}):{} 済んだら `garenne setup done {} {}`。\n",
                i + 2,
                m.what,
                m.place,
                m.undo,
                f.id,
                m.key
            );
        }
        out
    }

    /// 用意の手順は、片付け方の一覧と同じ所から書き出す
    #[test]
    fn setup_docs_follow_the_schema() {
        let mut names = BTreeSet::new();
        for k in FEATURES {
            let f = (k.feature)();
            let made: BTreeSet<&str> = k.steps.iter().flat_map(|s| s.makes).copied().collect();
            let listed: BTreeSet<&str> = f.made.iter().map(|m| &m.key).chain(&f.files).map(String::as_str).collect();
            assert_eq!(made, listed, "用意の手順で作るものと、片付け方の一覧が合わない");
            crate::screen::check_file(&format!("docs/setup/{}.md", f.id), &doc(k));
            names.insert(format!("{}.md", f.id));
        }
        let dir = format!("{}/../../docs/setup", env!("CARGO_MANIFEST_DIR"));
        // 最後の機能を消したあとは、フォルダごと無い
        for e in std::fs::read_dir(dir).into_iter().flatten() {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                names.contains(&name),
                "docs/setup/{name} の機能が、コードに無い。機能を消すなら、先に、使っている Mac で `garenne setup` を流し、\
                 手で作った設定が残っていれば片付けてもらう。そのあと、このファイルも消す"
            );
        }
    }

    fn dirs() -> (tempdir::Dir, PathBuf, PathBuf) {
        let t = tempdir::Dir::new();
        let (c, d) = (t.0.join("config"), t.0.join("data"));
        std::fs::create_dir_all(&c).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        (t, c, d)
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                let n: String = crate::phone::random::<8>().unwrap().iter().map(|b| format!("{b:02x}")).collect();
                let p = std::env::temp_dir().join(format!("garenne-setup-{n}"));
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn pair(data: &Path) {
        let line = r#"{"v":1,"at_ms":1,"t":"joined","device":{"id":"d1","name":"n","node":"x","hash":"h"}}"#;
        std::fs::write(data.join("phone.jsonl"), format!("{line}\n")).unwrap();
    }

    /// 設定のフォルダから読むもののうち、人の好みを書くだけのもの(外に作るものは無く、消せば既定に戻る)
    const PLAIN: [&str; 11] = [
        "cloud.toml",
        "disk.toml",
        "merge.toml",
        "policy.toml",
        "profiles.toml",
        "queue.toml",
        "routines",
        "runs.toml",
        "scope.toml",
        "tickets.toml",
        "workflows",
    ];

    /// 設定のフォルダから読むファイルは、どれも、上の「好みを書くだけのもの」か、片付け方の一覧(`FEATURES`)のどちらかに入っている。
    /// 設定のファイルを使わずに外のものを要る機能は、見つけられない
    #[test]
    fn every_setting_is_either_plain_or_listed() {
        let mut read = BTreeSet::new();
        let mut dirs = vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    dirs.push(e);
                    continue;
                }
                let text = std::fs::read_to_string(&e).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap();
                // lib.rs は、フォルダそのものを決めるところ
                if e.ends_with("setup.rs") || e.ends_with("lib.rs") || !code.contains("config_dir()") {
                    continue;
                }
                for l in code.lines() {
                    // データの置き場の記録は、設定ではない
                    let names = l.split(".join(\"").skip(1).filter_map(|r| r.split_once('"').map(|(n, _)| n));
                    let names =
                        names.filter(|n| l.contains("config_dir()") || (n.contains('.') && !l.contains("data")));
                    read.extend(names.map(String::from));
                }
            }
        }
        // Xcode の版を読むところ
        read.remove("version.plist");
        let listed = FEATURES.iter().flat_map(|k| (k.feature)().files);
        let known: BTreeSet<String> = PLAIN.iter().map(|s| s.to_string()).chain(listed).collect();
        assert_eq!(
            read, known,
            "設定のフォルダから読むものが増えたか減った。人が外に作るもの(鍵・アイテムなど)が要るなら、片付け方の一覧を書いて FEATURES に足す。\
             好みを書くだけなら、PLAIN に足す"
        );
    }

    /// 使っているあいだは出ず、使わなくなったわけのどれかで出る
    #[test]
    fn a_setup_is_unused_only_for_a_reason() {
        let (_t, c, d) = dirs();
        let mut book = Book::new();
        let mut why = |now: u64, f: &dyn Fn(&mut Rec)| {
            book.values_mut().for_each(f);
            refresh(&mut book, Some(&c), &d, now).unwrap().pop().map(|u| u.why)
        };
        let day = DAY;
        assert_eq!(why(day, &|_| {}), None, "何も作っていない");
        std::fs::write(c.join("push.toml"), "").unwrap();
        std::fs::write(c.join("push.env.tpl"), "").unwrap();
        std::fs::write(c.join("push.tomlx"), "").unwrap();
        assert!(why(day, &|_| {}).unwrap().contains("登録"));
        pair(&d);
        assert_eq!(why(day, &|_| {}), None);
        assert!(why(32 * day, &|_| {}).unwrap().contains("30 日"));
        assert_eq!(why(32 * day, &|r| r.used_ms = Some(31 * day)), None);
        assert_eq!(why(33 * day, &|r| r.bad_ms = Some((32 * day, 32 * day + 1))), None, "1度しくじっただけ");
        assert!(why(33 * day, &|r| r.bad_ms = Some((32 * day, 33 * day))).unwrap().contains("鍵"));
        std::fs::write(d.join("push.stopped"), "told\n").unwrap();
        assert!(
            why(33 * day, &|r| r.bad_ms = Some((32 * day, 32 * day))).unwrap().contains("鍵"),
            "もう呼ばないので、やり直さない"
        );
        assert_eq!(why(33 * day, &|r| r.bad_ms = None), None);
        // 登録の記録が読めなければ、登録が無いとは言わない
        std::fs::write(d.join("phone.jsonl"), "{\"v\":9}\n").unwrap();
        assert_eq!(why(33 * day, &|_| {}), None);
        std::fs::rename(c.join("push.env.tpl"), c.join("push.env.tpl.off")).unwrap();
        assert!(why(33 * day, &|_| {}).unwrap().contains("push.env.tpl"), "どれか1つでも無ければ動かない");
        std::fs::rename(c.join("push.env.tpl.off"), c.join("push.env.tpl")).unwrap();
        std::fs::rename(c.join("push.toml"), c.join("push.toml.off")).unwrap();
        assert!(why(33 * day, &|_| {}).unwrap().contains("外して"));
        let u = refresh(&mut book, Some(&c), &d, 33 * day).unwrap().pop().unwrap();
        assert_eq!(u.files, [c.join("push.env.tpl"), c.join("push.toml.off"), d.join("push.stopped")]);
        // 長く止めてから戻したら、使い始めたばかりとして数え直し、残す印も外れる
        std::fs::remove_file(d.join("push.stopped")).unwrap();
        book.values_mut().for_each(|r| r.kept = Some("のちに使う".into()));
        assert!(refresh(&mut book, Some(&c), &d, 90 * day).unwrap()[0].kept.is_some());
        std::fs::rename(c.join("push.toml.off"), c.join("push.toml")).unwrap();
        assert!(refresh(&mut book, Some(&c), &d, 99 * day).unwrap().is_empty());
        assert!(book["push"].kept.is_none() && book["push"].first_ms == 99 * day);
    }

    /// ほかの設定も入っているファイルは、この機能のことが書いてあるときだけ数え、ファイルごとは消させない
    #[test]
    fn a_shared_file_is_cleaned_by_hand() {
        let (_t, c, d) = dirs();
        let mut book = Book::new();
        let p = c.join("places.toml");
        let write = |t: &str| std::fs::write(&p, t).unwrap();
        write("order = [\"here\"]\n[place.here]\nconnect = \"local\"\nexcept = [\"build\"]\n");
        assert!(refresh(&mut book, Some(&c), &d, 1).unwrap().is_empty() && book.is_empty(), "この機械の好みだけ");
        write("[place.studio]\nconnect = \"ssh\"\nhost = \"ci@studio\"\nkey = \"/k/studio\"\n");
        assert!(refresh(&mut book, Some(&c), &d, 2).unwrap().is_empty() && book.contains_key("far"));
        write("order = [\"nobody\"]\n");
        assert!(refresh(&mut book, Some(&c), &d, 2).unwrap().is_empty(), "書き間違えただけでは、外したことにしない");
        assert!(
            refresh(&mut Book::new(), Some(&c), &d, 2).unwrap().is_empty(),
            "使っていない人には、作ったことにしない"
        );
        write("[place.here]\nconnect = \"local\"\n");
        let u = refresh(&mut book, Some(&c), &d, 3).unwrap().pop().unwrap();
        assert_eq!(u.places, ["ci@studio", "/k/studio"]);
        // 外したあとに書き間違えても、また使い始めたとはみなさず、人の付けた印を消さない
        book.get_mut("far").unwrap().kept = Some("のちに使う".into());
        write("order = [\"nobody\"]\n");
        assert!(refresh(&mut book, Some(&c), &d, 4).unwrap()[0].kept.is_some());
        std::fs::write(&p, [0xff]).unwrap();
        assert!(refresh(&mut book, Some(&c), &d, 5).unwrap()[0].kept.is_some(), "中身を読めないときも");
        write("");
        std::fs::write(c.join("places.toml.bak"), "[place.a]\nconnect = \"ssh\"\nhost = \"a@b\"\n").unwrap();
        assert!(refresh(&mut book, Some(&c), &d, 6).unwrap()[0].files.is_empty(), "控えは、本体が読まない");
        assert!(u.files.is_empty() && u.by_hand.is_some() && u.left.len() > 1, "{u:?}");
    }

    /// 機能のコードが先に消えても、写しておいた一覧から出し続け、片付けられる
    #[test]
    fn a_setup_outlives_its_code() {
        let (_t, c, d) = dirs();
        let made = Made { key: "k".into(), what: "鍵".into(), place: "外".into(), undo: "消す".into() };
        let feature = Feature {
            id: "old".into(),
            name: "前の機能".into(),
            files: vec!["old.toml".into()],
            data: vec![],
            made: vec![made],
            by_hand: None,
        };
        let rec = Rec {
            feature,
            first_ms: 1,
            used_ms: Some(1),
            bad_ms: None,
            off: false,
            places: Vec::new(),
            unused_ms: None,
            told: false,
            done: BTreeMap::new(),
            kept: None,
        };
        std::fs::write(c.join("old.toml"), "").unwrap();
        let mut book = Book::from([("old".to_string(), rec)]);
        let u = refresh(&mut book, Some(&c), &d, 2).unwrap().pop().unwrap();
        assert!(u.why.contains("もう無い") && u.files.len() == 1 && u.left.len() == 1, "{u:?}");
        std::fs::remove_file(c.join("old.toml")).unwrap();
        book.get_mut("old").unwrap().done.insert("k".into(), 3);
        assert!(refresh(&mut book, Some(&c), &d, 3).unwrap().is_empty() && book.is_empty());
    }
}
