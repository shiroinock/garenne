//! 記録の形(どの行に、どの欄があるか)を書き出し、前の版の形と比べて、「前の版に戻すと何が読めなくなるか」を言う。
//!
//! 形は型から作る(手で書くと、足し忘れる)。リポジトリの `schema/records.json` は同じもので、形が変わる PR の差分に出る。
//! 前の版の形は、前の版の `garenne records` に聞く。形が同じで意味だけが変わったものは、ここでは分からない。

use anyhow::{Context, Result, ensure};
use schemars::{JsonSchema, Schema, schema_for};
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
}

/// 1つの記録
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shape {
    pub name: String,
    /// 人に見せる名前
    pub label: String,
    pub on_unknown: OnUnknown,
    pub schema: Value,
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

/// 数えるためだけの記録(読めない行は飛ばし、どの決めごとにも使わない)。比べない
#[cfg(test)]
const COUNTED: &[&str] = &[
    "usage.jsonl",
    "names.jsonl",
    "windows.jsonl",
    "window-gates.jsonl",
    "codex-gates.jsonl",
    "stats.jsonl",
    "doctor.jsonl",
];

pub(crate) fn of<T: JsonSchema>() -> Schema {
    schema_for!(T)
}

pub fn shapes() -> Shapes {
    use OnUnknown::*;
    let one = |name: &str, label: &str, on_unknown, schema: Schema| {
        let mut schema = schema.to_value();
        strip(&mut schema);
        Shape { name: name.into(), label: label.into(), on_unknown, schema }
    };
    Shapes {
        core: crate::proto::VERSION,
        holder: garenne_pty::proto::VERSION,
        records: vec![
            one("tasks/events.jsonl", "タスク", Skip, crate::task::shape()),
            one("projects/decisions.jsonl", "決めたこと", Skip, crate::task::decision_shape()),
            one("tickets.jsonl", "チケット", Skip, crate::ticket::shape()),
            one("questions.jsonl", "質問", Skip, crate::question::shape()),
            one("sessions.jsonl", "セッション", Skip, crate::session::shape()),
            one("inbox.jsonl", "知らせ", Skip, crate::store::shape()),
            one("queue.jsonl", "重い処理の列", Skip, crate::queue::shape()),
            one("routines.jsonl", "定期の作業", Skip, crate::routine::shape()),
            one("waits.jsonl", "リードの待ち", Skip, crate::waits::shape()),
            one("starts.jsonl", "リードを始めた記録", Skip, crate::room::shape()),
            one("subagents.jsonl", "副エージェント", Skip, crate::subagents::shape()),
            one("scope.jsonl", "任せる範囲の表", Careful, crate::scope::shape()),
            one("phone.jsonl", "スマホの登録", Reset, crate::phone::shape()),
            one("operate.jsonl", "スマホの操作の許し", Reset, crate::operate::shape()),
            one("push.json", "スマホの通知の届け先", Reset, crate::push::shape()),
        ],
    }
}

/// 説明を除く(文を直しただけで、形が変わったことにならないように)
fn strip(v: &mut Value) {
    match v {
        Value::Object(m) => {
            // 値が文字列のものだけが説明(その名前の欄なら、値は形)
            for k in ["description", "title", "$schema", "format"] {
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
            add(Verdict::Hides, format!("{}:前の版には無い記録なので、使われない", n.label));
            continue;
        };
        let mut d =
            Diff { old: &o.schema, new: &n.schema, seen: BTreeSet::new(), unread: Vec::new(), lost: Vec::new() };
        d.walk(&o.schema, &n.schema, "");
        if !d.unread.is_empty() {
            let (v, what) = match o.on_unknown {
                OnUnknown::Skip => (Verdict::Hides, "その行は見えなくなる"),
                OnUnknown::Careful => {
                    (Verdict::Hides, "あれば、決めてあったことが分からないとみなし、聞くことが増える")
                }
                OnUnknown::Reset => (Verdict::Loses, "あれば、覚えていたことを全部捨てる(やり直しになる)"),
            };
            add(v, format!("{}:前の版が読めない行がある({})。{what}", n.label, d.unread.join("、")));
        }
        if !d.lost.is_empty() {
            add(Verdict::Hides, format!("{}:前の版が使わない欄がある({})", n.label, d.lost.join("、")));
        }
    }
    Answer { verdict, notes }
}

/// 前の版の garenne に記録の形を聞いて、比べる
pub fn ask(old: &Path) -> Answer {
    match shapes_of(old) {
        Ok(s) => compare(&s, &shapes()),
        Err(e) => Answer { verdict: Verdict::Unknown, notes: vec![format!("{e:#}")] },
    }
}

fn shapes_of(garenne: &Path) -> Result<Shapes> {
    let out = Command::new(garenne).arg("records").stdin(Stdio::null()).output();
    let out = out.with_context(|| format!("前の版を動かせない: {}", garenne.display()))?;
    ensure!(out.status.success(), "前の版は、記録の形を出せない(この仕組みが入る前の版)");
    serde_json::from_slice(&out.stdout).context("前の版の出した形が読めない")
}

pub fn print(a: &Answer) {
    println!(
        "{}",
        match a.verdict {
            Verdict::Clean => "前の版に戻せる",
            Verdict::Hides => "前の版に戻せる。戻しているあいだ、見えなくなるものがある(新しい版に戻れば、また見える)",
            Verdict::Unknown => "前の版に戻せるか、分からない",
            Verdict::Loses => "前の版に戻すと、失うものがある",
        }
    );
    a.notes.iter().for_each(|n| println!("- {n}"));
}

struct Diff<'a> {
    old: &'a Value,
    new: &'a Value,
    /// もう比べた組(自分を含む型で、回り続けないように)
    seen: BTreeSet<(String, String)>,
    /// あると、行ごと読めないもの
    unread: Vec<String>,
    /// 読み飛ばされる欄
    lost: Vec<String>,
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
    match &v["additionalProperties"] {
        Value::Bool(false) => out.closed = true,
        m @ Value::Object(_) => out.map = Some(m.clone()),
        _ => {}
    }
    for one in ["oneOf", "anyOf"].iter().flat_map(|k| v[k].as_array().into_iter().flatten()) {
        let mut f = Flat::default();
        flat(root, one, &mut f);
        let plain = f.props.is_empty() && f.kinds.is_empty() && f.items.is_none() && f.map.is_none();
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
        (true, Some(k)) if f.required.len() == 1 => k.clone(),
        _ => f.types.iter().cloned().collect::<Vec<_>>().join("|"),
    }
}

impl Diff<'_> {
    fn walk(&mut self, old: &Value, new: &Value, at: &str) {
        if let (Some(o), Some(n)) = (old["$ref"].as_str(), new["$ref"].as_str())
            && !self.seen.insert((o.into(), n.into()))
        {
            return;
        }
        let (mut o, mut n) = (Flat::default(), Flat::default());
        flat(self.old, old, &mut o);
        flat(self.new, new, &mut n);
        self.compare(&o, &n, at);
    }

    fn compare(&mut self, o: &Flat, n: &Flat, at: &str) {
        let here = |k: &str| if at.is_empty() { k.to_string() } else { format!("{at} の {k}") };
        // 何でもよい形(版の無い値など)は、何が来ても読める
        let any = |f: &Flat| f.types.is_empty() && f.kinds.is_empty() && f.values.is_empty() && f.props.is_empty();
        if any(o) {
            return;
        }
        if !o.values.is_empty() || !n.values.is_empty() {
            if n.values.is_empty() && !n.types.is_empty() && n.kinds.is_empty() {
                self.unread.push(here("決まっていない値"));
            }
            for v in n.values.difference(&o.values) {
                self.unread.push(here(v));
            }
        }
        let widened = |t: &&String| !(t.as_str() == "integer" && o.types.contains("number"));
        if o.kinds.is_empty() {
            for t in n.types.difference(&o.types).filter(widened) {
                self.unread.push(here(if t == "null" { "空の値" } else { t }));
            }
        } else if n.types.contains("null") && !o.types.contains("null") {
            self.unread.push(here("空の値"));
        }
        for (k, p) in &n.props {
            match (o.props.get(k), &o.map) {
                (Some(q), _) => self.walk(q, p, &here(k)),
                (None, Some(q)) => self.walk(q, p, &here(k)),
                (None, None) if o.closed => self.unread.push(here(k)),
                (None, None) => self.lost.push(here(k)),
            }
        }
        // 前の版には要る欄が、無いことがある
        for k in o.required.difference(&n.required) {
            self.unread.push(here(&format!("{k} の無い行")));
        }
        if let (Some(q), Some(p)) = (&o.items, &n.items) {
            self.walk(q, p, at);
        }
        if let (Some(q), Some(p)) = (&o.map, &n.map) {
            self.walk(q, p, at);
        }
        for (k, p) in &n.kinds {
            let name = k.rsplit_once('=').map_or(k.as_str(), |(_, v)| v);
            match o.kinds.get(k) {
                Some(q) => self.walk(q, p, &here(name)),
                // 1つの形だったものが、選べるようになった
                None if o.kinds.is_empty() => {
                    let mut f = Flat::default();
                    flat(self.new, p, &mut f);
                    self.compare(o, &f, at);
                }
                None => self.unread.push(here(name)),
            }
        }
        // 選べたものが、1つの形になった
        if n.kinds.is_empty() && !o.kinds.is_empty() && !n.props.is_empty() && o.props.is_empty() {
            match o.kinds.get(&key(n)) {
                Some(q) => {
                    let mut f = Flat::default();
                    flat(self.old, q, &mut f);
                    self.compare(&f, n, at);
                }
                None => self.unread.push(here(&key(n))),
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
        crate::screen::check_file("schema/records.json", &(serde_json::to_string_pretty(&shapes()).unwrap() + "\n"));
    }

    /// `garenne doctor` が確かめる記録は、どれも比べるか、数えるためだけだと言ってあるか
    #[test]
    fn every_record_is_covered() {
        let known: Vec<String> = shapes().records.into_iter().map(|r| r.name).collect();
        for name in crate::doctor::names() {
            assert!(known.iter().any(|k| k == name) || COUNTED.contains(&name), "{name} の形を records.rs に足す");
        }
    }

    #[test]
    fn a_version_can_go_back_to_itself() {
        let s = shapes();
        assert_eq!(compare(&s, &s), Answer { verdict: Verdict::Clean, notes: vec![] });
    }

    /// 本物の形でも、種類・欄・値が増えたことに気付くか
    #[test]
    fn additions_to_the_real_records_are_noticed() {
        let new = shapes();
        let note = |change: &dyn Fn(&mut Value)| {
            let mut old = new.clone();
            change(&mut old.records.iter_mut().find(|r| r.name == "tickets.jsonl").unwrap().schema);
            let a = compare(&old, &new);
            assert_eq!(a.verdict, Verdict::Hides, "{a:?}");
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
        assert!(field.contains("使わない欄がある(named の short)"), "{field}");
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

    fn with(on_unknown: OnUnknown, schema: Schema) -> Shapes {
        let rec = Shape { name: "x".into(), label: "見本".into(), on_unknown, schema: schema.to_value() };
        Shapes { core: 1, holder: 1, records: vec![rec] }
    }

    #[test]
    fn what_the_old_version_cannot_read_is_listed() {
        let (old, new) = (with(OnUnknown::Skip, of::<v1::Line>()), with(OnUnknown::Skip, of::<v2::Line>()));
        let a = compare(&old, &new);
        assert_eq!(a.verdict, Verdict::Hides);
        // 足した種類(named)・足した値(c)・無いことがある欄(why)は行ごと、足した欄(new)は欄だけ
        let all = a.notes.join("\n");
        for want in ["named", "done の why", "の c", "made の new"] {
            assert!(all.contains(want), "{want} が無い: {all}");
        }
        assert!(a.notes[0].contains("named") && !a.notes[0].contains("made の new"), "{all}");
        // 減らしたものは、前の版が読むのに困らない
        assert_eq!(compare(&with(OnUnknown::Skip, of::<v2::Line>()), &old).verdict, Verdict::Clean, "{all}");
        // 覚えていたことを捨てる記録なら、失うものがある
        assert_eq!(compare(&with(OnUnknown::Reset, of::<v1::Line>()), &new).verdict, Verdict::Loses);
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
