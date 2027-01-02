//! 記録の形(どの行に、どの欄があるか)を書き出し、前の版の形と比べて、「前の版に戻すと何が読めなくなるか」を言う。
//!
//! 形は型から作る(手で書くと、足し忘れる)。リポジトリの `schema/records.json` は同じもので、形が変わる PR の差分に出る。
//! 前の版の形は、前の版の `garenne records` に聞く。形が同じで意味だけが変わったものは、ここでは分からない。

use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};

/// 読めない行(知らない種類・知らない値)に出会ったとき、その版がどうするか
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnUnknown {
    /// その行だけを飛ばす。行は残るので、新しい版に戻れば、また読める
    Skip,
    /// 覚えていたことを捨てる(新しい版に戻っても、やり直しになる)
    Reset,
    /// 分からないものとして、慎重な側にする
    Careful,
    /// そこで止まる(ワークフローは人に聞く。新しい版に戻っても、答えるまで止まったまま)
    Halt,
}

/// `pr-told.json` の中身(PR の URL ごとの、知らせたところ)
pub type PrTold = std::collections::HashMap<String, String>;
/// `reverts-told.json` の中身(知らせた取り消しの PR と、チケット)
pub type RevertsTold = BTreeSet<String>;

/// 1つの記録
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shape {
    pub name: String,
    /// 人に見せる名前
    pub label: String,
    pub on_unknown: OnUnknown,
    /// 1行ずつ足すのでなく、丸ごと書き直す(知らない欄は、前の版が書き直したときに消える)
    pub rewritten: bool,
    /// 前の版が飛ばして進めても、新しい版に戻れば元どおりになる種類([`LIGHT`])
    pub light: Vec<String>,
    /// 行の版。違う版の行は、どの版も読まない
    pub line: u32,
    /// この版が読める形
    pub reads: Value,
    /// この版が書く形(読めても書かないもの、書くときは必ずある欄があるので、分ける)
    pub writes: Value,
}

/// 型から作った形
pub(crate) struct Form {
    line: u32,
    reads: Value,
    writes: Value,
}

/// この版の、口の版と記録の形
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shapes {
    /// 本体の口の版。違うと、いま動いているセッションから本体を呼べない(立て直すまで)
    pub core: u32,
    /// 持ち手の口の版。違うと、いま動いているセッションにつなげない
    pub holder: u32,
    pub records: Vec<Shape>,
}

/// 比べないもの:数えるためだけの記録(読めない行は飛ばし、どの決めごとにも使わない)
#[cfg(test)]
const COUNTED: &[&str] = &[
    "names.jsonl",
    "windows.jsonl",
    "window-gates.jsonl",
    "codex-gates.jsonl",
    "stats.jsonl",
    // CLI と MCP からの呼び出し回数。権限や進め方の判定には使わない
    "calls.jsonl",
    "doctor.jsonl",
    "targets.jsonl",
    "trials.jsonl",
    // 片付けた記録。読めなければ、残すと決めたものを確かめ直すだけ
    "cleaned.jsonl",
    // 裏に残ったものを止めた数
    "leftovers.jsonl",
    // 役の決まりを足し直した回数
    "reminders.jsonl",
    // 量ったディスクの量。読めなければ、作業の量では片付けをきつくしないだけ(空きは、その場で見る)
    "disk.jsonl",
    // きつく片付けた前後の量
    "tight.jsonl",
    // 重い処理を待たせた回数と長さ
    "disk-wait.jsonl",
    // 読めなければ、手の空いた時間を、立ち上がったところから数える
    "acted.json",
];

pub(crate) fn of<T: JsonSchema>(line: u32) -> Form {
    let form = |s: SchemaSettings| {
        let mut v = s.into_generator().into_root_schema_for::<T>().to_value();
        strip(&mut v);
        v
    };
    let (reads, writes) = (SchemaSettings::default().for_deserialize(), SchemaSettings::default().for_serialize());
    Form { line, reads: form(reads), writes: form(writes) }
}

/// 人が書いたものを、そのまま記録に入れるもの(書く形も、読める形と同じ)
pub(crate) fn read_as_written<T: JsonSchema>() -> Form {
    let f = of::<T>(0);
    Form { writes: f.reads.clone(), ..f }
}

/// 記録ごとの、飛ばして進めても困らない種類(`*` は全部)。**ここに無い種類は、失うものがあるとみなす**:前の版が知らずに進めると、
/// 番号が重なる・済んだことをもう一度する・止めたことや取り消したことが動く、など、新しい版に戻っても元どおりにならないので。
/// 種類を足したときは、見えないだけで済むとわかっているものだけを、ここにも足す。答え(`answered` の `then`)の中に入る種類は、
/// 読めないと答えごと消えるので、軽くない。軽くない種類に、使われなくても困らない欄を足したときは、`種類 の 欄` と書く
/// (種類の無い記録なら、欄の名前だけ)
const LIGHT: &[(&str, &[&str])] = &[
    // 短い呼び名(無ければ、付け直す)
    ("tickets.jsonl", &["named"]),
    // 許しの質問と、そこにだけ付くこと。前の版では質問が見えず、答えられない(許しは出ない)だけで、新しい版に戻れば続きから聞ける。
    // `asked` の行には、`permit` を書かない。`detail` と、案の `effect` は、前の版では見えないだけ
    (
        "questions.jsonl",
        &[
            "asked_permit",
            "lapsed",
            "lapse_told",
            "refreshed",
            "asked の permit",
            "asked の detail",
            "asked の choices の effect",
        ],
    ),
    // 実際に使っているモデル。前の版では見えないだけで、次に替わったときか、始め直したときに、また書く
    (
        "sessions.jsonl",
        &[
            "model",
            "started の model",
            "started の pick の sent",
            "started の pick の ran",
            "started の pick の why の start",
            // 渡した skill のバージョン。前のバージョンの skill で動いているセッションの一覧に出すためだけに使う
            "started の skills",
            // 人が自分から終わらせたか。これから足す、まとめて続きから始めるコマンドだけが使う。前のバージョンでは見えないだけで、行は残る
            "started の quit",
            "stopped の quit",
        ],
    ),
    // 段を進めたものの、実際のモデルと、選んだわけ。見せるためと、集計だけに使う
    (
        "events.jsonl",
        &[
            "flow の flow の made の made の pick の sent",
            "flow の flow の made の made の pick の ran",
            "flow の flow の made の made の pick の why の start",
            "flow の flow の reviewed の review の pick の sent",
            "flow の flow の reviewed の review の pick の ran",
            "flow の flow の reviewed の review の pick の why の start",
            "flow の flow の ended の verify の pick の sent",
            "flow の flow の ended の verify の pick の ran",
            "flow の flow の ended の verify の pick の why の start",
        ],
    ),
    // ためてあるリセットと、読めなかった行。前の版では見えないだけで、次に聞いたときに、また書く
    ("usage.jsonl", &["banked", "unread"]),
    // 索引。もとはタスクの記録で、本体が立ち上がるときに足し直す
    ("decisions.jsonl", &["*"]),
    // 同じことを重ねて書かないためと、集計だけに使う
    ("waits.jsonl", &["*"]),
    ("starts.jsonl", &["*"]),
    // 前の版は skill を渡さないだけで、書き換えない。新しい版に戻れば、また渡る
    ("skills.json", &["*"]),
    ("preset.json", &["*"]),
    // 前の版は見に行かないだけで、書き換えない。新しい版に戻れば、見ていなかった回をさかのぼって見る
    ("runs-seen.json", &["*"]),
    // 読めなければ、窓口の同じ返事を、もう1度書き足させることがあるだけ
    ("ask-stops.jsonl", &["*"]),
];

