//! 持ち手と呼び手のあいだの口。
//!
//! 呼び手は Unix ソケットにつなぎ、頼みごとを JSON の1行で送る。持ち手は答えを JSON の1行で返す。
//! `attach` の答えが ok なら、そのあとは同じソケットが端末の入出力になる:
//! - 持ち手から呼び手へ:枠で、PTY の出力(最初に、端末の状態を書き出したものか、最近の出力を流す)と、セッションが終わったら終了コードを流す
//! - 呼び手から持ち手へ:枠で、入力と大きさを流す。呼び手は送る側だけを閉じない(閉じたら、持ち手は
//!   呼び手が切ったとみなして、出力も止める)
//!
//! 枠は、1バイトの種類、4バイトの長さ(ビッグエンディアン)、中身。中身は MAX_FRAME まで

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 口の版。持ち手と呼び手で合わなければ、持ち手が断る(古い持ち手が生き残っているときに気づけるように)
pub const VERSION: u32 = 4;

/// 枠の中身の上限(これより大きい枠が来たら、ずれたとみなして切る)
pub const MAX_FRAME: u32 = 1 << 20;

/// 持ち手から呼び手への枠:出力(中身は PTY が出したバイト列)
pub const OUT_DATA: u8 = 0;
/// 持ち手から呼び手への枠:セッションが終わった(中身は終了コードの u32。シグナルで終わったら 128+シグナル)
pub const OUT_EXIT: u8 = 1;
/// 持ち手から呼び手への枠:端末の大きさか、持ち主が替わった。つなぐときに `follow` を付けた呼び手にだけ流す(中身は、cols と rows の
/// u16 をビッグエンディアンで、続けて、その呼び手が持ち主なら 1、違えば 0 の1バイト)。持ち主でない呼び手は、この大きさのまま見せる
pub const OUT_SIZE: u8 = 2;

/// 呼び手から持ち手への枠:入力(中身は PTY に書くバイト列)
pub const FRAME_INPUT: u8 = 0;
/// 呼び手から持ち手への枠:大きさを変える(中身は cols と rows の u16 をビッグエンディアンで)
pub const FRAME_RESIZE: u8 = 1;
/// 呼び手から持ち手への枠:人がこの画面を触った(キーを打った・押した)。持ち主になり、端末の大きさをこの画面に合わせる(中身は空)
pub const FRAME_OWN: u8 = 2;

/// 持ち手と、その子の garenne-vt(端末の解析器)のあいだの口の版。引数で渡し、合わなければ garenne-vt が終わる
pub const VT_VERSION: u32 = 1;
/// 持ち手から garenne-vt への枠:PTY の出力。答えは無い
pub const VT_DATA: u8 = 0;
/// 持ち手から garenne-vt への枠:大きさが変わった(中身は FRAME_RESIZE と同じ)。答えは無い
pub const VT_RESIZE: u8 = 1;
/// 持ち手から garenne-vt への枠:今の状態を書き出す(中身は空)。答えは、書き出したものの長さと、履歴を含めた行数
/// (どちらも u32 のビッグエンディアン)と、書き出したもの
pub const VT_RESTORE: u8 = 2;
/// 書き出しの答えの長さがこれなら、いまは書き出せない(長すぎる制御の列の途中など)。中身は続かない
pub const VT_BUSY: u32 = u32::MAX;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub v: u32,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// セッションを立て、ID を返す。`env` を渡したときは、それだけを子の環境にする(本体が組み立てた環境を
    /// 渡すため)。セッションに名前は無い。どのセッションが何のものかは、ID を覚えた側(本体、試作では画面)が持つ
    Spawn {
        cmd: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: Option<BTreeMap<String, String>>,
        cols: u16,
        rows: u16,
        /// エージェントの状態を送るときの印。あれば、子に `GARENNE_PTY_SOCK`(このソケット)と
        /// `GARENNE_STATUS_TOKEN` を渡す。hook はそれで Status を頼む
        #[serde(default)]
        status_token: Option<String>,
    },
    /// 印のセッションの、エージェントの最新の状態を変える(hook が `garenne status` で頼む)
    Status { token: String, status: AgentStatus },
    /// 動いているセッションに、状態を送るときの印を付ける・外す(足しただけで、ほかの頼みの形は変えていないので、
    /// 口の版は上げない。前の版の持ち手は、この頼みを読めずに断る)。(シェルのペインで立ったエージェントのため。
    /// 本体が付け、エージェントが終わったら外す)。今の印が `expect` と同じときだけ変える(付けるときは、印の
    /// 無いセッションにだけ。外すときは、自分の付けた印のときだけ)。外すと、状態も消す。ほかのセッションの印と
    /// 同じものは断る
    SetToken {
        id: String,
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        expect: Option<String>,
    },
    /// 一覧
    List,
    /// 一覧を見張る(足しただけなので、口の版は上げない。前の版の持ち手は、この頼みを読めずに断る)。
    /// 答えが ok なら、そのあとは同じソケットに、一覧の全体(`WatchEvent`)を JSON の1行ずつで流す。
    /// 最初の1行は今の一覧で、そのあとはセッションが増えた・終わった・外れた・状態や印が変わった・
    /// つなぐ数が変わったときに流す(同じ状態を送り直しただけでは流さない。続けて変わったものは、少し待って
    /// まとめる)。呼び手は読むだけで、送る側を閉じたら(ソケットを閉じたときも)見張りも終わる(attach と同じ)
    Watch,
    /// 止める(子に SIGHUP を送る)。止まったセッションなら一覧から外す
    Kill { id: String },
    /// つなぐ。`follow` を付けると、端末の大きさと持ち主が替わるたびに OUT_SIZE で知らせ、FRAME_RESIZE は、持ち主のときだけ端末に
    /// 当てる(足しただけなので、口の版は上げない。前の版の持ち手は読み飛ばし、答えに `size` が付かない)
    Attach {
        id: String,
        cols: u16,
        rows: u16,
        #[serde(default)]
        follow: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionInfo>>,
    /// つないだときの、エージェントの最新の状態
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentStatus>,
    /// Spawn・Kill・SetToken・List の答え:答えた時点の一覧の世代(見張りの `generation` と同じ数)。見張りの写しが
    /// この世代に追いついていれば、この頼みの結果が写しに入っている
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// つないだとき:流し直しではなく、端末の状態(履歴・モード・カーソル)を書き出したものを送る。呼び手は、
    /// 描き直させなくてよい(前の版の持ち手は付けないので、false になる)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restored: bool,
    /// つないだとき:続けて流すものの、端末の大きさ(cols、rows)。替わったら OUT_SIZE で知らせる(前の版の持ち手は付けない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u16, u16)>,
}

