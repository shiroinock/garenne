//! 道具にした頼みの回数を経路ごとに数える。引数や断りの文は写さない。

use crate::proto::{Op, Request, Response, TaskAct, Via};
use crate::ticket::TicketAct;
use std::path::{Path, PathBuf};

pub(super) struct Call {
    path: PathBuf,
    session: Option<String>,
    via: Via,
    op: &'static str,
}

impl Call {
    pub(super) fn new(data: &Path, req: &Request) -> Option<Self> {
        if req.via == Via::Lookup {
            return None;
        }
        let op = match &req.op {
            Op::Ask { .. } => "ask",
            Op::AskPermit { .. } => "ask_permit",
            Op::NotifyUp { .. } | Op::NotifyRole { .. } | Op::Notify { .. } => "notify",
            Op::Inbox => "inbox",
            Op::Peek { .. } if req.via == Via::Mcp => "inbox",
            Op::Ack { .. } if req.via == Via::Mcp => "inbox_ack",
            Op::Task { .. } => "task_show",
            Op::TaskAct { act: TaskAct::Plan { .. }, .. } => "pr_plan",
            Op::TaskAct { act: TaskAct::Drop { .. }, .. } => "pr_drop",
            Op::TaskAct { act: TaskAct::FlowDone { .. }, .. } => "flow_done",
            Op::Ticket { act: TicketAct::List } => "ticket_list",
            Op::Ticket { act: TicketAct::Add { .. } } => "ticket_add",
            Op::Ticket { act: TicketAct::Done { .. } } => "ticket_done",
            Op::StartIn { .. } => "session_start",
            Op::Environments => "environment_list",
            Op::Scope { act: crate::scope::ScopeAct::Show } => "scope",
            _ => return None,
        };
        let via = req.via;
        Some(Self { path: data.join("calls.jsonl"), session: req.from.clone(), via, op })
    }

    pub(super) async fn record(self, res: &Response) -> bool {
        let row = serde_json::json!({
            "at": crate::store::now_ms(), "from": self.session, "via": self.via,
            "op": self.op, "ok": res.ok,
            "ask": res.asks.as_ref().and_then(|a| a.first()).map(|a| &a.id),
        });
        // 同時に答えるときも1行ずつ。集計を書けないときも、済んだ操作を失敗と伝えない
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let result = tokio::task::spawn_blocking(move || {
            let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
            crate::store::append_json(&self.path, &row)
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            eprintln!("garenne: 呼び出しの記録を書けない: {result:?}");
            return false;
        }
        true
    }
}