pub fn shapes() -> Shapes {
    use OnUnknown::*;
    let one = |name: &str, label: &str, on_unknown, f: Form| Shape {
        name: name.into(),
        label: label.into(),
        on_unknown,
        rewritten: false,
        light: Vec::new(),
        line: f.line,
        reads: f.reads,
        writes: f.writes,
    };
    let mut records = vec![
        one("events.jsonl", "タスク", Skip, crate::task::shape()),
        one("events.jsonl の def", "ワークフローの定義", Halt, crate::workflow::shape()),
        one("decisions.jsonl", "決めたこと", Skip, crate::task::decision_shape()),
        one("tickets.jsonl", "チケット", Skip, crate::ticket::shape()),
        one("questions.jsonl", "質問", Skip, crate::question::shape()),
        one("sessions.jsonl", "セッション", Skip, crate::session::shape()),
        one("inbox.jsonl", "通知", Skip, crate::store::shape()),
        one("queue.jsonl", "重い処理の列", Skip, crate::queue::shape()),
        one("routines.jsonl", "定期の作業", Skip, crate::routine::shape()),
        one("waits.jsonl", "タスクリードの待ち", Skip, crate::waits::shape()),
        one("ask-stops.jsonl", "メインエージェントの返事を見た結果", Skip, crate::ask_stop::shape()),
        one("starts.jsonl", "タスクリードを始めた記録", Skip, crate::room::shape()),
        one("subagents.jsonl", "副エージェント", Skip, crate::subagents::shape()),
        one("usage.jsonl", "使用量", Skip, crate::usage::shape()),
        one("scope.jsonl", "任せる範囲の表", Careful, crate::scope::shape()),
        one("phone.jsonl", "スマホの登録", Reset, crate::phone::shape()),
        one("operate.jsonl", "スマホの操作の許し", Reset, crate::operate::shape()),
        one("setup.json", "手で作った設定の台帳", Halt, crate::setup::shape()),
        one("skills.json", "インストールした skill のバージョン", Careful, crate::skills::shape()),
        one("preset.json", "インストールした skill の一覧", Careful, crate::skills::preset_shape()),
        one("push.json", "スマホの通知の届け先", Reset, crate::push::shape()),
        one("read.json", "人が読んだ所", Halt, crate::since::shape()),
        one("pr-told.json", "PR のことを知らせた覚え", Reset, of::<PrTold>(0)),
        one("wake-telling.json", "メインエージェントに知らせかけている回", Reset, of::<crate::ticket::Woke>(0)),
        one("reverts-told.json", "取り消しの PR を知らせた覚え", Halt, of::<RevertsTold>(0)),
        one("runs-seen.json", "決まった時刻に動くワークフローの、最後に見た回", Halt, of::<crate::runs::Seen>(0)),
    ];
    for r in &mut records {
        r.rewritten = r.name.ends_with(".json");
        let light = LIGHT.iter().find(|(name, _)| *name == r.name).map_or(&[][..], |(_, kinds)| kinds);
        r.light = light.iter().map(|s| s.to_string()).collect();
    }
    Shapes { core: crate::proto::VERSION, holder: garenne_pty::proto::VERSION, records }
}

/// 説明を除く(文を直しただけで、形が変わったことにならないように)
fn strip(v: &mut Value) {
    match v {
        Value::Object(m) => {
            // 値が文字列のものだけが説明(その名前の欄なら、値は形)
            for k in ["description", "title", "$schema"] {
                if m.get(k).is_some_and(Value::is_string) {
                    m.remove(k);
                }
            }
            m.values_mut().for_each(strip);
        }
        Value::Array(a) => a.iter_mut().for_each(strip),
        _ => {}
    }
}

/// 戻せるか
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// 前の版が、いまの版の書くものを全部読める
    Clean,
    /// 戻せる。前の版では見えなくなるものがある(新しい版に戻れば、また見える)
    Hides,
    /// 前の版の形が分からない(形を出す口を、まだ持たない版など)
    Unknown,
    /// 戻すと、失うものがある
    Loses,
}

