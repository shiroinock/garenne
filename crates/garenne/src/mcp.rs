//! 標準入出力で話す MCP サーバー。公開する道具だけを列挙し、権限と内容は CLI と同じ本体が確かめる。

use crate::client;
use crate::proto::{Kind, Op, TaskAct};
use crate::session::Agent;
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
    #[schemars(length(min = 2, max = 8))]
    choices: Vec<Pick>,
    /// 課題(いま、読む人が困っていること)と、自分の見立て(案ごとの効果は choices に)
    background: String,
    /// 決めるのに初めから要らないこと。閉じて出て、開けば読める
    detail: Option<String>,
    /// 答えが届くまで止める作業だけを1行で
    blocks: String,
    /// 担当しているチケットが複数ならチケット ID
    ticket: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Pick {
    /// 案の名前
    name: String,
    /// 選ぶと何が起きるか。困ることも
    effect: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Permission {
    /// PR の URL・チケットの ID・文。PR の題や検査の結果は本体が書く
    target: String,
    /// 聞くこと1つを「古いブランチを消していいですか?」のように「…していいですか?」で終わる1文で
    question: String,
    /// 課題:いま、読む人が困っていること
    problem: String,
    /// 聞く理由
    #[schemars(schema_with = "reasons")]
    reasons: Vec<String>,
    /// 「いいよ」のあとに、自分がすること
    if_yes: String,
    /// 「だめ」の効果:読む人に起きること
    if_no: String,
    /// 答えが無いまま:wait(待ち続ける)か、取り下げる時刻(18:00 か 2027-01-02 09:00 の形)
    silence: String,
    /// 「いいよ」の効果:読む人に起きること
    change: String,
    /// 「いいよ」のとき困ること。無ければ「無い」
    harm: String,
    /// 担当しているチケットが複数ならチケット ID
    ticket: Option<String>,
}

/// 任せる範囲の決まりの名前。いまの表で人に聞くものか・対象に当たるかは、本体が確かめる
fn reasons(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let names: Vec<_> = crate::scope::RULES.iter().map(|r| r.name).collect();
    schemars::json_schema!({"type":"array", "minItems":1, "items":{"type":"string", "enum":names}})
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Notify {
    /// info は返事の要らない知らせ、report は完了・マージできる報告、question は任せる範囲の相談
    kind: Kind,
    /// 伝える本文
    body: String,
    /// 担当しているチケットが複数ならチケット ID
    ticket: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Inbox {
    /// 前の返答を最後まで読めたら、その末尾にある ack を渡す
    ack: Option<u64>,
    /// 本文の続きがあるとき、前の返答の next をそのまま渡す
    next: Option<Cursor>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Cursor {
    seq: u64,
    offset: usize,
}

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
    /// 一覧に出す短い名前(12字まで)
    short: Option<String>,
    /// 済むと人にとって何が変わるか。内輪の言葉やファイル名を使わず1文で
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
struct StartIn {
    /// 作業環境の名前(list_environments で見る)
    environment: String,
    /// 最初に頼むこと
    prompt: String,
    /// この Mac の環境なら要る。クラウドの環境なら、環境で決まるので書かなくてよい
    agent: Option<Agent>,
    model: Option<String>,
    effort: Option<String>,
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
    Send(Box<Op>),
    Permission(Box<Op>),
    Inbox(Inbox),
    Show(String),
    List(bool),
    Environments,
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

/// MCP サーバーを立てた場所
fn here() -> Result<String> {
    let dir = std::env::current_dir()?.into_os_string().into_string();
    dir.map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))
}

fn tools() -> Vec<Tool> {
    fn send(op: Op) -> Query {
        Query::Send(Box::new(op))
    }
    vec![
        tool(
            "ask_human",
            "人に案を選んでもらう。質問を画面に出し、答えは後で受信箱に届く。",
            true,
            |a: Ask| {
                let (choices, effects) = a.choices.into_iter().map(|c| (c.name, c.effect)).unzip();
                Ok(send(Op::Ask {
                    question: a.question,
                    choices,
                    effects,
                    background: Some(a.background),
                    detail: a.detail,
                    blocks: Some(a.blocks),
                    ticket: a.ticket,
                }))
            },
        ),
        tool(
            "ask_permission",
            "人に許しを聞く。返る text の全部を、変えずに返事に貼る。答えは後で受信箱に届く。",
            true,
            |a: Permission| {
                let draft = crate::permission::Draft {
                    target: a.target,
                    what: a.question,
                    reasons: a.reasons,
                    yes: a.if_yes,
                    no: a.if_no,
                    silence: a.silence,
                    change: a.change,
                    harm: a.harm,
                    trouble: a.problem,
                };
                Ok(Query::Permission(Box::new(Op::AskPermit { draft, ticket: a.ticket })))
            },
        ),
        tool(
            "notify_desk",
            "上の相手（タスクリードかメインエージェント）に知らせる、報告する、質問する。",
            true,
            |a: Notify| {
                client::check_notice(&a.body)?;
                Ok(send(Op::NotifyUp { kind: a.kind, body: a.body, ticket: a.ticket }))
            },
        ),
        tool(
            "read_inbox",
            "自分の未読の知らせを読む。返答末尾の next で続きを読み、ack で読んだ分を済みにする。",
            false,
            |a: Inbox| Ok(Query::Inbox(a)),
        ),
        tool(
            "show_task",
            "タスク ID でタスクリードや PR の予定、進み具合を見る。",
            false,
            |a: Id| Ok(send(Op::Task { id: a.id })),
        ),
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
                Ok(send(Op::TaskAct { id: a.task, act }))
            },
        ),
        tool("show_ticket", "チケット ID で依頼の内容と経緯を見る。", false, |a: Id| {
            Ok(Query::Show(a.id))
        }),
        tool("list_tickets", "チケットの一覧を見る。", false, |a: List| Ok(Query::List(a.all))),
        tool("add_ticket", "現在のリポジトリに別の仕事の候補を書く。", false, |a: Add| {
            crate::ticket::check_description(Some(&a.body))?;
            let cwd = here()?;
            Ok(send(Op::Ticket {
                act: TicketAct::Add {
                    title: a.title,
                    body: Some(a.body),
                    short: a.short,
                    change: a.change,
                    cwd,
                    priority: a.priority,
                    after: a.after,
                    said: None,
                    // どこでできるかは、このツールでは聞かない(書かれるまで、クラウドには出ない)
                    place: Default::default(),
                },
            }))
        }),
        tool(
            "finish_ticket",
            "PR の無い仕事が済んだことを根拠と一緒に伝える。",
            false,
            |a: Finish| Ok(send(Op::Ticket { act: TicketAct::Done { id: a.id, why: Some(a.why), anyway: false } })),
        ),
        tool("finish_step", "ワークフローで動かした段の結果を出す。", false, |a: Step| {
            Ok(send(Op::TaskAct { id: a.task, act: TaskAct::FlowDone { run: a.run } }))
        }),
        tool(
            "list_environments",
            "セッションを動かせる作業環境(この Mac・クラウド)の、名前・種類・リポジトリを見る。",
            false,
            |_: Empty| Ok(Query::Environments),
        ),
        tool(
            "start_session",
            "作業環境を指して、エージェントのセッションをペインで始める。返る session が ID。クラウドのセッションには通知が届かないので、続きは人がペインで話す。",
            false,
            |a: StartIn| {
                let env = std::env::vars_os();
                let (cols, rows) = garenne_pty::client::terminal_size();
                Ok(send(Op::StartIn {
                    environment: a.environment,
                    agent: a.agent,
                    model: a.model,
                    effort: a.effort,
                    prompt: Some(a.prompt),
                    cwd: here()?,
                    env: env.filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect(),
                    cols,
                    rows,
                    role: None,
                    no_role: true,
                }))
            },
        ),
        tool(
            "show_scope",
            "人に聞くか、自分で進めるか迷ったときに任せる範囲を見る。",
            false,
            |_: Empty| Ok(send(Op::Scope { act: crate::scope::ScopeAct::Show })),
        ),
    ]
}

/// 出力が途中で切れても、届いていない人の答えを既読にしない。末尾まで読んだ側が次の呼び出しで済ませる。
/// 長い1件は UTF-8 の境目で分け、続きの位置は通し番号と組にする(途中で CLI が読んだら別の知らせを飛ばさない)
async fn inbox(sock: &Path, args: Inbox) -> Result<String> {
    if let Some(upto) = args.ack {
        client::request_tool(sock, Op::Ack { upto }).await?;
    }
    let session = client::caller_session().context("セッションの ID が無い")?;
    let res = client::request_tool(sock, Op::Peek { session }).await?;
    let mut notices = res.notices.unwrap_or_default();
    if let Some(Cursor { seq, offset }) = args.next {
        let first = notices
            .first_mut()
            .filter(|n| n.seq == seq && offset < n.body.len() && n.body.is_char_boundary(offset))
            .context("知らせの続きの位置が変わった。next を外して読み直す")?;
        first.body.drain(..offset);
    }
    let mut left = 6000;
    let mut count = 0;
    let mut next = None;
    let mut ack = None;
    for n in &mut notices {
        let bytes = serde_json::to_vec(&n)?.len();
        if bytes > left {
            if count > 0 {
                break;
            }
            let end = n.body.floor_char_boundary(n.body.len().min(3000));
            if end < n.body.len() {
                n.body.truncate(end);
                n.cut = true;
                next = Some(json!({"seq":n.seq, "offset":args.next.map_or(0, |c| c.offset) + end}));
                count = 1;
                break;
            }
        }
        left = left.saturating_sub(bytes);
        ack = Some(n.seq + 1);
        count += 1;
    }
    notices.truncate(count);
    #[derive(serde::Serialize)]
    struct Page {
        notices: Vec<crate::proto::Notice>,
        hint: Option<String>,
        next: Option<Value>,
        ack: Option<u64>,
    }
    Ok(serde_json::to_string(&Page { notices, hint: res.hint, next, ack })?)
}

async fn call(sock: &Path, tools: &[Tool], params: &Value) -> Result<String> {
    let name = params["name"].as_str().context("name が無い")?;
    let tool = tools.iter().find(|t| t.name == name).context("その道具は無い")?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        bail!("arguments はオブジェクトで渡す");
    }
    let query = (tool.decode)(args)?;
    match query {
        Query::Send(op) => return Ok(serde_json::to_string(&client::request_tool(sock, *op).await?)?),
        Query::Permission(op) => {
            let res = client::request_tool(sock, *op).await?;
            // 貼る文と、答えるときの ID だけ(質問の中身は、貼る文と同じ)
            let text = res.text.context("本体が、質問の文を返さなかった")?;
            let ask = res.asks.and_then(|a| a.into_iter().next()).map(|a| a.id);
            return Ok(json!({"text":crate::visible(&text), "ask":ask, "hint":res.hint}).to_string());
        }
        Query::Inbox(args) => return inbox(sock, args).await,
        Query::Environments => {
            let all = crate::environment::load()?;
            let row = |e: &crate::environment::Environment| json!({"name":e.name, "kind":e.label(), "repo":e.repo});
            return Ok(json!({"environments":all.all().iter().map(row).collect::<Vec<_>>()}).to_string());
        }
        _ => {}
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
            Query::List(all) => {
                let rows: Vec<_> = tickets
                    .iter()
                    .filter(|t| all || !t.state.closed())
                    .map(|t| {
                        json!({
                            "id":t.id, "title":t.title, "short":t.short, "state":t.state,
                            "priority":t.priority, "assignee":t.assignee(), "after":t.after,
                        })
                    })
                    .collect();
                return Ok(json!({"tickets":rows,"hint":res.hint}).to_string());
            }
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