impl Response {
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: None,
            id: None,
            sessions: None,
            status: None,
            generation: None,
            restored: false,
            size: None,
        }
    }
    pub fn err(e: impl ToString) -> Self {
        Self {
            ok: false,
            error: Some(e.to_string()),
            id: None,
            sessions: None,
            status: None,
            generation: None,
            restored: false,
            size: None,
        }
    }
}

/// 見張りで流す1行。差分ではなく、いつも一覧の全体を流す(取りこぼしても次の1行で揃う)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchEvent {
    /// 持ち手の中で一覧が変わるたびに増える数(流した行のあいだで、いくつ変わったかを呼び手が知れる)
    pub generation: u64,
    pub sessions: Vec<SessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub cmd: Vec<String>,
    pub pid: Option<u32>,
    /// 止まっていれば終了コード
    pub exit: Option<u32>,
    pub attached: usize,
    /// エージェントの最新の状態。子が終わったら、終了コードで done か error にする
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentStatus>,
}

/// エージェントの状態(ターミナルの Program Status(OSC 7501)にそろえる)。`state` は idle・working・done・blocked・error と、
/// 記録を消す clear。blocked には `kind`(permission・question・auth)が要る。`msg`・`title` は1行の短い文
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// 説明の長さの上限(文字数)
pub const MAX_STATUS_TEXT: usize = 200;

impl AgentStatus {
    /// 形を確かめる(知らない状態、blocked の kind の抜け、改行を含む文、長すぎる文を断る)
    pub fn check(&self) -> anyhow::Result<()> {
        const STATES: &[&str] = &["idle", "working", "done", "blocked", "error", "clear"];
        const KINDS: &[&str] = &["permission", "question", "auth"];
        anyhow::ensure!(STATES.contains(&self.state.as_str()), "知らない状態: {:?}", self.state);
        match (&self.kind, self.state == "blocked") {
            (Some(k), true) => anyhow::ensure!(KINDS.contains(&k.as_str()), "知らない kind: {k:?}"),
            (None, true) => anyhow::bail!("blocked には kind が要る"),
            (Some(_), false) => anyhow::bail!("kind は blocked のときだけ"),
            (None, false) => {}
        }
        for t in [&self.msg, &self.title].into_iter().flatten() {
            anyhow::ensure!(t.chars().count() <= MAX_STATUS_TEXT, "説明が長すぎる");
            anyhow::ensure!(!t.chars().any(|c| c.is_control()), "説明に制御文字がある");
        }
        Ok(())
    }
}

pub fn encode_frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + payload.len());
    v.push(kind);
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

pub fn resize_payload(cols: u16, rows: u16) -> [u8; 4] {
    let c = cols.to_be_bytes();
    let r = rows.to_be_bytes();
    [c[0], c[1], r[0], r[1]]
}