impl Verdict {
    pub fn code(self) -> i32 {
        match self {
            Verdict::Clean | Verdict::Hides => 0,
            Verdict::Unknown => 3,
            Verdict::Loses => 4,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub verdict: Verdict,
    /// 何が起きるか(人に見せる文)
    pub notes: Vec<String>,
}

/// `new` の版が書いたものを、`old` の版が読むと何が起きるか
pub fn compare(old: &Shapes, new: &Shapes) -> Answer {
    compare_toward(old, new, false)
}

/// `new` の版が書いたものを、`to` の版が読むと何が起きるか。`ahead` なら、`to` は新しい版:いまの版が書かない記録と欄は、
/// `to` が足したもので、無い前提で読めるように作ってあるので、言わない
fn compare_toward(old: &Shapes, new: &Shapes, ahead: bool) -> Answer {
    let (mut verdict, mut notes) = (Verdict::Clean, Vec::new());
    let mut add = |v: Verdict, note: String| {
        verdict = verdict.max(v);
        notes.push(note);
    };
    if old.holder != new.holder {
        let note =
            format!("持ち手の口の版が違う({} → {})。いま動いているセッションにつなげなくなる", new.holder, old.holder);
        add(Verdict::Loses, note);
    }
    if old.core != new.core {
        let note = format!(
            "本体の口の版が違う({} → {})。いま動いているセッションは、立て直すまで本体を呼べない",
            new.core, old.core
        );
        add(Verdict::Hides, note);
    }
    for n in &new.records {
        let Some(o) = old.records.iter().find(|o| o.name == n.name) else {
            let v = if n.light == ["*"] { Verdict::Hides } else { Verdict::Loses };
            add(v, format!("{}:前の版には無い記録なので、使われない", n.label));
            continue;
        };
        let mut d =
            Diff { old: &o.reads, new: &n.writes, seen: BTreeSet::new(), unread: vec![], lost: vec![], gone: vec![] };
        d.walk(&o.reads, &n.writes, "");
        if o.line != n.line {
            d.unread = vec![format!("行の版が {} の、全部", n.line)];
        }
        if !d.unread.is_empty() {
            let (v, what) = match o.on_unknown {
                OnUnknown::Skip if !d.unread.iter().all(|u| is_light(n, u)) => (
                    Verdict::Loses,
                    "前の版がそのまま進めると、番号が重なる・済んだことをもう一度する・止めたことが動く、などがありうる",
                ),
                OnUnknown::Skip => (Verdict::Hides, "その行は見えなくなる"),
                OnUnknown::Careful => {
                    (Verdict::Hides, "あれば、決めてあったことが分からないとみなし、聞くことが増える")
                }
                OnUnknown::Halt => (Verdict::Loses, "使っていれば、そこで止まる(人の答えを待つものもある)"),
                OnUnknown::Reset => (Verdict::Loses, "あれば、覚えていたことを全部捨てる(やり直しになる)"),
            };
            add(v, format!("{}:前の版が読めない行がある({})。{what}", n.label, few(&d.unread)));
        }
        if !d.lost.is_empty() {
            let (v, what) = if n.rewritten {
                (Verdict::Loses, "。前の版が書き直すと、消える")
            } else if o.on_unknown == OnUnknown::Skip && d.lost.iter().all(|l| is_light(n, l)) {
                (Verdict::Hides, "")
            } else {
                (Verdict::Loses, "。前の版は、それを知らないまま進める")
            };
            add(v, format!("{}:前の版が使わない欄や値がある({}){what}", n.label, few(&d.lost)));
        }
        if !d.gone.is_empty() && !ahead {
            let light = o.on_unknown == OnUnknown::Skip && d.gone.iter().all(|g| is_light(n, g));
            let v = if light { Verdict::Hides } else { Verdict::Loses };
            let at = few(&d.gone);
            add(v, format!("{}:いまの版がもう書かない欄がある({at})。前の版は、無いものとして読む", n.label));
        }
    }
    for o in old.records.iter().filter(|o| !ahead && new.records.iter().all(|n| n.name != o.name)) {
        let note = format!("{}:いまの版は、もう書いていない。前の版は、入れ替えたときの古い中身から続ける", o.label);
        add(Verdict::Loses, note);
    }
    Answer { verdict, notes }
}

/// 前の版の garenne に記録の形を聞いて、比べる
pub fn ask(old: &Path, ahead: bool) -> Answer {
    match shapes_of(old) {
        Ok(s) => compare_toward(&s, &shapes(), ahead),
        Err(e) => Answer { verdict: Verdict::Unknown, notes: vec![format!("{e:#}")] },
    }
}

fn shapes_of(garenne: &Path) -> Result<Shapes> {
    // 名前だけを渡されても、PATH の garenne(いまの版かもしれない)を動かさない
    let garenne = std::path::absolute(garenne)?;
    let out = Command::new(&garenne).arg("records").stdin(Stdio::null()).output();
    let out = out.with_context(|| format!("前の版を動かせない: {}", garenne.display()))?;
    ensure!(out.status.success(), "前の版は、記録の形を出せない(この仕組みが入る前の版)");
    serde_json::from_slice(&out.stdout).context("前の版の出した形が読めない")
}

pub fn print(a: &Answer, ahead: bool) {
    println!(
        "{}",
        match a.verdict {
            Verdict::Clean | Verdict::Hides if ahead => "新しい版に進める",
            Verdict::Unknown if ahead => "新しい版に進めるか、分からない",
            Verdict::Loses if ahead => "新しい版に進むと、失うものがある",
            Verdict::Clean => "前の版に戻せる",
            Verdict::Hides => "前の版に戻せる。戻しているあいだ、見えなくなるものがある(新しい版に戻れば、また見える)",
            Verdict::Unknown => "前の版に戻せるか、分からない",
            Verdict::Loses => "前の版に戻すと、失うものがある",
        }
    );
    a.notes.iter().for_each(|n| println!("- {}", if ahead { n.replace("前の版", "その版") } else { n.clone() }));
}

/// 比べて出た所 `at`(`種類 の 欄 の …`)が、知らないまま進めても困らないものか([`LIGHT`])
fn is_light(r: &Shape, at: &str) -> bool {
    // 答えの中の形には、どの種類も出てくる(実際に中に入る種類は、軽いものに書いていない)
    let at = at.strip_prefix("answered の then の ").unwrap_or(at);
    r.light.iter().any(|l| {
        l == "*" || at.strip_prefix(l.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(" の "))
    })
}

/// 多ければ、はじめのいくつかと、残りの数
fn few(all: &[String]) -> String {
    const SHOWN: usize = 6;
    let rest = all.len().saturating_sub(SHOWN);
    let shown = all[..all.len() - rest].join("、");
    if rest > 0 { format!("{shown}、ほか {rest} か所") } else { shown }
}

struct Diff<'a> {
    old: &'a Value,
    new: &'a Value,
    /// いま比べている途中の組(自分を含む型で、回り続けないように)
    seen: BTreeSet<(String, String)>,
    /// あると、行ごと読めないもの
    unread: Vec<String>,
    /// 読み飛ばされる欄
    lost: Vec<String>,
    /// 前の版が(無くてもよいものとして)読むのに、もう書かれない欄
    gone: Vec<String>,
}

/// 参照と `allOf` をたどって、1つにまとめた形
#[derive(Default)]
struct Flat {
    props: BTreeMap<String, Value>,
    required: BTreeSet<String>,
    /// どれか1つになる形(種類ごとの行など)。印ごとに
    kinds: BTreeMap<String, Value>,
    types: BTreeSet<String>,
    /// 決まった値だけのとき、その値
    values: BTreeSet<String>,
    items: Option<Value>,
    /// 知らない欄を断るか
    closed: bool,
    /// 名前の決まっていない欄の形
    map: Option<Value>,
    /// 並びの決まった組
    tuple: Vec<Value>,
    /// 整数の幅
    range: Option<(i128, i128)>,
    /// 知らない種類・値を、「分からない」として読む
    other: bool,
    /// 文字の中で使う言葉(読むときに、知らない言葉を断るもの)
    words: BTreeSet<String>,
}

fn range(format: &str) -> Option<(i128, i128)> {
    let (signed, bits) = match format.strip_prefix('u') {
        Some(f) => (false, f),
        None => (true, format),
    };
    let bits: u32 = match bits.strip_prefix("int")? {
        "" => 64,
        b => b.parse().ok().filter(|b| (1..=64).contains(b))?,
    };
    Some(if signed { (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) } else { (0, (1 << bits) - 1) })
}

/// [`flat`] に、「無くてもよい」だけの選び方をほどいたもの
fn shape(root: &Value, v: &Value) -> Flat {
    let mut out = Flat::default();
    flat(root, v, &mut out);
    if out.kinds.len() == 1 && out.props.is_empty() && out.values.is_empty() {
        let one = out.kinds.pop_first().expect("1つある").1;
        let mut f = shape(root, &one);
        f.types.append(&mut out.types);
        return f;
    }
    out
}

/// 種類の印から、人に見せる名前
fn kind_name(key: &str) -> &str {
    key.rsplit_once('=').map_or(key, |(_, v)| v)
}

fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn flat(root: &Value, v: &Value, out: &mut Flat) {
    if let Some(name) = v["$ref"].as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
        flat(root, &root["$defs"][name], out);
    }
    for part in v["allOf"].as_array().into_iter().flatten() {
        flat(root, part, out);
    }
    for (k, p) in v["properties"].as_object().into_iter().flatten() {
        out.props.insert(k.clone(), p.clone());
    }
    out.required.extend(v["required"].as_array().into_iter().flatten().map(text));
    match &v["type"] {
        Value::String(t) => out.types.extend([t.clone()]),
        Value::Array(a) => out.types.extend(a.iter().map(text)),
        _ => {}
    }
    out.values.extend(v["enum"].as_array().into_iter().flatten().chain(v.get("const")).map(text));
    if !v["items"].is_null() {
        out.items = Some(v["items"].clone());
    }
    out.tuple.extend(v["prefixItems"].as_array().into_iter().flatten().cloned());
    out.range = v["format"].as_str().and_then(range).or(out.range);
    out.other |= v["x-other"] == true;
    out.words.extend(v["x-words"].as_array().into_iter().flatten().map(text));
    match &v["additionalProperties"] {
        Value::Bool(false) => out.closed = true,
        // `true` は、値が何でもよい表
        m @ (Value::Object(_) | Value::Bool(true)) => out.map = Some(m.clone()),
        _ => {}
    }
    for one in ["oneOf", "anyOf"].iter().flat_map(|k| v[k].as_array().into_iter().flatten()) {
        let mut f = Flat::default();
        flat(root, one, &mut f);
        let plain =
            f.props.is_empty() && f.kinds.is_empty() && f.items.is_none() && f.map.is_none() && f.tuple.is_empty();
        if plain && !f.values.is_empty() {
            // 決まった値の1つ
            out.values.extend(f.values);
            out.types.extend(f.types);
        } else if plain && f.types.len() == 1 && f.types.contains("null") {
            out.types.insert("null".into());
        } else {
            out.kinds.insert(key(&f), one.clone());
        }
    }
}

