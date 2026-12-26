//! 画面用の口(CLI の口と別のソケット)。画面が本体につなぎ、一覧を押し出しで受け取り、人の頼みを送る。
//!
//! 1つのつなぎで、頼みを何度でも送れる。頼みも、本体から流すものも、JSON の1行ずつ。型は下の Rust の型で決め、
//! そこから書き出した JSON Schema(`schema/screen.json`)と、Schema から書き出した画面の Swift の型
//! (`app/Sources/Garenne/ScreenProtocol.swift`)をリポジトリに置く。
//!
//! - 呼び手は、まず `hello` で使う版を伝える(`describe` だけは、その前でも答える)。
//! - 頼みには呼び手が決めた `id` を付け、本体は同じ `id` の `reply` で答える(答えの順は、頼みの順と限らない)。
//! - `subscribe` のあとは、一覧が変わるたびに、一覧の全体(`snapshot`)を流す。最初の1つは今の一覧。
//! - この口からの頼みは、人の頼みとして扱う(画面は人の入り口なので)。

use crate::proto::{Notice, SessionView};
use crate::session::{Agent, Role};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 口の版。形を変えたら上げる
pub const REVISION: u32 = 5;
/// 受け付ける最も古い版(足しただけの変更なら、前の版の画面もそのまま受け付ける)。ただし、列挙(Agent・Role・Kind
/// など)に値を足すのは、足しただけに見えても前の版の画面が読めなくなるので、ここも上げる
pub const MIN_REVISION: u32 = 5;

/// 画面からの頼み
#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct ScreenRequest {
    /// 呼び手が決める番号。答えの `reply` に同じものが付く
    pub id: u64,
    #[serde(flatten)]
    pub op: ScreenOp,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScreenOp {
    /// 口の版の幅と、この口の JSON Schema を返す(`hello` の前でも答える)
    Describe,
    /// 使う版を伝える。`MIN_REVISION` から `REVISION` の外なら断る。ほかの頼みは、これが通ってから
    Hello { revision: u32 },
    /// 一覧を流し始める(最初の1つは今の一覧。あとは変わるたびに)
    Subscribe,
    /// エージェントのセッションを立てる(CLI の `start` と同じ。`env` は画面の環境で、本体はここから認証の変数を外す)
    Start {
        agent: Agent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        cwd: String,
        env: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        /// 付ける役。無ければ、動いている窓口がまだ無いときに窓口にする(`no_role` で付けない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_role: bool,
    },
    /// 本体が立てたセッションを止める
    Stop { session: String },
    /// 役を付ける(`role` が無ければ外す)
    SetRole {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
    },
    /// `session` 宛ての済んでいない知らせを返す。済んだことにはしない
    Peek { session: String },
    /// 聞いていること(一覧の `asks`)に、人が答える。答えとひとことは、タスクのリード(いなければ窓口)か、聞いたセッションに知らせる
    Answer {
        ask: String,
        /// 選んだものの `key`
        choice: String,
        /// 選ぶものに `text` があるときに添える文
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// リードへのひとこと
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

/// 本体から流すもの
#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ScreenMessage {
    /// 頼み `id` への答え
    Reply(Reply),
    /// 一覧の全体(`subscribe` のあと、変わるたびに)。差分ではないので、取りこぼしても次の1つで揃う
    Snapshot(Snapshot),
}

#[derive(Serialize, Deserialize, Debug, Default, JsonSchema)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// describe の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub describe: Option<Describe>,
    /// start の答え:立てたセッションの ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// start の答え:付けた役
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// start と set_role の答え:窓口を付けたときに、窓口から外れたセッション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unassigned: Option<String>,
    /// peek の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Vec<Notice>>,
}

impl Reply {
    pub fn err(id: u64, e: impl std::fmt::Display) -> Self {
        Reply { id, ok: false, error: Some(e.to_string()), ..Default::default() }
    }
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct Describe {
    /// 本体の口の版
    pub revision: u32,
    /// 受け付ける最も古い版
    pub min_revision: u32,
    /// この口の JSON Schema(`schema/screen.json` と同じもの)
    pub schema: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct Snapshot {
    /// 本体が立てた・届け出られたセッション(`garenne sessions --json` と同じ形。知らせの数は `status` に)
    pub sessions: Vec<SessionView>,
    /// 答えを待っていること(タスクのものと、エージェントが聞いたもの)
    pub asks: Vec<crate::ask::Ask>,
    /// 開いているタスクと、終わったがセッションが一覧に残っているタスク(古いものから)
    pub tasks: Vec<TaskView>,
}

/// タスクの、どのセッションが何をしているかを見せるための姿
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct TaskView {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// リードも含めた、タスクのセッション
    pub sessions: Vec<String>,
    /// もう終わった
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// 進めているワークフロー
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowView>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct FlowView {
    pub name: String,
    /// 今の段
    pub step: String,
    pub state: FlowState,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlowState {
    /// これから始める
    Ready,
    /// エージェントが段を終えるのを待っている
    Agent,
    /// 本体がコマンドかレビューを流している
    Command,
    /// レビューの指摘の、採用か却下を待っている
    Judging,
    /// 止まって、答えを待っている
    Asking,
}

impl TaskView {
    pub fn of(t: &crate::task::TaskRec) -> Self {
        use crate::flow::FlowStatus;
        let flow = t.flow.as_ref().filter(|_| !t.closed).and_then(|f| {
            let state = match &f.status {
                FlowStatus::Ready => FlowState::Ready,
                FlowStatus::Running { .. } if f.agent().is_some() => FlowState::Agent,
                FlowStatus::Running { .. } => FlowState::Command,
                FlowStatus::Judging { .. } => FlowState::Judging,
                FlowStatus::Asking { .. } => FlowState::Asking,
                FlowStatus::Done { .. } | FlowStatus::Stopped => return None,
            };
            Some(FlowView { name: f.name.clone(), step: f.at.clone(), state })
        });
        TaskView {
            id: t.id.clone(),
            title: t.title.clone(),
            parent: t.parent.clone(),
            lead: t.lead.clone(),
            sessions: t.sessions.clone(),
            closed: t.closed,
            flow,
        }
    }
}

/// Schema の根。画面からの頼みと、本体から流すものの両方を持つ(どちらの向きの型も、ここから作れるように)
#[derive(JsonSchema)]
#[schemars(title = "garenne の画面用の口")]
#[allow(dead_code)]
struct ScreenProtocol {
    request: ScreenRequest,
    message: ScreenMessage,
}

/// この口の JSON Schema
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(ScreenProtocol)).expect("Schema を JSON にできない")
}

#[cfg(test)]
mod swift;

#[cfg(test)]
mod tests {
    /// 書き出したものが、リポジトリのファイルと同じか(型を変えて書き出し忘れたら落ちる)。
    /// `GARENNE_WRITE_SCHEMA=1` で流すと書き出す
    fn check_file(rel: &str, want: &str) {
        let path = format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("GARENNE_WRITE_SCHEMA").is_some() {
            std::fs::write(&path, want).unwrap();
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            have == want,
            "{rel} が型と合わない。GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema で書き出し直す"
        );
    }

    /// Schema(`schema/screen.json`)
    #[test]
    fn schema_file_is_up_to_date() {
        check_file("schema/screen.json", &(serde_json::to_string_pretty(&super::schema()).unwrap() + "\n"));
    }

    /// 画面の Swift の型(Schema から書き出す)
    #[test]
    fn schema_swift_types_are_up_to_date() {
        check_file(
            "app/Sources/Garenne/ScreenProtocol.swift",
            &super::swift::generate(&super::schema(), super::REVISION),
        );
    }
}
