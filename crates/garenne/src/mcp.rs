//! 標準入出力で話す MCP サーバー。公開する道具だけを列挙し、権限と内容は CLI と同じ本体が確かめる。

use crate::client;
use crate::proto::{Kind, Op, TaskAct};
use crate::ticket::{Priority, TicketAct};
use anyhow::{Context, Result, bail};
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::Path;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Ask {
    /// 人に選んでほしいことを1行で
    question: String,
    /// 答えごとに1行
    #[schemars(length(min = 2, max = 8))]
    choices: Vec<String>,
    /// 対象、聞く理由、答えごとの結果と不利益、自分の見立て
    background: String,
    /// 答えが届くまで止める作業だけを1行で
    blocks: String,
    /// 担当が複数ならチケット ID
    ticket: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Notify {
    kind: Kind,
    /// 伝える本文
    body: String,
    /// 担当が複数ならチケット ID
    ticket: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Plan {
    /// タスク ID
    task: String,
    action: PlanAction,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PlanAction {
    Add {
        title: String,
        /// チケットの後続 PR があれば true、最後なら false
        more: bool,
        ticket: Option<String>,
        /// 積む先の予定番号
        on: Option<u32>,
    },
    Drop {
        /// 取りやめる予定番号
        n: u32,
    },
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct List {
    /// 済み・取りやめも含める
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Add {
    title: String,
    body: String,
    short: Option<String>,
    change: Option<String>,
    #[serde(default)]
    priority: Priority,
    /// 先に済ませるチケットの ID
    #[serde(default)]
    after: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Finish {
    id: String,
    /// 済んだとする根拠
    why: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Step {
    /// タスク ID
    task: String,
    /// 動かした段の番号
    run: u32,
}

// ticket show・list は、CLI と同じく本体から一覧を受けて必要な行だけを返す
enum Query {
    Send(Op),
    Show(String),
    List(bool),
}

struct Tool {
    name: &'static str,
    definition: Value,
    decode: Box<dyn Fn(Value) -> Result<Query>>,
}

fn tool<T: DeserializeOwned + JsonSchema + 'static>(
    name: &'static str,
    description: &str,
    always: bool,
    convert: fn(T) -> Result<Query>,
) -> Tool {
    let settings = SchemaSettings::default().with(|s| s.inline_subschemas = true);
    let schema = settings.into_generator().into_root_schema_for::<T>();
    let mut definition = json!({"name":name,"description":description,"inputSchema":schema});
    if always {
        definition["_meta"] = json!({"anthropic/alwaysLoad": true});
    }
    Tool { name, definition, decode: Box::new(move |args| convert(serde_json::from_value(args)?)) }
}

fn tools() -> Vec<Tool> {
    use Query::Send;
    vec![
        tool(
            "ask_human",
            "人に案を選んでもらう。質問を画面に出し、答えは後で受信箱に届く。",
            true,
            |a: Ask| {
                Ok(Send(Op::Ask {
                    question: a.question,
                    choices: a.choices,
                    background: Some(a.background),
                    blocks: Some(a.blocks),
                    ticket: a.ticket,
                }))
            },
        ),
        // 許しを聞く ask_permission は専用の頼みが入ってからここに足す
        tool(
            "notify_desk",
            "上の担当（リードか窓口）に知らせる、報告する、質問する。",
            true,
            |a: Notify| {
                client::check_notice(&a.body)?;
                Ok(Send(Op::NotifyUp { kind: a.kind, body: a.body, ticket: a.ticket }))
            },
        ),
        tool(
            "read_inbox",
            "自分に届いた未読の知らせを読み、読んだところまで済みにする。",
            false,
            |_: Empty| Ok(Send(Op::Inbox)),
        ),
        tool("show_task", "タスク ID で担当や PR の予定、進み具合を見る。", false, |a: Id| {
            Ok(Send(Op::Task { id: a.id }))
        }),
        tool(
            "plan_pr",
            "タスクで出す PR の予定を足す、または未作成の予定を取りやめる。",
            false,
            |a: Plan| {
                let act = match a.action {
                    PlanAction::Add { title, more, ticket, on } => {
                        TaskAct::Plan { title, more: Some(more), ticket, on, also: vec![] }
                    }
                    PlanAction::Drop { n } => TaskAct::Drop { n },
                };
                Ok(Send(Op::TaskAct { id: a.task, act }))
            },
        ),
        tool("show_ticket", "チケット ID で依頼の内容と経緯を見る。", false, |a: Id| {
            Ok(Query::Show(a.id))
        }),
        tool("list_tickets", "チケットの一覧を見る。", false, |a: List| Ok(Query::List(a.all))),
        tool("add_ticket", "現在のリポジトリに別の仕事の候補を書く。", false, |a: Add| {
            let cwd = std::env::current_dir()?
                .into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            Ok(Send(Op::Ticket {
                act: TicketAct::Add {
                    title: a.title,
                    body: Some(a.body),
                    short: a.short,
                    change: a.change,
                    cwd,
                    priority: a.priority,
                    after: a.after,
                    said: None,
                },
            }))
        }),
        tool(
            "finish_ticket",
            "PR の無い仕事が済んだことを根拠と一緒に伝える。",
            false,
            |a: Finish| Ok(Send(Op::Ticket { act: TicketAct::Done { id: a.id, why: Some(a.why), anyway: false } })),
        ),
        tool("finish_step", "ワークフローで動かした段の結果を出す。", false, |a: Step| {
            Ok(Send(Op::TaskAct { id: a.task, act: TaskAct::FlowDone { run: a.run } }))
        }),
        tool(
            "show_scope",
            "人に聞くか、自分で進めるか迷ったときに任せる範囲を見る。",
            false,
            |_: Empty| Ok(Send(Op::Scope { act: crate::scope::ScopeAct::Show })),
        ),
    ]
}

async fn call(sock: &Path, tools: &[Tool], params: &Value) -> Result<String> {
    let name = params["name"].as_str().context("name が無い")?;
    let tool = tools.iter().find(|t| t.name == name).context("その道具は無い")?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        bail!("arguments はオブジェクトで渡す");
    }
    let query = (tool.decode)(args)?;
    if let Query::Send(op) = query {
        return Ok(serde_json::to_string(&client::request_tool(sock, op).await?)?);
    }
    let mut res = client::request_tool(sock, Op::Ticket { act: TicketAct::List }).await?;
    if let Some(tickets) = &mut res.tickets {
        match query {
            Query::Show(id) => {
                tickets.retain(|t| t.id == id);
                if tickets.is_empty() {
                    bail!("チケット {id} が無い");
                }
            }
            Query::List(false) => tickets.retain(|t| !t.state.closed()),
            _ => {}
        }
    }
    Ok(serde_json::to_string(&res)?)
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
}

async fn respond(sock: &Path, tools: &[Tool], line: &[u8]) -> Option<Value> {
    let Ok(msg) = serde_json::from_slice::<Value>(line) else {
        return Some(error(Value::Null, -32700, "JSON が読めない"));
    };
    if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return Some(error(Value::Null, -32600, "JSON-RPC の頼みが読めない"));
    }
    // notifications/initialized などの通知には答えない
    let id = msg.get("id")?.clone();
    let params = &msg["params"];
    let result = match msg["method"].as_str()? {
        "initialize" => {
            let version = match params["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18")) => v,
                _ => "2025-11-25",
            };
            json!({"protocolVersion":version, "capabilities":{"tools":{}},
                   "serverInfo":{"name":"garenne","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools.iter().map(|t| &t.definition).collect::<Vec<_>>()}),
        "tools/call" => {
            let (text, failed) = match call(sock, tools, params).await {
                Ok(text) => (text, false),
                Err(e) => (crate::visible(&format!("{e:#}")), true),
            };
            json!({"content":[{"type":"text","text":text}], "isError":failed})
        }
        _ => return Some(error(id, -32601, "そのメソッドは無い")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

/// 一覧を見るだけでは本体を立てない。印が無ければ、名前を知っていても呼べない
pub async fn serve(sock: &Path) -> Result<()> {
    let tools = if client::caller_session().is_some() { tools() } else { vec![] };
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if let Some(reply) = respond(sock, &tools, &line).await {
            serde_json::to_writer(&mut out, &reply)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
}

#[test]
fn schema_matches_tools() {
    let definitions: Vec<_> = tools().into_iter().map(|t| t.definition).collect();
    crate::screen::check_file("schema/mcp.json", &(serde_json::to_string_pretty(&definitions).unwrap() + "\n"));
}