/// どの種類の形かの印
fn key(f: &Flat) -> String {
    let fixed: Vec<String> = f
        .props
        .iter()
        .filter_map(|(k, p)| Some(format!("{k}={}", text(p.get("const").or_else(|| p["enum"].get(0))?))))
        .collect();
    match (fixed.is_empty(), f.required.first()) {
        (false, _) => fixed.join(" "),
        // `{"名前": …}` の形
        (true, Some(k)) if f.closed && f.props.len() == 1 => k.clone(),
        _ => f.types.iter().cloned().collect::<Vec<_>>().join("|"),
    }
}

impl Diff<'_> {
    fn walk(&mut self, old: &Value, new: &Value, at: &str) {
        let pair = old["$ref"].as_str().zip(new["$ref"].as_str()).map(|(o, n)| (o.to_string(), n.to_string()));
        if pair.clone().is_some_and(|p| !self.seen.insert(p)) {
            return;
        }
        self.compare(&shape(self.old, old), &shape(self.new, new), at);
        // ほかの種類からも使われていれば、そちらでも言う(どの種類が読めないかで、重さが変わる)
        if let Some(p) = pair {
            self.seen.remove(&p);
        }
    }

    fn compare(&mut self, o: &Flat, n: &Flat, at: &str) {
        let here = |k: &str| if at.is_empty() { k.to_string() } else { format!("{at} の {k}") };
        // 受けられる種類(選べるものは、その全部)
        let mut takes = o.types.clone();
        for k in o.kinds.values() {
            takes.extend(shape(self.old, k).types);
        }
        // 何でもよい形(版の無い値など)は、何が来ても読める
        if takes.is_empty() && o.values.is_empty() && o.props.is_empty() {
            return;
        }
        // 決まった形だったものが、何でもよくなった
        if n.types.is_empty() && n.values.is_empty() && n.props.is_empty() && n.kinds.is_empty() {
            self.unread.push(here("決まっていない形"));
            return;
        }
        if o.other {
            // 読めるが、「分からない」になる
            self.lost.extend(n.values.difference(&o.values).map(|v| here(v)));
        } else if !o.values.is_empty() {
            if n.values.is_empty() && n.types.contains("string") {
                self.unread.push(here("決まっていない値"));
            }
            for v in n.values.difference(&o.values) {
                self.unread.push(here(v));
            }
        }
        for t in n.types.difference(&takes).filter(|t| *t != "integer" || !takes.contains("number")) {
            self.unread.push(here(if t == "null" { "空の値" } else { t }));
        }
        if let (Some(a), Some(b)) = (o.range, n.range)
            && (b.0 < a.0 || b.1 > a.1)
        {
            self.unread.push(here("幅の広い数"));
        }
        if !o.words.is_empty() {
            if n.words.is_empty() && n.values.is_empty() && n.types.contains("string") {
                self.unread.push(here("決まっていない値"));
            }
            self.unread.extend(n.words.difference(&o.words).map(|w| here(w)));
        }
        for (k, p) in &n.props {
            match (o.props.get(k), &o.map) {
                (Some(q), _) | (None, Some(q)) => self.walk(q, p, &here(k)),
                // 選べたものが、1つの形になったときは、下で比べる
                (None, None) if !o.kinds.is_empty() && n.kinds.is_empty() => {}
                (None, None) if o.closed => self.unread.push(here(k)),
                (None, None) => self.lost.push(here(k)),
            }
        }
        // 前の版は、無いものとして、既定の値で読む(意味を取り違えることがある)
        if !n.props.is_empty() && n.map.is_none() && (n.kinds.is_empty() || !o.kinds.is_empty()) {
            let gone = o.props.keys().filter(|k| !n.props.contains_key(*k) && !o.required.contains(*k));
            self.gone.extend(gone.map(|k| here(k)));
        }
        // 前の版には要る欄が、無いことがある
        for k in o.required.difference(&n.required).filter(|_| n.types.contains("object")) {
            self.unread.push(here(&format!("{k} の無い行")));
        }
        if let (Some(q), Some(p)) = (&o.items, &n.items) {
            self.walk(q, p, at);
        }
        match (&o.items, o.tuple.len(), n.tuple.len()) {
            (_, a, b) if a > 0 && a == b => {
                for (q, p) in o.tuple.iter().zip(&n.tuple) {
                    self.walk(q, p, at);
                }
            }
            (Some(q), 0, _) => n.tuple.iter().for_each(|p| self.walk(q, p, at)),
            (_, a, b) if a != b && n.types.contains("array") => self.unread.push(here("項目の数の違う組")),
            _ => {}
        }
        match (&o.map, &n.map) {
            (Some(q), Some(p)) => self.walk(q, p, at),
            // 名前の決まった欄だったものが、何でも入る表になった
            (None, Some(_)) if o.closed => self.unread.push(here("決まっていない名前の欄")),
            (None, Some(_)) => self.lost.push(here("決まっていない名前の欄")),
            _ => {}
        }
        for (k, p) in &n.kinds {
            match o.kinds.get(k) {
                Some(q) => self.walk(q, p, &here(kind_name(k))),
                // 1つの形だったものが、選べるようになった
                None if o.kinds.is_empty() => self.compare(o, &shape(self.new, p), at),
                None if o.other => self.lost.push(here(kind_name(k))),
                None => self.unread.push(here(kind_name(k))),
            }
        }
        // 選べたものが、1つの形になった
        if n.kinds.is_empty() && !o.kinds.is_empty() && !n.props.is_empty() {
            match o.kinds.get(&key(n)) {
                Some(q) => {
                    // どの種類にもある欄(版・時刻など)は、外側に書いてある
                    let mut q = shape(self.old, q);
                    q.props.extend(o.props.iter().map(|(k, v)| (k.clone(), v.clone())));
                    q.required.extend(o.required.iter().cloned());
                    self.compare(&q, n, at);
                }
                None if o.other => self.lost.push(here(kind_name(&key(n)))),
                None => self.unread.push(here(kind_name(&key(n)))),
            }
        }
    }
}

