//! 画面用の口の JSON Schema から、画面(Swift)の型を書き出す(試験から呼ぶ)。
//!
//! 汎用の生成器ではなく、この口の Schema に出てくる形だけを扱う(外の道具の版で出力が変わらないように):
//! - 文字列の列挙(`enum`、または `const` と `enum` を並べた `oneOf`)→ `enum X: String`
//! - オブジェクト → `struct`
//! - タグ付きの union(`oneOf` のどれにも、`const` の付いた同じ項目がある)→ 値付きの `enum`。共通の項目(`properties`)
//!   があれば、それを持つ `struct` と、タグの項目の名前の `enum` に分ける
//!
//! 知らない形に出会ったら panic する(黙って変な型を書かないように)。

use serde_json::{Map, Value};
use std::fmt::Write;

const HOW: &str = "\
// 書き出し直すには、リポジトリで GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema を流す。

import Foundation
";

/// 型の決まっていない JSON の値(describe の Schema など)
const JSON_VALUE: &str = r#"
/// 型の決まっていない JSON の値
indirect enum JSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() {
            self = .null
        } else if let v = try? c.decode(Bool.self) {
            self = .bool(v)
        } else if let v = try? c.decode(Double.self) {
            self = .number(v)
        } else if let v = try? c.decode(String.self) {
            self = .string(v)
        } else if let v = try? c.decode([JSONValue].self) {
            self = .array(v)
        } else {
            self = .object(try c.decode([String: JSONValue].self))
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .object(let v): try c.encode(v)
        }
    }
}
"#;

/// 項目の値を読み書きするための鍵(タグ付きの union で、タグを読むのに使う)
const TAG_KEY: &str = r#"
/// タグ付きの union のタグを読み書きする鍵
private struct TagKey: CodingKey {
    var stringValue: String
    var intValue: Int? { nil }
    init(_ s: String) { stringValue = s }
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}
"#;

/// `from` は Schema のファイル。`revision` は、画面が hello で伝える版(本体の口の版。版の無い口なら無し)
pub fn generate(schema: &Value, from: &str, revision: Option<u32>) -> String {
    let defs = schema["$defs"].as_object().expect("$defs が無い");
    let mut out = format!("// {from} から書き出したもの。手で直さない。\n{HOW}");
    if let Some(revision) = revision {
        writeln!(out, "\n/// 画面用の口の版(画面が hello で伝える)\nlet screenRevision: UInt32 = {revision}").unwrap();
    }
    for (name, def) in defs {
        out.push('\n');
        out.push_str(&def_type(name, def));
    }
    // 使わない型は書かない
    for (used, part) in [("JSONValue", JSON_VALUE), ("TagKey", TAG_KEY)] {
        if out.contains(used) {
            out.push_str(part);
        }
    }
    out
}

fn def_type(name: &str, def: &Value) -> String {
    if let Some(cases) = string_enum(def) {
        return string_enum_type(name, def, &cases);
    }
    if let Some(variants) = def["oneOf"].as_array() {
        return union_type(name, def, variants);
    }
    if def.get("properties").is_some() {
        return struct_type(name, def, &[]);
    }
    panic!("知らない形の型: {name}: {def}");
}

/// 文字列の列挙なら、値と説明の組を返す
fn string_enum(def: &Value) -> Option<Vec<(String, Option<String>)>> {
    if let Some(vals) = def["enum"].as_array() {
        return Some(vals.iter().map(|v| (v.as_str().expect("文字列でない列挙").to_string(), None)).collect());
    }
    let mut out = Vec::new();
    for v in def["oneOf"].as_array()? {
        // 説明の無い値は、まとめて1つの `enum` になっている
        if v.get("enum").is_some() {
            out.extend(string_enum(v)?);
        } else {
            let c = v.get("const")?.as_str()?;
            out.push((c.to_string(), v["description"].as_str().map(String::from)));
        }
    }
    Some(out)
}

fn doc(out: &mut String, indent: &str, d: Option<&str>) {
    for line in d.into_iter().flat_map(str::lines) {
        writeln!(out, "{indent}/// {line}").unwrap();
    }
}