/// 記録にだけある欄(`x-record-only` の印のもの)を、口の Schema から除く。使われなくなった型も除く
pub(crate) fn without_record_only(mut schema: Value) -> Value {
    fn drop_marked(v: &mut Value) {
        if let Value::Object(m) = v {
            if let Some(Value::Object(props)) = m.get_mut("properties") {
                let gone: Vec<String> =
                    props.iter().filter(|(_, p)| p.get(RECORD_ONLY).is_some()).map(|(k, _)| k.clone()).collect();
                gone.iter().for_each(|k| drop(props.remove(k)));
                if let Some(Value::Array(req)) = m.get_mut("required") {
                    req.retain(|r| !gone.iter().any(|g| r == g));
                }
            }
            // 前の版と比べるためだけの印
            m.retain(|k, _| !k.starts_with("x-"));
            m.values_mut().for_each(drop_marked);
        } else if let Value::Array(a) = v {
            a.iter_mut().for_each(drop_marked);
        }
    }
    fn refs(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::Object(m) => {
                if let Some(n) = m.get("$ref").and_then(Value::as_str).and_then(|r| r.strip_prefix("#/$defs/")) {
                    out.insert(n.to_string());
                }
                m.values().for_each(|v| refs(v, out));
            }
            Value::Array(a) => a.iter().for_each(|v| refs(v, out)),
            _ => {}
        }
    }
    drop_marked(&mut schema);
    let Some(Value::Object(defs)) = schema.as_object_mut().and_then(|m| m.remove("$defs")) else { return schema };
    let (mut want, mut kept) = (BTreeSet::new(), Map::new());
    refs(&schema, &mut want);
    while let Some(n) = want.pop_first() {
        if !kept.contains_key(&n)
            && let Some(d) = defs.get(&n)
        {
            refs(d, &mut want);
            kept.insert(n, d.clone());
        }
    }
    // もとの並びのまま
    let kept: Map<String, Value> = defs.into_iter().filter(|(k, _)| kept.contains_key(k)).collect();
    schema["$defs"] = json!(kept);
    schema
}

const RECORD_ONLY: &str = "x-record-only";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_schema_file_is_up_to_date() {
        // 差分を読めるように、読む形だけを書き出す(比べるのは、いつも動いている garenne の出すもの)
        let mut file = serde_json::to_value(shapes()).unwrap();
        for r in file["records"].as_array_mut().unwrap() {
            r.as_object_mut().unwrap().remove("writes");
        }
        crate::screen::check_file("schema/records.json", &(serde_json::to_string_pretty(&file).unwrap() + "\n"));
    }

    /// データの置き場に書くファイルは、どれも比べるか、数えるためだけだと言ってあるか
    #[test]
    fn every_record_is_covered() {
        fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                match e.path() {
                    p if p.is_dir() => sources(&p, out),
                    p if p.extension().is_some_and(|x| x == "rs") => out.push(p),
                    _ => {}
                }
            }
        }
        // データの置き場のものでない
        const OTHERS: &[&str] = &["start.json", "schema.json", "credentials.json", "records.json", "package.json"];
        let known: Vec<String> = shapes().records.into_iter().map(|r| r.name).collect();
        let covered = |n: &str| known.iter().any(|k| k == n) || COUNTED.contains(&n) || OTHERS.contains(&n);
        let mut files = Vec::new();
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        assert!(files.len() > 40);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let skip = concat!("#[schemars(", "skip)]");
            assert!(!text.contains(skip), "{}: 記録にある欄を、形から落とさない(x-record-only にする)", f.display());
            let text = text.split("#[cfg(test)]\nmod ").next().unwrap();
            for word in text.split('"').filter(|w| w.ends_with(".json") || w.ends_with(".jsonl")) {
                let name = word.len() > 6 && word.bytes().all(|b| b.is_ascii_lowercase() || b"-.".contains(&b));
                assert!(!name || word.starts_with('.') || covered(word), "{word}({})を records.rs に足す", f.display());
            }
        }
    }

    /// 任せる範囲の表に、種類の名前が並んでいるか(`scope::Kind` の種類に説明を付けると、schemars が名前を書き出さなくなり、
    /// 種類が増えたことに気付けない。説明は `//` で書く)
    #[test]
    fn the_scope_table_lists_its_kinds() {
        let all = shapes().records;
        let scope = all.iter().find(|r| r.name == "scope.jsonl").unwrap();
        assert!(scope.reads["$defs"]["Table"]["properties"]["all"]["properties"]["merge"].is_object());
    }

    #[test]
    fn a_version_can_go_back_to_itself() {
        let s = shapes();
        assert_eq!(compare(&s, &s), Answer { verdict: Verdict::Clean, notes: vec![] });
    }

    #[test]
    fn a_version_without_runs_seen_can_go_back() {
        let new = shapes();
        let mut old = new.clone();
        old.records.retain(|r| r.name != "runs-seen.json");
        assert_eq!(compare(&old, &new).verdict, Verdict::Hides);
    }

    /// 本物の形でも、種類・欄・値が増えたことに気付くか
    #[test]
    fn additions_to_the_real_records_are_noticed() {
        let new = shapes();
        let note = |change: &dyn Fn(&mut Value)| {
            let mut old = new.clone();
            change(&mut old.records.iter_mut().find(|r| r.name == "tickets.jsonl").unwrap().reads);
            let a = compare(&old, &new);
            assert_ne!(a.verdict, Verdict::Clean, "{a:?}");
            assert_eq!(a.notes.len(), 1, "{a:?}");
            a.notes[0].clone()
        };
        let kind = |k: &Value| k["properties"]["t"]["const"].clone();
        let gone = note(&|s| s["oneOf"].as_array_mut().unwrap().retain(|k| kind(k) != "named"));
        assert!(gone.contains("読めない行がある(named)"), "{gone}");
        let field = note(&|s| {
            let named = s["oneOf"].as_array_mut().unwrap().iter_mut().find(|k| kind(k) == "named").unwrap();
            named["properties"].as_object_mut().unwrap().remove("short").unwrap();
        });
        assert!(field.contains("使わない欄や値がある(named の short)"), "{field}");
        let value = note(&|s| {
            let p = &mut s["$defs"]["TicketPriority"];
            for list in ["enum", "oneOf"] {
                if let Some(a) = p[list].as_array_mut() {
                    a.pop();
                }
            }
        });
        assert!(value.contains("読めない行がある"), "{value}");
    }

    mod v1 {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        pub struct Line {
            v: u32,
            #[serde(flatten)]
            ev: Ev,
        }
        #[derive(schemars::JsonSchema)]
        #[serde(tag = "t", rename_all = "snake_case")]
        #[allow(dead_code)]
        pub enum Ev {
            Made(Rec),
            Done { why: String, list: Vec<Kind> },
        }
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        pub struct Rec {
            id: String,
            kind: Kind,
        }
        #[derive(schemars::JsonSchema)]
        #[serde(rename_all = "snake_case")]
        #[allow(dead_code)]
        pub enum Kind {
            A,
            B,
        }
    }

    mod v2 {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        pub struct Line {
            v: u32,
            #[serde(flatten)]
            ev: Ev,
        }
        #[derive(schemars::JsonSchema)]
        #[serde(tag = "t", rename_all = "snake_case")]
        #[allow(dead_code)]
        pub enum Ev {
            Made(Rec),
            Done {
                #[serde(default, skip_serializing_if = "Option::is_none")]
                why: Option<String>,
                list: Vec<Kind>,
            },
            Named {
                name: String,
            },
        }
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        pub struct Rec {
            id: String,
            kind: Kind,
            #[serde(default)]
            new: bool,
        }
        #[derive(schemars::JsonSchema)]
        #[serde(rename_all = "snake_case")]
        #[allow(dead_code)]
        pub enum Kind {
            A,
            B,
            C,
        }
    }

    fn with(on_unknown: OnUnknown, f: Form) -> Shapes {
        let (name, label) = ("x".into(), "見本".into());
        let Form { line, reads, writes } = f;
        let rec = Shape { name, label, on_unknown, rewritten: false, light: vec!["*".into()], line, reads, writes };
        Shapes { core: 1, holder: 1, records: vec![rec] }
    }

    /// `A` の版が読み、`B` の版が書いたときの、読めないものと使わない欄
    fn gone<A: JsonSchema, B: JsonSchema>() -> Vec<String> {
        let (o, n) = (of::<A>(1), of::<B>(1));
        let mut d =
            Diff { old: &o.reads, new: &n.writes, seen: BTreeSet::new(), unread: vec![], lost: vec![], gone: vec![] };
        d.walk(&o.reads, &n.writes, "");
        d.gone
    }

    fn diff<A: JsonSchema, B: JsonSchema>() -> (Vec<String>, Vec<String>) {
        let (o, n) = (of::<A>(1), of::<B>(1));
        let mut d =
            Diff { old: &o.reads, new: &n.writes, seen: BTreeSet::new(), unread: vec![], lost: vec![], gone: vec![] };
        d.walk(&o.reads, &n.writes, "");
        (d.unread, d.lost)
    }

    #[derive(JsonSchema)]
    #[allow(dead_code)]
    struct One<T> {
        x: T,
    }

    #[derive(JsonSchema)]
    #[allow(dead_code)]
    struct Two<T> {
        x: T,
        y: T,
    }

    #[test]
    fn small_changes_of_types() {
        let unread = |d: (Vec<String>, Vec<String>)| d.0;
        let none: Vec<String> = vec![];
        // 数の幅
        assert_eq!(unread(diff::<One<u32>, One<u64>>()), ["x の 幅の広い数"]);
        assert_eq!(unread(diff::<One<u64>, One<i64>>()), ["x の 幅の広い数"]);
        assert_eq!(unread(diff::<One<u64>, One<u32>>()), none);
        assert_eq!(unread(diff::<One<f64>, One<u32>>()), none);
        // 組
        assert_eq!(unread(diff::<One<(u32, u64)>, One<(u32, u64, String)>>()), ["x の 項目の数の違う組"]);
        assert_eq!(unread(diff::<One<(u32, u64)>, One<(u32, String)>>()), ["x の string"]);
        // 文字だったものが、決まった値になった・その逆
        assert_eq!(unread(diff::<One<String>, One<v1::Kind>>()), none);
        assert_eq!(unread(diff::<One<v1::Kind>, One<String>>()), ["x の 決まっていない値"]);
        // 無くてもよいものの、中身が変わった
        assert_eq!(diff::<Option<One<u32>>, Option<Two<u32>>>(), (vec![], vec!["y".to_string()]));
        assert_eq!(unread(diff::<One<Option<One<u32>>>, One<Option<String>>>()), ["x の string"]);
        assert_eq!(unread(diff::<One<String>, One<Option<String>>>()), ["x の 空の値"]);
        assert_eq!(unread(diff::<One<v1::Ev>, One<String>>()), ["x の string"]);
        // 何でもよい形
        assert_eq!(unread(diff::<One<String>, One<Value>>()), ["x の 決まっていない形"]);
        assert_eq!(unread(diff::<One<Value>, One<String>>()), none);
        // 文字の中の言葉
        assert_eq!(unread(diff::<One<crate::places::Need>, One<String>>()), ["x の 決まっていない値"]);
        assert_eq!(unread(diff::<One<String>, One<crate::places::Need>>()), none);
    }

    /// 形の作りそのものが変わったとき
    #[test]
    fn changes_of_structure() {
        #[derive(JsonSchema)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Closed {
            x: u32,
        }
        type Map = BTreeMap<String, u32>;
        assert!(!diff::<Closed, Map>().0.is_empty());
        assert_eq!(diff::<Map, Closed>().0, Vec::<String>::new());
        type Any = BTreeMap<String, Value>;
        assert_eq!(diff::<Map, Any>().0, ["決まっていない形"]);
        assert_eq!(diff::<Any, Map>(), (vec![], vec![]));
        // 種類ごとの行が、1つの形になった
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        struct Plain {
            v: u32,
            x: u32,
        }
        assert!(!diff::<v1::Line, Plain>().0.is_empty());
        // 種類が1つだけになっても、その種類は読める
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        struct Only {
            v: u32,
            #[serde(flatten)]
            ev: OnlyEv,
        }
        #[derive(JsonSchema)]
        #[serde(tag = "t", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum OnlyEv {
            Made(v1::Rec),
        }
        assert_eq!(diff::<v1::Line, Only>(), (vec![], vec![]));
    }

    /// 新しい版が必ず書く欄は、読むときに無くてよくなっても、前の版が困らない
    #[test]
    fn what_is_always_written_is_not_missing() {
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        struct Relaxed {
            #[serde(default)]
            x: u32,
        }
        assert_eq!(diff::<One<u32>, Relaxed>(), (vec![], vec![]));
    }

    /// 無くてもよい欄を、書かなくなった
    #[test]
    fn dropped_fields_are_told() {
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        struct Had {
            x: u32,
            #[serde(default)]
            by: u32,
        }
        assert_eq!(gone::<Had, One<u32>>(), ["by"]);
        assert_eq!(gone::<One<u32>, Had>(), Vec::<String>::new());
        // 種類が減るのは困らない。種類の中の欄(v2 の made の new)が減るのは言う
        assert_eq!(gone::<v2::Line, v1::Line>(), ["made の new"]);
    }

    /// 新しい版に進むときは、その版が足した欄と記録を言わない。いまの版が書くものを読めないときと、口の版は言う
    #[test]
    fn going_ahead_asks_only_what_is_written() {
        let now = shapes();
        let ahead = |change: &dyn Fn(&mut Shapes)| {
            let mut to = now.clone();
            change(&mut to);
            compare_toward(&to, &now, true).verdict
        };
        let ticket = |s: &mut Shapes| s.records.iter().position(|r| r.name == "tickets.jsonl").unwrap();
        assert_eq!(
            ahead(&|s| {
                let i = ticket(s);
                s.records[i].reads["properties"]["added"] = json!({"type": "string"});
                let more = Shape { name: "added.jsonl".into(), ..s.records[0].clone() };
                s.records.push(more);
            }),
            Verdict::Clean
        );
        let lacks = |s: &mut Shapes| {
            let i = ticket(s);
            s.records[i].reads["oneOf"].as_array_mut().unwrap().pop();
        };
        assert_eq!(ahead(&lacks), Verdict::Loses);
        assert_eq!(ahead(&|s| s.holder += 1), Verdict::Loses);
    }

    /// 知らない値を「分からない」と読む版には、値が増えても困らない
    #[test]
    fn unknown_values_may_have_a_place() {
        #[derive(JsonSchema)]
        #[schemars(extend("x-other" = true))]
        #[allow(dead_code)]
        enum Old {
            A,
            Other,
        }
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        enum New {
            A,
            B,
        }
        assert_eq!(diff::<One<Old>, One<New>>(), (vec![], vec!["x の B".to_string()]));
    }

    #[test]
    fn records_differ_in_what_is_lost() {
        let new = shapes();
        let old = |name: &str, change: &dyn Fn(&mut Shape)| {
            let mut old = new.clone();
            change(old.records.iter_mut().find(|r| r.name == name).unwrap());
            compare(&old, &new)
        };
        // 行の版が違えば、前の版は1行も読まない
        assert_eq!(old("tickets.jsonl", &|r| r.line = 0).verdict, Verdict::Loses);
        assert_eq!(old("waits.jsonl", &|r| r.line = 0).verdict, Verdict::Hides);
        assert_eq!(old("phone.jsonl", &|r| r.line = 0).verdict, Verdict::Loses);
        // 番号を振る行が読めないと、取り違える。ほかの行なら、見えないだけ
        let without = |t: &'static str| {
            move |r: &mut Shape| {
                let keep = |v: &mut Value| {
                    if let Some(a) = v["oneOf"].as_array_mut() {
                        a.retain(|k| k["properties"]["t"]["const"] != t);
                    }
                };
                keep(&mut r.reads);
                // 答えの中に入るほう
                if r.reads["$defs"]["Event"].is_object() {
                    keep(&mut r.reads["$defs"]["Event"]);
                }
            }
        };
        for t in [
            "pr_planned",
            "answered",
            "held",
            "flow",
            "spoke",
            "left_kept",
            "pr_stacked",
            "closed",
            "heard",
            "answer_told",
            "pr_written",
            "decided",
        ] {
            assert_eq!(old("events.jsonl", &without(t)).verdict, Verdict::Loses, "{t}");
        }
        assert_eq!(old("queue.jsonl", &without("started")).verdict, Verdict::Loses);
        assert_eq!(old("routines.jsonl", &without("off")).verdict, Verdict::Loses);
        assert_eq!(old("routines.jsonl", &without("wrote")).verdict, Verdict::Loses);
        assert_eq!(old("tickets.jsonl", &without("moved")).verdict, Verdict::Loses);
        for (name, t) in [
            ("sessions.jsonl", "started"),
            ("sessions.jsonl", "stopped"),
            ("sessions.jsonl", "conversation"),
            ("questions.jsonl", "told"),
            ("routines.jsonl", "told"),
            ("tickets.jsonl", "woke"),
            ("inbox.jsonl", "notice"),
            ("subagents.jsonl", "started"),
        ] {
            assert_eq!(old(name, &without(t)).verdict, Verdict::Loses, "{name} {t}");
        }
        // 欄が使われないときも、種類で見る。困らない欄は、欄ごとに書ける
        let field = |t: &'static str, f: &'static str| {
            move |r: &mut Shape| {
                for root in ["", "/$defs/Event"] {
                    let kinds = r.reads.pointer_mut(&format!("{root}/oneOf")).and_then(Value::as_array_mut);
                    for k in kinds.into_iter().flatten().filter(|k| k["properties"]["t"]["const"] == t) {
                        k["properties"].as_object_mut().unwrap().remove(f).unwrap();
                    }
                }
            }
        };
        assert_eq!(old("events.jsonl", &field("pr_planned", "on")).verdict, Verdict::Loses);
        assert_eq!(old("tickets.jsonl", &field("named", "short")).verdict, Verdict::Hides);
        // 渡した skill のバージョンは、起動し直しの一覧に使うだけ。どこで動いているか(作業環境)は、軽くない
        let session = |f: &'static str| {
            move |r: &mut Shape| {
                let rec = r.reads.pointer_mut("/$defs/SessionRec/properties").unwrap();
                rec.as_object_mut().unwrap().remove(f).unwrap();
            }
        };
        assert_eq!(old("sessions.jsonl", &session("skills")).verdict, Verdict::Hides);
        // 人が終わらせたかは、まとめて続きから始めるときに使うだけ
        assert_eq!(old("sessions.jsonl", &session("quit")).verdict, Verdict::Hides);
        assert_eq!(old("sessions.jsonl", &field("stopped", "quit")).verdict, Verdict::Hides);
        assert_eq!(old("sessions.jsonl", &session("environment")).verdict, Verdict::Loses);
        let mut noted = new.clone();
        noted.records.iter_mut().find(|r| r.name == "events.jsonl").unwrap().light.push("pr_planned の on".into());
        let mut before = new.clone();
        field("pr_planned", "on")(before.records.iter_mut().find(|r| r.name == "events.jsonl").unwrap());
        assert_eq!(compare(&before, &noted).verdict, Verdict::Hides);
        // 前の版に無い記録は、数えるだけのものでなければ、失うものがある
        let lacking = |name: &str| {
            let mut old = new.clone();
            old.records.retain(|r| r.name != name);
            compare(&old, &new).verdict
        };
        assert_eq!((lacking("scope.jsonl"), lacking("waits.jsonl")), (Verdict::Loses, Verdict::Hides));
        // もう書かなくなった記録があれば、前の版は古い中身から続ける
        let mut more = new.clone();
        more.records.push(Shape { name: "gone.jsonl".into(), ..new.records[0].clone() });
        assert_eq!(compare(&more, &new).verdict, Verdict::Loses);
        // 1つのファイルを丸ごと読むものに、飛ばせる行は無い
        assert!(new.records.iter().all(|r| !(r.rewritten && r.on_unknown == OnUnknown::Skip)));
        // 書いてある種類が、いまもあるか
        for r in new.records.iter().filter(|r| r.light != ["*"]) {
            for l in &r.light {
                let kind = l.split(" の ").next().unwrap();
                // 種類の無い記録なら、欄の名前
                let there = match r.reads["oneOf"].as_array() {
                    Some(kinds) => kinds.iter().any(|k| k["properties"]["t"]["const"] == kind),
                    None => !r.reads["properties"][kind].is_null(),
                };
                assert!(there, "{} の {l}", r.name);
            }
        }
        assert_eq!(old("tickets.jsonl", &without("named")).verdict, Verdict::Hides);
        for (name, want) in [("banked", Verdict::Hides), ("why", Verdict::Loses)] {
            let a = old("usage.jsonl", &|r| drop(r.reads["properties"].as_object_mut().unwrap().remove(name)));
            assert_eq!(a.verdict, want, "{name}: {a:?}");
        }
        // 丸ごと書き直すものは、知らない欄を消す
        let a = old("push.json", &|r| drop(r.reads["properties"].as_object_mut().unwrap().remove("open")));
        assert_eq!(a.verdict, Verdict::Loses, "{a:?}");
        // 文字の中の言葉
        let a = old("queue.jsonl", &|r| drop(r.reads["$defs"]["Need"]["x-words"].as_array_mut().unwrap().pop()));
        // 使う種類が複数でも、番号を振る種類(started・left)で読めないことを見落とさない
        assert_eq!(a.verdict, Verdict::Loses, "{a:?}");
        let a = old("routines.jsonl", &|r| {
            let when = &mut r.reads["$defs"]["RoutineConfig"]["properties"]["when"];
            when["x-words"].as_array_mut().unwrap().pop();
        });
        assert_eq!(a.verdict, Verdict::Loses, "{a:?}");
    }

    #[test]
    fn what_the_old_version_cannot_read_is_listed() {
        let (old, new) = (with(OnUnknown::Skip, of::<v1::Line>(1)), with(OnUnknown::Skip, of::<v2::Line>(1)));
        let a = compare(&old, &new);
        assert_eq!(a.verdict, Verdict::Hides);
        // 足した種類(named)・足した値(c)・無いことがある欄(why)は行ごと、足した欄(new)は欄だけ
        let all = a.notes.join("\n");
        for want in ["named", "done の why", "の c", "made の new"] {
            assert!(all.contains(want), "{want} が無い: {all}");
        }
        assert!(a.notes[0].contains("named") && !a.notes[0].contains("made の new"), "{all}");
        // 減らした種類は、前の版が読むのに困らない。減らした欄だけを言う
        let back = compare(&with(OnUnknown::Skip, of::<v2::Line>(1)), &old);
        assert_eq!((back.verdict, back.notes.len()), (Verdict::Hides, 1), "{back:?}");
        // 飛ばして困らないと書いていない種類なら、失うものがある
        let mut heavy = new.clone();
        heavy.records[0].light = vec!["made".into()];
        assert_eq!(compare(&old, &heavy).verdict, Verdict::Loses);
        // 覚えていたことを捨てる記録なら、失うものがある
        assert_eq!(compare(&with(OnUnknown::Reset, of::<v1::Line>(1)), &new).verdict, Verdict::Loses);
    }

    #[test]
    fn different_ports_are_told() {
        let (s, mut n) = (shapes(), shapes());
        n.holder += 1;
        assert_eq!(compare(&s, &n).verdict, Verdict::Loses);
        n.holder -= 1;
        n.core += 1;
        assert_eq!(compare(&s, &n).verdict, Verdict::Hides);
    }
}