fn camel(s: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn pascal(s: &str) -> String {
    let c = camel(s);
    let mut it = c.chars();
    it.next().map(|f| f.to_uppercase().chain(it).collect()).unwrap_or_default()
}

fn string_enum_type(name: &str, def: &Value, cases: &[(String, Option<String>)]) -> String {
    let mut out = String::new();
    doc(&mut out, "", def["description"].as_str());
    writeln!(out, "enum {name}: String, Codable, Equatable, Sendable, CaseIterable {{").unwrap();
    for (v, d) in cases {
        doc(&mut out, "    ", d.as_deref());
        let c = camel(v);
        if c == *v {
            writeln!(out, "    case {c}").unwrap();
        } else {
            writeln!(out, "    case {c} = \"{v}\"").unwrap();
        }
    }
    out.push_str("}\n");
    out
}

/// 項目の Swift の型。`required` でなければ Optional にする
fn field_type(p: &Value, required: bool) -> String {
    let (base, nullable) = base_type(p);
    if nullable || !required { format!("{base}?") } else { base }
}

/// (型, null を取れるか)
fn base_type(p: &Value) -> (String, bool) {
    if let Some(r) = p["$ref"].as_str() {
        return (r.rsplit('/').next().unwrap().to_string(), false);
    }
    if let Some(any) = p["anyOf"].as_array() {
        let non_null: Vec<&Value> = any.iter().filter(|v| v["type"] != "null").collect();
        assert!(non_null.len() == 1 && any.len() == 2, "知らない anyOf: {p}");
        return (base_type(non_null[0]).0, true);
    }
    let (ty, nullable) = match &p["type"] {
        Value::String(t) => (t.as_str(), false),
        Value::Array(ts) => {
            let non_null: Vec<&str> = ts.iter().filter_map(Value::as_str).filter(|t| *t != "null").collect();
            assert!(non_null.len() == 1, "知らない type: {p}");
            (non_null[0], ts.len() == 2)
        }
        Value::Null => return ("JSONValue".into(), false),
        _ => panic!("知らない type: {p}"),
    };
    let base = match ty {
        "string" => "String".into(),
        "boolean" => "Bool".into(),
        "number" => "Double".into(),
        "integer" => match p["format"].as_str() {
            Some("uint64") => "UInt64".into(),
            Some("uint32") => "UInt32".into(),
            Some("uint16") => "UInt16".into(),
            Some("int64") => "Int64".into(),
            Some("int32") => "Int32".into(),
            f => panic!("知らない整数の形: {f:?}"),
        },
        "array" => format!("[{}]", base_type(&p["items"]).0),
        "object" => match p.get("additionalProperties") {
            Some(v) if v.is_object() => format!("[String: {}]", base_type(v).0),
            _ => panic!("知らない object: {p}"),
        },
        t => panic!("知らない type: {t}"),
    };
    (base, nullable)
}

/// 項目の一覧(名前の順。`skip` の項目は除く)
fn fields<'a>(def: &'a Value, skip: &[&str]) -> Vec<(&'a str, &'a Value, bool)> {
    let req: Vec<&str> =
        def["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let props: &Map<String, Value> = def["properties"].as_object().expect("properties が無い");
    props
        .iter()
        .filter(|(k, _)| !skip.contains(&k.as_str()))
        .map(|(k, v)| (k.as_str(), v, req.contains(&k.as_str())))
        .collect()
}

fn write_fields(out: &mut String, fs: &[(&str, &Value, bool)]) {
    for (k, v, req) in fs {
        doc(out, "    ", v["description"].as_str());
        writeln!(out, "    var {}: {}", camel(k), field_type(v, *req)).unwrap();
    }
}

fn write_coding_keys(out: &mut String, fs: &[(&str, &Value, bool)]) {
    if fs.iter().all(|(k, _, _)| camel(k) == *k) {
        return;
    }
    out.push_str("\n    enum CodingKeys: String, CodingKey {\n");
    for (k, _, _) in fs {
        let c = camel(k);
        if c == *k {
            writeln!(out, "        case {c}").unwrap();
        } else {
            writeln!(out, "        case {c} = \"{k}\"").unwrap();
        }
    }
    out.push_str("    }\n");
}

fn struct_type(name: &str, def: &Value, skip: &[&str]) -> String {
    let mut out = String::new();
    doc(&mut out, "", def["description"].as_str());
    writeln!(out, "struct {name}: Codable, Equatable, Sendable {{").unwrap();
    let fs = fields(def, skip);
    write_fields(&mut out, &fs);
    write_coding_keys(&mut out, &fs);
    out.push_str("}\n");
    out
}

/// タグ付きの union。タグは、どの選びにも `const` で出てくる項目
fn union_type(name: &str, def: &Value, variants: &[Value]) -> String {
    let tag = variants[0]["properties"]
        .as_object()
        .and_then(|p| p.iter().find(|(_, v)| v.get("const").is_some()).map(|(k, _)| k.clone()))
        .unwrap_or_else(|| panic!("タグが無い union: {name}"));
    let mut out = String::new();
    // 共通の項目があれば、それを持つ struct と、タグの項目の名前の enum に分ける
    let common = def.get("properties").is_some();
    let enum_name = if common { format!("{name}{}", pascal(&tag)) } else { name.to_string() };
    if common {
        let fs = fields(def, &[]);
        doc(&mut out, "", def["description"].as_str());
        writeln!(out, "struct {name}: Codable, Equatable, Sendable {{").unwrap();
        write_fields(&mut out, &fs);
        writeln!(out, "    var {}: {enum_name}", camel(&tag)).unwrap();
        // 自前のデコードを書くと、項目ごとの init が作られないので書く
        let params: Vec<String> = fs
            .iter()
            .map(|(k, v, req)| format!("{}: {}", camel(k), field_type(v, *req)))
            .chain([format!("{}: {enum_name}", camel(&tag))])
            .collect();
        writeln!(out, "\n    init({}) {{", params.join(", ")).unwrap();
        for (k, _, _) in &fs {
            writeln!(out, "        self.{0} = {0}", camel(k)).unwrap();
        }
        writeln!(out, "        self.{0} = {0}\n    }}", camel(&tag)).unwrap();
        out.push_str("\n    init(from decoder: Decoder) throws {\n");
        out.push_str("        let c = try decoder.container(keyedBy: TagKey.self)\n");
        for (k, v, req) in &fs {
            let (base, nullable) = base_type(v);
            let m = if nullable || !req { "decodeIfPresent" } else { "decode" };
            writeln!(out, "        {} = try c.{m}({base}.self, forKey: TagKey(\"{k}\"))", camel(k)).unwrap();
        }
        writeln!(out, "        {} = try {enum_name}(from: decoder)", camel(&tag)).unwrap();
        out.push_str("    }\n\n    func encode(to encoder: Encoder) throws {\n");
        out.push_str("        var c = encoder.container(keyedBy: TagKey.self)\n");
        for (k, v, req) in &fs {
            let (_, nullable) = base_type(v);
            let m = if nullable || !req { "encodeIfPresent" } else { "encode" };
            writeln!(out, "        try c.{m}({}, forKey: TagKey(\"{k}\"))", camel(k)).unwrap();
        }
        writeln!(out, "        try {}.encode(to: encoder)", camel(&tag)).unwrap();
        out.push_str("    }\n}\n\n");
    } else {
        doc(&mut out, "", def["description"].as_str());
    }

    // 選びごとの値:$ref ならその型、項目があれば選びごとの struct、無ければ値なし
    struct Case {
        tag_value: String,
        case_name: String,
        payload: Option<String>,
        doc: Option<String>,
    }
    let mut cases = Vec::new();
    let mut payloads = String::new();
    for v in variants {
        let tv = v["properties"][&tag]["const"].as_str().unwrap_or_else(|| panic!("タグの値が無い: {v}")).to_string();
        let payload = if let Some(r) = v["$ref"].as_str() {
            Some(r.rsplit('/').next().unwrap().to_string())
        } else if v["properties"].as_object().is_some_and(|p| p.len() > 1) {
            let pname = format!("{name}{}", pascal(&tv));
            payloads.push('\n');
            payloads.push_str(&struct_type(&pname, v, &[&tag]));
            Some(pname)
        } else {
            None
        };
        cases.push(Case {
            case_name: camel(&tv),
            tag_value: tv,
            payload,
            doc: v["description"].as_str().map(String::from),
        });
    }

    if common {
        doc(&mut out, "", Some(&format!("`{name}` の `{tag}` と、選びごとの項目")));
    }
    writeln!(out, "enum {enum_name}: Codable, Equatable, Sendable {{").unwrap();
    for c in &cases {
        doc(&mut out, "    ", c.doc.as_deref());
        match &c.payload {
            Some(p) => writeln!(out, "    case {}({p})", c.case_name).unwrap(),
            None => writeln!(out, "    case {}", c.case_name).unwrap(),
        }
    }
    out.push_str("\n    init(from decoder: Decoder) throws {\n");
    out.push_str("        let c = try decoder.container(keyedBy: TagKey.self)\n");
    writeln!(out, "        let tag = try c.decode(String.self, forKey: TagKey(\"{tag}\"))").unwrap();
    out.push_str("        switch tag {\n");
    for c in &cases {
        match &c.payload {
            Some(p) => {
                writeln!(out, "        case \"{}\": self = .{}(try {p}(from: decoder))", c.tag_value, c.case_name)
            }
            None => writeln!(out, "        case \"{}\": self = .{}", c.tag_value, c.case_name),
        }
        .unwrap();
    }
    writeln!(
        out,
        "        default:\n            throw DecodingError.dataCorruptedError(forKey: TagKey(\"{tag}\"), in: c, debugDescription: \"知らない {tag}: \\(tag)\")"
    )
    .unwrap();
    out.push_str("        }\n    }\n\n    func encode(to encoder: Encoder) throws {\n");
    out.push_str("        var c = encoder.container(keyedBy: TagKey.self)\n");
    out.push_str("        switch self {\n");
    for c in &cases {
        match &c.payload {
            Some(_) => writeln!(
                out,
                "        case .{}(let v):\n            try c.encode(\"{}\", forKey: TagKey(\"{tag}\"))\n            try v.encode(to: encoder)",
                c.case_name, c.tag_value
            ),
            None => writeln!(out, "        case .{}:\n            try c.encode(\"{}\", forKey: TagKey(\"{tag}\"))", c.case_name, c.tag_value),
        }
        .unwrap();
    }
    out.push_str("        }\n    }\n}\n");
    out.push_str(&payloads);
    out
}
