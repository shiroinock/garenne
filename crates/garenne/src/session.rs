//! 本体が立てるセッション(設計の文書の「6. エージェントの持ち込み」)。
//!
//! 本体がセッションの ID を決め、エージェントごとの引数と環境を組み立てて、PTY の持ち手の上に立てる。
//! 立てたセッションは `sessions.jsonl` に記録する(どの ID が、どのエージェントの、どの持ち手のセッションか)。

use crate::adapter::Adapter;
use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 立てられるエージェント
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }
}

/// セッションに人が付ける役(設計の文書の「5. 画面」の「エージェントを見つけて、役を付ける」)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// メインエージェント。人がやり取りするセッション。本体に1つだけ
    #[value(alias = "main")]
    Desk,
    /// タスクリード
    Lead,
    /// 実装
    Implement,
    /// レビュー。読むだけの設定で立て直してから付けるので、まだ付けられない
    Review,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Desk => "desk",
            Role::Lead => "lead",
            Role::Implement => "implement",
            Role::Review => "review",
        }
    }
}

/// 立てたセッションの記録
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct SessionRec {
    pub id: String,
    pub agent: Agent,
    /// 持ち手のセッションの ID と、持ち手のソケット
    pub pty: String,
    pub pty_sock: String,
    pub cwd: String,
    pub started_ms: u64,
    #[serde(default)]
    pub stopped: bool,
    /// シェルのペインのエージェントを、人が自分から終わらせた([`quit_by_hand`])。まとめて続きから始めるときに、外すため
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(extend("x-record-only" = true))]
    pub quit: bool,
    /// 人がシェルのペインで立てたエージェント(ラッパーが届け出た)。持ち手のセッションはシェルのもので、
    /// エージェントが終わってもシェルは残る。本体はこのセッションを止めない(止めるとシェルごと止まる)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pane: bool,
    /// シェルのペインのエージェントに付けた、状態の印(終わったときに、自分の付けた印だけを外すため)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_token: Option<String>,
    /// シェルのペインのエージェントのラッパーの PID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper_pid: Option<u32>,
    /// ラッパーのプロセスが立った時刻(届け出のときに本体が読んだ、そのままの値)。立て直しを頼む前に、同じ PID が
    /// 同じプロセスかを確かめる(使い回された PID のほかのプロセスに、SIGUSR1 を送らないように)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper_start: Option<u64>,
    /// 人が付けた役
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// いまの会話の ID(Claude Code のセッションの ID、Codex のスレッドの ID)。resume で立て直したときに、同じ
    /// garenne の ID を引き直すのに使う
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// この起動で持ったことのある会話(ほかのセッションに引き継がれたものも)
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    #[schemars(extend("x-record-only" = true))]
    pub talks: std::collections::BTreeSet<String>,
    /// 最後に持っていて、別のセッションに移った会話(記録には書かず、[`Event::Conversation`] から読み取る)
    #[serde(skip)]
    pub lost: Option<String>,
    /// エージェントが終わって外れた役(resume で立て直したときに戻す)。人が外したり付け替えたりしたら無くなる
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_role: Option<Role>,
    /// シェルのペインのラッパーが、本体の頼みで本物を立て直せる(SIGUSR1 を受ける)。前の版のラッパーは受けないので、
    /// 送ると終わってしまう。立て直しは、これがあるものにだけ頼む
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relaunchable: bool,
    /// 読むだけの道具(READ_ONLY_TOOLS)で立っている。役を外しても縛りは残るので、役とは別に持つ
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// 始めるときに渡した skill のバージョン(渡していなければ無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub skills: Option<String>,
    /// 立てたときに選んだモデル・重さと、そのわけ(人がシェルで立てたものと、前の版が書いたものには無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub pick: Option<crate::pick::Pick>,
    /// いま実際に使っているモデルの ID(CLI の hook が届ける。届いていなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub model: Option<String>,
    /// 最初の頼みをまだ受け取っていないなら、立ち上がりのどこまで来たか。無ければ始まっている(前の版が書いたものは、分からない
    /// ので始まっているとみなす)。時間では決めず、エージェントの hook が届いたことだけで進める
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// 指して始めた作業環境(指さなければ無し。この Mac)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub environment: Option<crate::environment::Mark>,
}

impl SessionRec {
    /// これから始まるセッションの記録。ほかの項目は無しにして、始め方ごとに、要るものだけを足す
    pub fn new(id: String, agent: Agent, pty: String, pty_sock: String, cwd: String) -> SessionRec {
        SessionRec {
            id,
            agent,
            pty,
            pty_sock,
            cwd,
            started_ms: now_ms(),
            stopped: false,
            quit: false,
            pane: false,
            status_token: None,
            wrapper_pid: None,
            wrapper_start: None,
            role: None,
            conversation: None,
            talks: Default::default(),
            lost: None,
            last_role: None,
            relaunchable: false,
            read_only: false,
            skills: None,
            pick: None,
            model: None,
            stage: None,
            environment: None,
        }
    }

    /// 同じ ID・同じ会話 `conversation` のまま、PTY ホスト `pty_sock` のセッション `pty` で始め直した記録
    pub fn again(self, pty: String, pty_sock: String, conversation: String, skills: Option<String>) -> SessionRec {
        SessionRec {
            pty,
            pty_sock,
            started_ms: now_ms().max(self.started_ms + 1),
            stopped: false,
            quit: false,
            last_role: None,
            stage: None,
            skills,
            conversation: Some(conversation),
            // シェルのペインで始めたものも、サーバーが始めたものになる
            pane: false,
            status_token: None,
            wrapper_pid: None,
            wrapper_start: None,
            relaunchable: false,
            ..self.renewed()
        }
    }

    /// 同じ ID のまま、プロセスだけを始め直した記録。前のプロセスが使ったモデルを、新しいものの実際のモデルとしない
    /// (知らせてきてから入れる)
    pub fn renewed(self) -> SessionRec {
        let pick = self.pick.map(|p| crate::pick::Pick { ran: None, ..p });
        SessionRec { model: None, pick, ..self }
    }

    /// garenne とつながっていないなら、その作業環境の名前
    pub fn cut_off(&self) -> Option<&str> {
        self.environment.as_ref().filter(|e| !e.connected).map(|e| e.name.as_str())
    }
}

/// 最初の頼みを受け取るまでの段
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// プロセスを立てた(ログインや、フォルダを信用するかの確かめで止まっていることがある。Codex は、最初の頼みを受け取るまで
    /// 何も届けないので、入力欄が開いて待っていても、これのまま)
    Spawned,
    /// エージェントが始まり、最初の頼みを待っている
    Ready,
}

impl Stage {
    /// 人に見せる文
    pub fn text(self) -> &'static str {
        match self {
            Stage::Spawned => "まだ始まっていない(エージェントから、まだ何も届いていない)",
            Stage::Ready => "まだ始まっていない(最初の頼みを待っている)",
        }
    }
}

/// 読むだけの役(レビュー)の Claude Code に渡す道具(設計の文書の「6.」の「役ごとの起動の設定」)。`--allowedTools` は
/// 確認なしで通す道具を足すだけなので使わない
pub const READ_ONLY_TOOLS: &str = "Read,Grep,Glob";

/// 読むだけで立てる引数(Claude Code だけ)
pub fn read_only_args() -> [String; 4] {
    // --tools が絞るのは組み込みの道具だけ。plugin が渡す MCP の道具も外す
    ["--tools", READ_ONLY_TOOLS, "--disallowedTools", "mcp__*"].map(String::from)
}

/// Codex が使う CODEX_HOME(`CODEX_HOME`、無ければ `$HOME/.codex`)
pub fn codex_home(codex_home: Option<String>, home: Option<String>) -> Option<String> {
    codex_home.filter(|v| !v.is_empty()).or_else(|| home.filter(|v| !v.is_empty()).map(|h| format!("{h}/.codex")))
}

/// シェルのペインのラッパーの印。garenne が立てるもの(本体・エージェント)には受け継がせない
/// (本体が呼ぶ `codex queue` や、`garenne start` で立てたエージェントが、ラッパーを通らないように)
pub const PANE_VARS: &[&str] =
    &["GARENNE_WRAP_DIR", "GARENNE_CLI_DIR", "GARENNE_PTY_SESSION", "GARENNE_PTY_TTY", "GARENNE_ZDOTDIR_ORIG"];

/// 環境から、シェルのペインのラッパーの印を外し、PATH からラッパーのフォルダを外す
pub fn strip_pane_env(env: &mut BTreeMap<String, String>) {
    // ラッパーのフォルダと、画面の garenne を呼ぶ台本のフォルダを PATH から外す
    let dirs: Vec<String> =
        ["GARENNE_WRAP_DIR", "GARENNE_CLI_DIR"].iter().filter_map(|k| env.get(*k).cloned()).collect();
    if !dirs.is_empty()
        && let Some(path) = env.get("PATH").cloned()
    {
        let rest: Vec<&str> = path.split(':').filter(|p| !dirs.iter().any(|d| d == p)).collect();
        env.insert("PATH".into(), rest.join(":"));
    }
    for k in PANE_VARS {
        env.remove(*k);
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Started(SessionRec),
    Stopped {
        id: String,
        /// [`SessionRec::quit`]
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quit: bool,
    },
    /// 役を付ける(`None` は外す)。窓口を付けると、ほかのセッションの窓口は外れる(1つの行で移す)
    Role {
        id: String,
        role: Option<Role>,
    },
    /// エージェントが終わったので、役を外す(resume で立て直したときに戻せるよう、外した役を覚える)
    Lapsed {
        id: String,
    },
    /// いまの会話の ID
    Conversation {
        id: String,
        conversation: String,
    },
    /// 立ち上がりの段が進んだ(`None` は、最初の頼みを受け取った)
    Stage {
        id: String,
        stage: Option<Stage>,
    },
    /// 実際に使っているモデルが分かったか、替わった(替わった日が、あとで分かるように、替わるたびに書く)
    Model {
        id: String,
        model: String,
    },
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    /// 書いた時刻(前の版の行には無い)
    #[serde(default)]
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

const LINE_VERSION: u32 = 1;

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// メインエージェントの役を持ったことのあるセッションと、持っていたあいだ(始まりから、終わりの前まで)。止まっただけでは終わりと
/// しない(止まったあとに届いた知らせも、人に向けたものなので)。ほかのセッションに移すか、役を付け替えたら終わる
pub(crate) fn desks(raw: &[u8], lost: &mut Vec<crate::since::Fact>) -> BTreeMap<String, Vec<(u64, u64)>> {
    let mut out: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    let mut now: Option<(String, u64)> = None;
    for (_, l) in crate::since::rows::<Line>("sessions", raw, LINE_VERSION, lost) {
        let (id, role) = match l.ev {
            // 立て直しの行には役が無いことがあり、あとで付け直す。役が無いだけでは終わりとしない
            Event::Started(r) if r.role.is_some() => (r.id, r.role),
            Event::Role { id, role } => (id, role),
            _ => continue,
        };
        let (desk, mine) = (role == Some(Role::Desk), now.as_ref().is_some_and(|(n, _)| *n == id));
        if desk != mine {
            if let Some((was, from)) = now.take() {
                out.entry(was).or_default().push((from, l.at_ms));
            }
            now = desk.then_some((id, l.at_ms));
        }
    }
    if let Some((id, from)) = now {
        out.entry(id).or_default().push((from, u64::MAX));
    }
    out
}

/// 記録の中身から、セッションの一覧を組み立てる。飛ばした行は `skipped` に渡す
pub(crate) fn parse(path: &Path, buf: &[u8], skipped: impl Fn(String)) -> BTreeMap<String, SessionRec> {
    let mut list = BTreeMap::new();
    for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
        // 読めない行(新しい版が書いた出来事など)は飛ばす(本体ごと立たなくならないように)
        let line: Line = match serde_json::from_slice(raw) {
            Ok(l) => l,
            Err(e) => {
                skipped(format!("{} の {} 行目を飛ばす: {e}", path.display(), i + 1));
                continue;
            }
        };
        if line.v != LINE_VERSION {
            skipped(format!("{} の {} 行目は版が違うので飛ばす: {}", path.display(), i + 1, line.v));
            continue;
        }
        match line.ev {
            Event::Started(r) => put(&mut list, r),
            Event::Stopped { id, quit } => {
                if let Some(r) = list.get_mut(&id) {
                    stop(r, quit);
                }
            }
            Event::Role { id, role } => {
                apply_role(&mut list, &id, role);
            }
            Event::Lapsed { id } => {
                if let Some(r) = list.get_mut(&id) {
                    lapse(r);
                }
            }
            Event::Conversation { id, conversation } => {
                assign_conversation(&mut list, &id, &conversation);
            }
            Event::Stage { id, stage } => {
                if let Some(r) = list.get_mut(&id) {
                    r.stage = stage;
                }
            }
            Event::Model { id, model } => {
                if let Some(r) = list.get_mut(&id) {
                    ran(r, model);
                }
            }
        }
    }
    list
}

pub struct Sessions {
    path: PathBuf,
    list: BTreeMap<String, SessionRec>,
    /// 決めたが、まだ記録していない ID(同時に立てる頼みが、同じ ID を選ばないように)
    reserved: std::collections::BTreeSet<String>,
    /// 記録する前に届いた会話の ID(エージェントの立ち上がりが、本体の記録より先に会話を知らせたとき)
    pending_conversation: BTreeMap<String, String>,
    /// 記録する前に届いた、実際のモデル
    pending_model: BTreeMap<String, String>,
    /// 記録する前に届いた、立ち上がりの段
    pending_stage: BTreeMap<String, Option<Stage>>,
    /// 記録が変わるたびに増える数(画面に一覧を流し直すきっかけにする)
    revision: u64,
}

impl Sessions {
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("sessions.jsonl");
        let buf = read_repaired(&path)?.unwrap_or_default();
        let list = parse(&path, &buf, |what| eprintln!("garenne: {what}"));
        Ok(Sessions {
            path,
            list,
            reserved: Default::default(),
            pending_conversation: Default::default(),
            pending_model: Default::default(),
            pending_stage: Default::default(),
            revision: 0,
        })
    }

    pub fn get(&self, id: &str) -> Option<&SessionRec> {
        self.list.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = &SessionRec> {
        self.list.values()
    }

    /// 記録が変わるたびに増える数
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// まだ使われていない ID(`<エージェント>-<6 桁の 36 進>`)を決める。`taken` は、ほかで使われているか
    /// (前の知らせの記録が残っている ID を、別のエージェントで使い回さないように)
    /// 決めた ID は、`started` か `release` まで予約する
    pub fn mint_id(&mut self, agent: Agent, taken: impl Fn(&str) -> bool) -> Result<String> {
        for _ in 0..100 {
            let id = format!("{}-{}", agent.name(), random_base36(6)?);
            if !self.list.contains_key(&id) && !self.reserved.contains(&id) && !taken(&id) {
                self.reserved.insert(id.clone());
                return Ok(id);
            }
        }
        bail!("セッションの ID を決められない")
    }

    /// 立てられなかった ID の予約を解く
    pub fn release(&mut self, id: &str) {
        self.reserved.remove(id);
        self.pending_conversation.remove(id);
        self.pending_model.remove(id);
        self.pending_stage.remove(id);
    }

    /// ほかのセッションがメインエージェントになっていれば、これから記録する `rec` から、その役を外す
    pub fn keep_desk(&self, rec: &mut SessionRec) {
        if rec.role == Some(Role::Desk) && self.all().any(|r| r.id != rec.id && r.role == Some(Role::Desk)) {
            rec.role = None;
        }
    }

    pub fn started(&mut self, rec: SessionRec) -> Result<()> {
        self.reserved.remove(&rec.id);
        let id = rec.id.clone();
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev: Event::Started(rec.clone()) })?;
        put(&mut self.list, rec);
        self.revision += 1;
        if let Some(conv) = self.pending_conversation.remove(&id) {
            self.set_conversation(&id, &conv)?;
        }
        if let Some(model) = self.pending_model.remove(&id) {
            self.set_model(&id, &model)?;
        }
        if let Some(stage) = self.pending_stage.remove(&id) {
            self.reached(&id, stage)?;
        }
        Ok(())
    }

    /// 立ち上がりが `stage`(`None` は、最初の頼みを受け取った)まで来た。戻ることは無い。最初の頼みを、いま初めて受け取った
    /// なら true
    pub fn reached(&mut self, id: &str, stage: Option<Stage>) -> Result<bool> {
        // 「無い」がいちばん先なので、並べ替えて比べる
        let rank = |s: Option<Stage>| (s.is_none(), s);
        if self.reserved.contains(id) {
            let at = self.pending_stage.entry(id.to_string()).or_insert(stage);
            if rank(stage) > rank(*at) {
                *at = stage;
            }
            return Ok(false);
        }
        let Some(rec) = self.list.get_mut(id) else { bail!("本体が知らないセッション: {id}") };
        if rank(stage) <= rank(rec.stage) {
            return Ok(false);
        }
        let ev = Event::Stage { id: id.to_string(), stage };
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev })?;
        rec.stage = stage;
        self.revision += 1;
        Ok(stage.is_none())
    }

    /// 読むだけの道具で立っているかを書き換える(同じ起動のまま、立て直したとき)
    pub fn set_read_only(&mut self, id: &str, read_only: bool) -> Result<()> {
        let Some(rec) = self.list.get(id) else { bail!("本体が知らないセッション: {id}") };
        if rec.read_only != read_only {
            let rec = SessionRec { read_only, ..rec.clone() };
            self.started(rec)?;
        }
        Ok(())
    }

    /// シェルのペインのエージェントを、同じ記録のまま起動し直した([`SessionRec::renewed`])
    pub fn renew(&mut self, id: &str) -> Result<()> {
        let Some(rec) = self.list.get(id) else { bail!("サーバーが知らないセッション: {id}") };
        if rec.model.is_some() {
            let rec = rec.clone().renewed();
            self.started(rec)?;
        }
        Ok(())
    }

    /// 渡した skill のバージョンを書き直す(シェルのペインのエージェントを、同じ記録のまま起動し直したとき)
    pub fn set_skills(&mut self, id: &str, skills: Option<String>) -> Result<()> {
        let Some(rec) = self.list.get(id) else { bail!("サーバーが知らないセッション: {id}") };
        if rec.skills != skills {
            let rec = SessionRec { skills, ..rec.clone() };
            self.started(rec)?;
        }
        Ok(())
    }

    /// 役を付ける(`None` は外す)。窓口を付けたときは、前に窓口だったセッションの ID を返す(移した先と同じなら返さない)
    pub fn set_role(&mut self, id: &str, role: Option<Role>) -> Result<Option<String>> {
        let Some(rec) = self.list.get(id) else { bail!("本体が知らないセッション: {id}") };
        if rec.stopped {
            bail!("止まったセッションには役を付けられない: {id}");
        }
        append_json(
            &self.path,
            &Line { v: LINE_VERSION, at_ms: now_ms(), ev: Event::Role { id: id.to_string(), role } },
        )?;
        self.revision += 1;
        Ok(apply_role(&mut self.list, id, role))
    }

    /// タスクリードのロールを付ける。止まっているものには、始めたときに戻るロールとして覚えさせる
    pub fn make_lead(&mut self, id: &str) -> Result<()> {
        let Some(rec) = self.list.get(id) else { bail!("サーバーが知らないセッション: {id}") };
        if rec.stopped && rec.last_role != Some(Role::Lead) {
            let rec = SessionRec { last_role: Some(Role::Lead), ..rec.clone() };
            self.started(rec)?;
        } else if !rec.stopped && rec.role != Some(Role::Lead) {
            self.set_role(id, Some(Role::Lead))?;
        }
        Ok(())
    }

    /// 役を外す(持ち手で終わっていると分かったセッションから。止まったものにはしない)。外した役は覚えておく。
    /// `started_ms` は終わりを確かめた起動のもの(あいだに resume で同じ ID が立て直されていたら、外さない)
    pub fn clear_role(&mut self, id: &str, started_ms: u64) -> Result<()> {
        if self.list.get(id).is_some_and(|r| r.role.is_some() && r.started_ms == started_ms) {
            append_json(
                &self.path,
                &Line { v: LINE_VERSION, at_ms: now_ms(), ev: Event::Lapsed { id: id.to_string() } },
            )?;
            if let Some(r) = self.list.get_mut(id) {
                lapse(r);
            }
            self.revision += 1;
        }
        Ok(())
    }

    /// いまの会話の ID を記録する(変わったときだけ書く)
    pub fn set_conversation(&mut self, id: &str, conversation: &str) -> Result<()> {
        // 会話の ID は、エージェントが始まると届く
        if self.reserved.contains(id) || self.list.contains_key(id) {
            self.reached(id, Some(Stage::Ready))?;
        }
        // 立てている最中(予約中)なら、記録したときに付ける(resume で立て直すときは、前の記録より新しい)
        if self.reserved.contains(id) {
            self.pending_conversation.insert(id.to_string(), conversation.to_string());
            return Ok(());
        }
        let Some(rec) = self.list.get(id) else { bail!("本体が知らないセッション: {id}") };
        if rec.conversation.as_deref() == Some(conversation) {
            return Ok(());
        }
        let ev = Event::Conversation { id: id.to_string(), conversation: conversation.to_string() };
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev })?;
        assign_conversation(&mut self.list, id, conversation);
        self.revision += 1;
        Ok(())
    }

    /// 実際に使っているモデルを記録する(替わったときだけ書く)
    pub fn set_model(&mut self, id: &str, model: &str) -> Result<()> {
        if self.reserved.contains(id) {
            self.pending_model.insert(id.to_string(), model.to_string());
            return Ok(());
        }
        let Some(rec) = self.list.get_mut(id) else { bail!("本体が知らないセッション: {id}") };
        if rec.model.as_deref() == Some(model) {
            return Ok(());
        }
        let ev = Event::Model { id: id.to_string(), model: model.to_string() };
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev })?;
        ran(rec, model.into());
        self.revision += 1;
        Ok(())
    }

    /// 会話 `conversation` を最後に持っていた、エージェント `agent` のセッション(いちばん新しく立てたもの)。
    /// 予約中のものは除く
    pub fn by_conversation(&self, agent: Agent, conversation: &str) -> Option<&SessionRec> {
        self.list
            .values()
            .filter(|r| r.agent == agent && r.conversation.as_deref() == Some(conversation))
            .filter(|r| !self.reserved.contains(&r.id))
            .max_by_key(|r| r.started_ms)
    }

    /// `id` が最後に持っていた会話が、別のセッションに移っていれば、いまそれを持つセッション
    pub fn heir(&self, id: &str) -> Option<&SessionRec> {
        let old = self.get(id)?;
        self.by_conversation(old.agent, old.lost.as_deref()?).filter(|r| r.id != id)
    }

    /// 記録にある ID を、立て直すために予約する(同時に同じ会話を立て直す頼みが、同じ ID を取り合わないように)
    pub fn reserve(&mut self, id: &str) -> bool {
        self.list.contains_key(id) && self.reserved.insert(id.to_string())
    }

    pub fn stopped(&mut self, id: &str) -> Result<()> {
        self.ended(id, false)
    }

    /// 止まったものにする。`quit` は、人が自分から終わらせたか
    pub fn ended(&mut self, id: &str, quit: bool) -> Result<()> {
        let ev = Event::Stopped { id: id.to_string(), quit };
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev })?;
        if let Some(r) = self.list.get_mut(id) {
            stop(r, quit);
        }
        self.revision += 1;
        Ok(())
    }
}

/// 立てた記録を入れる。同じ起動の書き直し(読むだけの道具にした、など)なら、持ったことのある会話を引き継ぐ
fn put(list: &mut BTreeMap<String, SessionRec>, mut r: SessionRec) {
    if let Some(old) = list.get(&r.id).filter(|o| o.pty == r.pty && o.pty_sock == r.pty_sock) {
        r.talks.extend(old.talks.iter().cloned());
        r.lost = old.lost.clone();
    }
    r.lost = r.lost.filter(|_| r.conversation.is_none());
    r.talks.extend(r.conversation.clone());
    list.insert(r.id.clone(), r);
}

/// 実際のモデルを入れる。立てたときに選んだものの記録があれば、そこにも入れる
fn ran(r: &mut SessionRec, model: String) {
    if let Some(p) = &mut r.pick {
        p.ran = Some(model.clone());
    }
    r.model = Some(model);
}

/// 会話を `id` に結び付ける。同じエージェントのほかのセッションからは外す(会話を最後に持っていたものだけを、resume で
/// 引き継ぐように)
fn assign_conversation(list: &mut BTreeMap<String, SessionRec>, id: &str, conversation: &str) {
    let Some(agent) = list.get(id).map(|r| r.agent) else { return };
    for r in list.values_mut() {
        if r.id == id {
            r.conversation = Some(conversation.to_string());
            r.talks.insert(conversation.to_string());
            r.lost = None;
        } else if r.agent == agent && r.conversation.as_deref() == Some(conversation) {
            r.lost = r.conversation.take();
        }
    }
}

/// 止まったものにする。役も外す(終わったエージェントに、窓口などの役が残って見えないように)。外した役は覚えておく
fn stop(r: &mut SessionRec, quit: bool) {
    // 終わり方が分からないまま止まったと記録したあとに、ラッパーから届くことがある。逆には変えない
    r.quit |= quit;
    r.stopped = true;
    lapse(r);
}

/// シェルのペインのエージェントを、人が自分から終わらせたか。`code` は終了コード(シグナルなら 128 を足したもの)。`told` は、
/// ラッパーに HUP か TERM が届いたか(Mac の再起動や、ウィンドウを閉じたとき。エージェントが片付けて 0 で終わっても、人が終わらせた
/// とはみなさない)
pub fn quit_by_hand(code: i32, told: bool) -> bool {
    !told && (code == 0 || code == 128 + libc::SIGINT)
}

/// エージェントが終わったので役を外し、resume で戻せるよう覚えておく(役が無ければ、前に覚えたものを残す)
fn lapse(r: &mut SessionRec) {
    if r.role.is_some() {
        r.last_role = r.role.take();
    }
}

/// 役を付ける。窓口は1つだけなので、付けたときはほかのセッションから外し、外したものの ID を返す
fn apply_role(list: &mut BTreeMap<String, SessionRec>, id: &str, role: Option<Role>) -> Option<String> {
    if !list.contains_key(id) {
        return None;
    }
    let mut moved = None;
    if role == Some(Role::Desk) {
        for r in list.values_mut().filter(|r| r.id != id && r.role == Some(Role::Desk)) {
            r.role = None;
            moved = Some(r.id.clone());
        }
        // 終わったセッションが覚えている窓口も消す(立て直したときに、窓口を取り返さないように)
        for r in list.values_mut().filter(|r| r.id != id && r.last_role == Some(Role::Desk)) {
            r.last_role = None;
        }
    }
    if let Some(r) = list.get_mut(id) {
        r.role = role;
        // 人が付け替えた・外したので、覚えていた役は使わない
        r.last_role = None;
    }
    moved
}

/// エージェントの状態を送るときの印。セッションごとに乱数で決める(16 進の小文字 32 文字)
pub fn status_token() -> Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// サブスクリプションで動かすので、子の環境から外す認証の変数のうち、Claude Code のもの(設計の文書の「6.」の
/// 「子のプロセスの環境は本体が組み立てる」)。設定ファイルからの抜け道は、立てる前に `auth.rs` が確かめる
pub const CLAUDE_AUTH_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];

/// 同じく、Codex のもの
pub const CODEX_AUTH_VARS: &[&str] = &["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"];

/// Codex のプロバイダーを固定する `-c` の値。設定で差し替えてあると、ChatGPT のログインが使われないのに、
/// `codex login status` からは分からないため
pub const CODEX_PROVIDER: &str = "model_provider=\"openai\"";

/// 立てるときの頼みの中身
/// 英小文字と数字の、でたらめな `len` 文字(ID に使う)
pub fn random_base36(len: u32) -> Result<String> {
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))?;
    let mut n = u64::from_ne_bytes(b) % 36u64.pow(len);
    let mut s = String::new();
    for _ in 0..len {
        s.insert(0, char::from_digit((n % 36) as u32, 36).unwrap());
        n /= 36;
    }
    Ok(s)
}

pub struct Launch<'a> {
    pub id: &'a str,
    pub agent: Agent,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub prompt: Option<&'a str>,
    /// 続きから始める会話
    pub resume: Option<&'a str>,
    /// 役の決まり(システムプロンプトの後ろに足す。Claude Code だけ)
    pub rules: Option<&'a str>,
    /// 本体の実行ファイル(hook や mod が呼ぶ garenne)
    pub exe: &'a Path,
    /// Claude Code の mod のフォルダ
    pub claude_mod: Option<&'a Path>,
    /// 場面ごとの手順を渡す引数([`crate::skills::hand`])
    pub skills: &'a [String],
    /// 状態を送る先(持ち手のソケット)と印。Codex には、シェルの環境を絞られても届くよう、引数でも渡す
    pub status: Option<(&'a str, &'a str)>,
    /// 読むだけの道具で立てる(レビューの役。Claude Code だけ)
    pub read_only: bool,
}

/// 子のコマンド
pub fn argv(l: &Launch) -> Result<Vec<String>> {
    let adapter = Adapter::of(l.agent);
    let mut v = adapter.command.clone();
    v.extend(agent_args(l.agent, l.id, l.exe, l.claude_mod, l.status)?);
    v.extend(l.skills.iter().cloned());
    match l.agent {
        Agent::Claude if l.read_only => v.extend(read_only_args()),
        Agent::Claude => v.extend(l.rules.into_iter().flat_map(|r| ["--append-system-prompt".into(), r.into()])),
        Agent::Codex => {
            if l.read_only {
                bail!("読むだけで立てられるのは Claude Code だけ");
            }
            v.extend(["-c".into(), CODEX_PROVIDER.into()]);
        }
    }
    v.extend(l.model.map(|m| adapter.model_args(m)).unwrap_or_default());
    v.extend(l.effort.map(|e| adapter.effort_args(e)).unwrap_or_default());
    if let Some(conv) = l.resume {
        let args = adapter.resume_args(conv);
        if args.is_empty() {
            bail!("{} の会話は、まだ続きから始められない", l.agent.name());
        }
        v.extend(args);
    }
    // 最初のプロンプトは `--` のあとに置く(- で始まる文がオプションと読まれないように)
    if let Some(p) = l.prompt {
        v.extend(["--".into(), p.into()]);
    }
    Ok(v)
}

/// 呼んだ人がエージェントのセッションの中にいるときの印。子に渡すと、入れ子のセッションと見なされたり、
/// 親の IDE や sandbox の設定を引き継いだりするので外す(`CODEX_SANDBOX` で始まるものも外す)
pub const AGENT_VARS: &[&str] = &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"];

/// garenne が立てたエージェントの中にいる印。ラッパーは、これがあれば ID をもらわずに本物へ渡す
/// (エージェントが Bash から呼ぶ `claude -p` などに、新しい ID を割り当てないように)
pub const AGENT_ENV: &str = "GARENNE_AGENT";

/// エージェントごとに、garenne の mod や hook を付ける引数(本物のコマンドの名前は含まない)。
/// Codex には、シェルの環境を絞られても状態が届くよう、持ち手のソケットと印も引数で渡す
pub fn agent_args(
    agent: Agent,
    id: &str,
    exe: &Path,
    claude_mod: Option<&Path>,
    status: Option<(&str, &str)>,
) -> Result<Vec<String>> {
    let mut v: Vec<String> = Vec::new();
    match agent {
        Agent::Claude => {
            let m = claude_mod.context("Claude Code の mod が見つからない(GARENNE_CLAUDE_MOD で指す)")?;
            v.extend(["--plugin-dir".into(), m.to_string_lossy().into_owned()]);
        }
        Agent::Codex => {
            v.extend(crate::codex::args(exe, Some(id))?);
            if let Some((sock, token)) = status {
                for (k, val) in [("GARENNE_PTY_SOCK", sock), ("GARENNE_STATUS_TOKEN", token)] {
                    v.extend([
                        "-c".into(),
                        format!("shell_environment_policy.set.{k}={}", serde_json::to_string(val)?),
                    ]);
                }
            }
        }
    }
    Ok(v)
}

/// `garenne` と、窓を出させない包み([`crate::windows`])だけを置いたフォルダ(`<データの置き場>/bin/<garenne の場所ごとの印>`)を用意して返す。子の PATH の先頭に
/// 置く(本体のあるフォルダを置くと、Nix のプロファイルのような共用のフォルダで、ほかのコマンドまで先に来るので)。
/// 中の `garenne` は `exe`(セッションを立てる本体やラッパーのもの。セッションが打つ garenne を、本体と同じ口の版に
/// するため)。`exe` ごとに分ける(古い版のラッパーが書き換えて、新しい本体が立てたセッションの garenne を古い版に
/// しないように)
pub fn garenne_bin_dir(data: &Path, exe: &Path) -> Result<PathBuf> {
    let target = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let key = crate::wrap::exe_key(target.to_str().context("garenne の場所が UTF-8 でない")?);
    garenne_pty::create_private_dir(&data.join("bin"))?;
    let dir = data.join("bin").join(key);
    garenne_pty::create_private_dir(&dir)?;
    // もう今の garenne(本体を入れ替えたあとに付け替えたもの)を指していれば、書き換えない(古い版のラッパーが、
    // 付け替えたものを古い版に戻さないように)
    let current = garenne_for_core(data);
    let keep = |link: &Path| {
        current.as_ref().is_some_and(|c| {
            link.canonicalize()
                .ok()
                .is_some_and(|t| crate::wrap::nix_wrapper(&t).canonicalize().ok().as_ref() == Some(c))
        })
    };
    let link = dir.join("garenne");
    if !keep(&link) {
        relink(&link, &target)?;
    }
    // 前の版が使っていた共用の場所(`<データの置き場>/bin/garenne`)も、これまでどおり書く(更新の前から動いている
    // セッションの PATH は、ここを指しているので)
    let shared = data.join("bin").join("garenne");
    if !keep(&shared) {
        relink(&shared, &target)?;
    }
    crate::windows::write_gates(data, &dir, None)?;
    Ok(dir)
}

/// セッションの PATH に置いた garenne(`<データの置き場>/bin/garenne` と `bin/<印>/garenne`)を、すべて `exe` に
/// 付け替える(本体を今の garenne に入れ替えたあと、動いているセッションが打つ garenne を本体と同じ版にするため)
pub fn relink_session_bins(data: &Path, exe: &Path) -> Result<()> {
    let target = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let bin = data.join("bin");
    let Ok(dirs) = std::fs::read_dir(&bin) else { return Ok(()) };
    for d in dirs.flatten() {
        let p = d.path();
        let link = if d.file_type().is_ok_and(|t| t.is_dir()) { p.join("garenne") } else { p };
        if link.file_name().is_some_and(|n| n == "garenne")
            && std::fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink())
        {
            relink(&link, &target)?;
            // 包みの無い版から動いているセッションにも、包みを置く
            if let Some(dir) = link.parent().filter(|d| *d != bin) {
                crate::windows::write_gates(data, dir, None)?;
            }
        }
    }
    Ok(())
}

/// `exe` を今の garenne にする(包んだ画面が、自分の garenne を)。`<データの置き場>/current-garenne` に、口の版と
/// 場所を1行ずつ書く(入れ替えで書くので、版と場所が食い違って見えることはない)。本体を立てるときに使う
/// ([`garenne_for_core`])
pub fn claim_garenne(data: &Path, exe: &Path) -> Result<()> {
    let target = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let target = target.to_str().context("garenne の場所が UTF-8 でない")?;
    garenne_pty::create_private_dir(data)?;
    let tmp = data.join(format!(".{CURRENT_GARENNE}.{}", std::process::id()));
    let _ = crate::discard::file(&tmp);
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        writeln!(f, "{}\n{target}", crate::proto::VERSION)?;
    }
    crate::discard::swap(&tmp, &data.join(CURRENT_GARENNE))?;
    Ok(())
}

const CURRENT_GARENNE: &str = "current-garenne";

/// 本体を立てる garenne:画面が決めた今の garenne の口の版が、呼んだ garenne と同じか新しければそれ(更新したあとに、
/// 古い版の CLI やラッパーから呼ばれても、古い版の本体を立てないように。そのときの呼び手の頼みは断られるが、画面と
/// そのセッションは使える)。口の版が同じなら、呼び手の中身が新しくても画面の版を使う。呼んだ方の口の版が新しい
/// (`nix run` で立てた、など)か、今の garenne が無い・使えなければ None(呼んだ garenne で立てる)。
/// Nix の包みの中身を指していれば、包みの方を返す(包みが足す PATH を、その版のものにするため)。
/// データの置き場と印のファイルが自分の持ち物で、ほかの人が書けず、立てるもの(包みと中身)と根までの上のフォルダが
/// 自分か root の持ち物で(Nix の store のものは root の持ち物)、ほかの人が書けないときだけ使う(ほかのユーザーが
/// 先に作った置き場の、その人が指したものを立てないように)
pub fn garenne_for_core(data: &Path) -> Option<PathBuf> {
    find_current(data, false)
}

/// [`garenne_for_core`] と同じで、印があるのに使わないとき、その理由を標準エラーに出す(本体を立てるときに使う)
pub fn garenne_for_core_noisy(data: &Path) -> Option<PathBuf> {
    find_current(data, true)
}

fn find_current(data: &Path, warn: bool) -> Option<PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let say = |msg: String| {
        if warn {
            eprintln!("garenne: {msg}");
        }
    };
    let me = unsafe { libc::getuid() };
    let mine = |m: &std::fs::Metadata| m.uid() == me && m.mode() & 0o022 == 0;
    let d = std::fs::symlink_metadata(data).ok()?;
    if !d.is_dir() || !mine(&d) {
        if data.join(CURRENT_GARENNE).exists() {
            say(format!(
                "{} が自分だけのフォルダでないので、画面が決めた garenne を使わない(chmod 700 で直る)",
                data.display()
            ));
        }
        return None;
    }
    // 印のファイルはリンクをたどらずに開き、開いたものを確かめて読む
    let mut f = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(data.join(CURRENT_GARENNE))
            .ok()?
    };
    let fm = f.metadata().ok()?;
    if !fm.is_file() || !mine(&fm) {
        say(format!("{} が自分だけのファイルでないので使わない", data.join(CURRENT_GARENNE).display()));
        return None;
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut f, &mut text).ok()?;
    let mut lines = text.lines();
    let v: u32 = lines.next()?.trim().parse().ok()?;
    if v < crate::proto::VERSION {
        return None;
    }
    let inner = Path::new(lines.next()?).canonicalize().ok()?;
    let outer = crate::wrap::nix_wrapper(&inner).canonicalize().ok()?;
    // 上のフォルダは根まで、自分か root の持ち物で、ほかの人が書けないか、root の持ち物で sticky(Nix の store など。
    // ほかの人は、自分のものしか入れ替えられない)
    let safe_dir = |m: &std::fs::Metadata| {
        (m.uid() == me || m.uid() == 0) && (m.mode() & 0o022 == 0 || (m.uid() == 0 && m.mode() & 0o1000 != 0))
    };
    let home = data.canonicalize().ok()?;
    for p in [&inner, &outer] {
        let m = std::fs::metadata(p).ok()?;
        if !m.is_file()
            || !(m.uid() == me || m.uid() == 0)
            || m.mode() & 0o022 != 0
            || m.permissions().mode() & 0o111 == 0
        {
            say(format!("画面が決めた {} は、自分か root だけのものでないか、実行できないので使わない", p.display()));
            return None;
        }
        for a in p.ancestors().skip(1) {
            // データの置き場の上のフォルダは見ない(そこを入れ替えられる人は、印のファイルごと入れ替えられるので、
            // 見ても守りにならない。Nix のサンドボックスの / のように、root の持ち物でないこともある)
            if home.starts_with(a) {
                continue;
            }
            if !safe_dir(&std::fs::metadata(a).ok()?) {
                say(format!("{} をほかの人が書けるので、画面が決めた {} を使わない", a.display(), p.display()));
                return None;
            }
        }
    }
    Some(outer)
}

/// `link` を `target` を指すリンクにする(同じなら触らない。差し替えは入れ替えで、途中の形を見せない)
fn relink(link: &Path, target: &Path) -> Result<()> {
    if std::fs::read_link(link).ok().as_deref() == Some(target) {
        return Ok(());
    }
    let dir = link.parent().context("リンクの置き場が無い")?;
    let tmp = dir.join(format!(".garenne.{}", std::process::id()));
    let _ = crate::discard::file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)?;
    crate::discard::swap(&tmp, link)?;
    Ok(())
}

/// 呼んだ人の環境から、認証の変数・エージェントの印・garenne が付けた Claude の一時フォルダ・シェルのペインの印・段の印(段の中から立てたセッションを、段の
/// 終わりに止めないように)と、PATH の相対の項目を外したもの
/// (相対の項目は、作業フォルダが呼んだ人と違うので、別のものを指してしまう)
pub fn clean_env(caller: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = caller
        .iter()
        .filter(|(k, v)| {
            let k = k.as_str();
            !(k == crate::claude_tmp::ENV && crate::claude_tmp::ours(v))
                && !CLAUDE_AUTH_VARS.contains(&k)
                && !CODEX_AUTH_VARS.contains(&k)
                && !AGENT_VARS.contains(&k)
                && k != crate::process::MARK_ENV
                && k != garenne_pty::STEP_SOCKS_ENV
                && k != crate::queue::HELD_ENV
                && k != crate::queue::WEIGHT_ENV
                // 1回だけの許しと、試しの印
                && !matches!(k, "GARENNE_IOS_SIM_SAID" | "IOS_SIM_TURN")
                && !k.starts_with("CODEX_SANDBOX")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    strip_pane_env(&mut env);
    // Xcode の更新で消えた SDK などを指したままなら渡さない(macOS の `/usr/bin/git` などが、開発ツールを入れるかを
    // 画面で聞いてくる。長く動いているセッションから立てると、古い場所を引き継ぐ)。
    // `macosx` のような名前や、権限が無くて確かめられないものは残す
    for k in ["SDKROOT", "DEVELOPER_DIR"] {
        if env.get(k).is_some_and(|v| v.starts_with('/') && matches!(Path::new(v).try_exists(), Ok(false))) {
            env.remove(k);
        }
    }
    if let Some(path) = env.get_mut("PATH") {
        *path = path.split(':').filter(|p| p.starts_with('/')).collect::<Vec<_>>().join(":");
    }
    env
}

/// 子の環境:[`clean_env`] に、garenne のセッションの印を入れる。`bin` は `garenne` だけを置いたフォルダ
pub fn env(
    caller: &BTreeMap<String, String>,
    id: &str,
    exe: &Path,
    bin: &Path,
    sock: &Path,
    data: &Path,
) -> BTreeMap<String, String> {
    let mut env = clean_env(caller);
    env.insert(crate::SESSION_ENV.into(), id.into());
    // 声かけのとおり `garenne inbox` と打てば、この本体の garenne が走るよう、PATH の先頭に置く
    let caller_path = env.get("PATH").cloned().unwrap_or_default();
    let path: Vec<&str> = bin.to_str().into_iter().chain(caller_path.split(':').filter(|p| !p.is_empty())).collect();
    env.insert("PATH".into(), path.join(":"));
    env.insert("GARENNE_BIN".into(), exe.to_string_lossy().into_owned());
    env.insert("GARENNE_CORE_SOCK".into(), sock.to_string_lossy().into_owned());
    env.insert("GARENNE_DATA_DIR".into(), data.to_string_lossy().into_owned());
    env.insert(AGENT_ENV.into(), "1".into());
    let quiet = crate::windows::quiet_env(bin, env.get("NODE_OPTIONS").map(String::as_str));
    env.extend(quiet.into_iter().map(|(k, v)| (k.to_string(), v)));
    env
}

/// Claude Code の mod のフォルダ:`GARENNE_CLAUDE_MOD`、無ければ本体の実行ファイルの `../share/garenne/mods/`
/// (Nix のパッケージ)、無ければ上へたどってリポジトリの `mods/`(cargo でビルドしたもの)
pub fn find_claude_mod(exe: &Path) -> Option<PathBuf> {
    let ok = |p: &Path| p.join(".claude-plugin/plugin.json").is_file();
    if let Some(p) = std::env::var_os("GARENNE_CLAUDE_MOD").map(PathBuf::from) {
        return (p.is_absolute() && ok(&p)).then_some(p);
    }
    bundled_mod(exe)
}

/// 本体と一緒に入っている mod のフォルダ(`GARENNE_CLAUDE_MOD` を見ない)
pub fn bundled_mod(exe: &Path) -> Option<PathBuf> {
    let ok = |p: &Path| p.join(".claude-plugin/plugin.json").is_file();
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let bin = exe.parent()?;
    let share = bin.join("../share/garenne/mods/garenne-claude");
    if ok(&share) {
        return share.canonicalize().ok();
    }
    bin.ancestors().map(|d| d.join("mods/garenne-claude")).find(|p| ok(p))
}

/// PTY の持ち手の実行ファイル:`GARENNE_PTY_BIN`、無ければ本体の隣、無ければ PATH
pub fn find_pty(exe: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if let Some(p) = std::env::var_os("GARENNE_PTY_BIN").map(PathBuf::from) {
        return (p.is_absolute() && runnable(&p)).then_some(p);
    }
    let sibling = exe.parent()?.join("garenne-pty");
    if runnable(&sibling) {
        return Some(sibling);
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|d| d.is_absolute())
        .map(|d| d.join("garenne-pty"))
        .find(|p| runnable(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch<'a>(agent: Agent, exe: &'a Path, m: &'a Path) -> Launch<'a> {
        Launch {
            id: "x-abc123",
            agent,
            model: Some("sonnet"),
            effort: Some("high"),
            prompt: Some("-n で始まる指示"),
            resume: None,
            rules: None,
            exe,
            claude_mod: Some(m),
            skills: &[],
            status: Some(("/s.sock", "tok")),
            read_only: false,
        }
    }

    #[test]
    fn claude_argv() {
        let v = argv(&launch(Agent::Claude, Path::new("/g"), Path::new("/m"))).unwrap();
        assert_eq!(
            v,
            ["claude", "--plugin-dir", "/m", "--model", "sonnet", "--effort", "high", "--", "-n で始まる指示"]
        );
        let v =
            argv(&Launch { rules: Some("決まり"), ..launch(Agent::Claude, Path::new("/g"), Path::new("/m")) }).unwrap();
        assert_eq!(v[3..5], ["--append-system-prompt", "決まり"]);
        // 読むだけ(レビュー)は、道具を絞る。最初のプロンプトは、そのあとの `--` のあと
        let v = argv(&Launch { read_only: true, ..launch(Agent::Claude, Path::new("/g"), Path::new("/m")) }).unwrap();
        let i = v.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(v[i + 1], "Read,Grep,Glob");
        assert_eq!(&v[v.len() - 2..], ["--", "-n で始まる指示"]);
        // Codex は読むだけでは立てない(対話のレビューは Claude Code だけ)
        assert!(argv(&Launch { read_only: true, ..launch(Agent::Codex, Path::new("/g"), Path::new("/m")) }).is_err());
    }

    #[test]
    fn codex_argv() {
        let v = argv(&launch(Agent::Codex, Path::new("/g"), Path::new("/m"))).unwrap();
        assert_eq!(v[0], "codex");
        assert!(v.iter().any(|a| a.starts_with("hooks.SessionStart=")));
        assert!(v.iter().any(|a| a == "shell_environment_policy.set.GARENNE_SESSION_ID=\"x-abc123\""));
        assert_eq!(
            &v[v.len() - 8..],
            [
                "-c",
                "model_provider=\"openai\"",
                "-m",
                "sonnet",
                "-c",
                "model_reasoning_effort=\"high\"",
                "--",
                "-n で始まる指示"
            ]
        );
        assert!(v.iter().any(|a| a == "shell_environment_policy.set.GARENNE_STATUS_TOKEN=\"tok\""));
        assert!(v.iter().any(|a| a == "shell_environment_policy.set.GARENNE_PTY_SOCK=\"/s.sock\""));
    }

    /// 試験ごとの空のフォルダ(落としたあとは、次に同じ名前で作るときに消す)
    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-session-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rec(id: &str) -> SessionRec {
        SessionRec {
            id: id.into(),
            agent: Agent::Claude,
            pty: "p".into(),
            pty_sock: "/s".into(),
            cwd: "/".into(),
            started_ms: 0,
            stopped: false,
            quit: false,
            pane: false,
            status_token: None,
            wrapper_pid: None,
            wrapper_start: None,
            role: None,
            conversation: None,
            model: None,
            talks: Default::default(),
            lost: None,
            last_role: None,
            relaunchable: false,
            read_only: false,
            skills: None,
            pick: None,
            stage: None,
            environment: None,
        }
    }

    /// 前のバージョンが書いた行(役の名前を画面で替えても、記録の中の値は desk・lead のまま)
    #[test]
    fn records_written_with_the_old_role_values_are_read() {
        let dir = tmp("old-roles");
        let started = |id: &str, more: &str| {
            format!(
                r#"{{"v":1,"t":"started","id":"{id}","agent":"claude","pty":"p","pty_sock":"/s","cwd":"/","started_ms":0{more}}}"#
            )
        };
        let lines = [
            started("a", ""),
            started("b", r#","role":"lead""#),
            started("c", ""),
            r#"{"v":1,"t":"role","id":"a","role":"desk"}"#.into(),
            r#"{"v":1,"t":"role","id":"c","role":"lead"}"#.into(),
            r#"{"v":1,"t":"lapsed","id":"c"}"#.into(),
        ];
        let log = lines.join("\n") + "\n";
        std::fs::write(dir.join("sessions.jsonl"), &log).unwrap();
        for l in &lines {
            check_line(l.as_bytes()).unwrap();
        }
        let s = Sessions::load(&dir).unwrap();
        let role = |id: &str| s.get(id).unwrap().role;
        assert_eq!((role("a"), role("b"), role("c")), (Some(Role::Desk), Some(Role::Lead), None));
        assert_eq!(s.get("c").unwrap().last_role, Some(Role::Lead));
        // 新しく書く行も、同じ値で書く(前のバージョンに戻しても読める)
        assert_eq!(serde_json::to_value([Role::Desk, Role::Lead]).unwrap(), serde_json::json!(["desk", "lead"]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_an_agent_that_ended_by_itself_or_by_ctrl_c_was_quit_by_hand() {
        assert!(quit_by_hand(0, false) && quit_by_hand(130, false));
        // エラー・HUP・KILL・TERM
        assert!([1, 127, 129, 137, 143].iter().all(|c| !quit_by_hand(*c, false)));
        // 終わるよう言われて、片付けて 0 で終わった
        assert!(!quit_by_hand(0, true));
    }

    #[test]
    fn how_a_session_ended_is_kept_until_it_starts_again() {
        let dir = tmp("quit");
        let mut s = Sessions::load(&dir).unwrap();
        let rec = |id: &str| SessionRec::new(id.into(), Agent::Claude, "p".into(), "/s".into(), "/".into());
        for id in ["a", "b", "c"] {
            s.started(rec(id)).unwrap();
            s.ended(id, id == "a").unwrap();
        }
        // 人が終わらせたことは、消えない。あとから届いても、記録する
        s.stopped("a").unwrap();
        s.ended("b", true).unwrap();
        let quit = |s: &Sessions| ["a", "b", "c"].map(|id| s.get(id).unwrap().quit);
        assert_eq!((quit(&s), quit(&Sessions::load(&dir).unwrap())), ([true, true, false], [true, true, false]));
        let again = s.get("a").unwrap().clone().again("q".into(), "/s".into(), "c".into(), None);
        s.started(again).unwrap();
        s.stopped("a").unwrap();
        assert_eq!(quit(&Sessions::load(&dir).unwrap()), [false, true, false]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_returning_desk_gives_way_to_another_one() {
        let dir = tmp("keep-desk");
        let mut s = Sessions::load(&dir).unwrap();
        let back = |s: &Sessions, role| {
            let mut r = SessionRec { role: Some(role), ..rec("a") };
            s.keep_desk(&mut r);
            r.role
        };
        s.started(SessionRec { role: Some(Role::Desk), ..rec("a") }).unwrap();
        s.started(rec("b")).unwrap();
        // 前の自分の記録は、ほかのセッションに数えない
        assert_eq!(back(&s, Role::Desk), Some(Role::Desk));
        s.set_role("b", Some(Role::Desk)).unwrap();
        assert_eq!(back(&s, Role::Desk), None);
        assert_eq!(back(&s, Role::Lead), Some(Role::Lead));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_begun_session_stays_begun_after_a_restart() {
        let dir = tmp("stage");
        let mut s = Sessions::load(&dir).unwrap();
        let at = |s: &Sessions, id: &str| s.get(id).unwrap().stage;
        s.started(SessionRec { stage: Some(Stage::Spawned), ..rec("a") }).unwrap();
        assert_eq!(at(&Sessions::load(&dir).unwrap(), "a"), Some(Stage::Spawned));
        s.set_conversation("a", "talk").unwrap();
        assert_eq!(at(&s, "a"), Some(Stage::Ready));
        // 最初の頼みを受け取ったと言うのは、1回だけ
        assert!(s.reached("a", None).unwrap());
        assert!(!s.reached("a", None).unwrap());
        // 会話が変わっても、本体が起動し直しても、戻らない
        s.set_conversation("a", "talk-2").unwrap();
        assert_eq!(at(&s, "a"), None);
        assert_eq!(at(&Sessions::load(&dir).unwrap(), "a"), None);
        // 記録する前に届いたものも、なくさない
        let id = s.mint_id(Agent::Codex, |_| false).unwrap();
        s.reached(&id, None).unwrap();
        s.set_conversation(&id, "talk-3").unwrap();
        s.started(SessionRec { agent: Agent::Codex, stage: Some(Stage::Spawned), ..rec(&id) }).unwrap();
        assert_eq!(at(&s, &id), None);
        // 前の版が書いた記録には段が無い。始まっているとみなす
        s.started(rec("old")).unwrap();
        assert_eq!(at(&Sessions::load(&dir).unwrap(), "old"), None);
    }

    #[test]
    fn desk_moves_and_survives_reload() {
        let dir = tmp("desk");
        let mut s = Sessions::load(&dir).unwrap();
        for id in ["a", "b", "c"] {
            s.started(rec(id)).unwrap();
        }
        assert_eq!(s.set_role("a", Some(Role::Desk)).unwrap(), None);
        assert_eq!(s.set_role("c", Some(Role::Lead)).unwrap(), None);
        // 窓口は1つだけ。b に付けると a から外れる
        assert_eq!(s.set_role("b", Some(Role::Desk)).unwrap(), Some("a".into()));
        assert_eq!(s.set_role("b", Some(Role::Desk)).unwrap(), None);
        let roles = |s: &Sessions| s.all().map(|r| (r.id.clone(), r.role)).collect::<Vec<_>>();
        let want = vec![("a".into(), None), ("b".into(), Some(Role::Desk)), ("c".into(), Some(Role::Lead))];
        assert_eq!(roles(&s), want);
        assert_eq!(roles(&Sessions::load(&dir).unwrap()), want);
        s.set_role("c", None).unwrap();
        assert_eq!(Sessions::load(&dir).unwrap().get("c").unwrap().role, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ended_role_and_conversation_survive_reload() {
        let dir = tmp("lapse");
        let mut s = Sessions::load(&dir).unwrap();
        for id in ["a", "b", "c"] {
            s.started(rec(id)).unwrap();
        }
        s.set_conversation("a", "conv-a").unwrap();
        s.set_role("a", Some(Role::Lead)).unwrap();
        s.set_role("b", Some(Role::Desk)).unwrap();
        s.set_role("c", Some(Role::Implement)).unwrap();
        // 終わって外れた役は覚える(持ち手で終わったと分かったときも、止めたときも)
        s.clear_role("a", 1).unwrap();
        assert_eq!(s.get("a").unwrap().role, Some(Role::Lead), "ほかの起動の終わりでは外さない");
        s.clear_role("a", 0).unwrap();
        s.stopped("b").unwrap();
        // 人が外したものは覚えない
        s.set_role("c", None).unwrap();
        s.stopped("c").unwrap();
        let got = |s: &Sessions, id: &str| {
            let r = s.get(id).unwrap();
            (r.role, r.last_role, r.conversation.clone())
        };
        for s in [&s, &Sessions::load(&dir).unwrap()] {
            assert_eq!(got(s, "a"), (None, Some(Role::Lead), Some("conv-a".into())));
            assert_eq!(got(s, "b"), (None, Some(Role::Desk), None));
            assert_eq!(got(s, "c"), (None, None, None));
        }
        assert_eq!(s.by_conversation(Agent::Claude, "conv-a").map(|r| r.id.as_str()), Some("a"));
        // 同じ会話をほかのセッションが持ったら、そちらだけが持つ(読み直しても)
        s.set_conversation("c", "conv-a").unwrap();
        assert_eq!(s.by_conversation(Agent::Claude, "conv-a").map(|r| r.id.as_str()), Some("c"));
        assert_eq!(Sessions::load(&dir).unwrap().get("a").unwrap().conversation, None);
        s.set_conversation("a", "conv-a").unwrap();
        assert!(s.by_conversation(Agent::Codex, "conv-a").is_none());
        // 予約したものは選ばない
        assert!(s.reserve("a"));
        assert!(!s.reserve("a"));
        assert!(s.by_conversation(Agent::Claude, "conv-a").is_none());
        // ほかに窓口を付けたら、終わったセッションが覚えている窓口は消える
        s.started(rec("d")).unwrap();
        s.set_role("d", Some(Role::Desk)).unwrap();
        assert_eq!(s.get("b").unwrap().last_role, None);
        assert_eq!(Sessions::load(&dir).unwrap().get("b").unwrap().last_role, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn conversation_before_record_is_kept_until_started() {
        let dir = tmp("pending");
        let mut s = Sessions::load(&dir).unwrap();
        let id = s.mint_id(Agent::Codex, |_| false).unwrap();
        // 記録する前(立てている最中)に届いた会話の ID は、記録したときに付ける
        s.set_conversation(&id, "t-1").unwrap();
        s.started(SessionRec { agent: Agent::Codex, ..rec(&id) }).unwrap();
        assert_eq!(s.get(&id).unwrap().conversation.as_deref(), Some("t-1"));
        assert_eq!(Sessions::load(&dir).unwrap().get(&id).unwrap().conversation.as_deref(), Some("t-1"));
        // 立てられなかった ID のものは捨てる
        let other = s.mint_id(Agent::Codex, |_| false).unwrap();
        s.set_conversation(&other, "t-2").unwrap();
        s.release(&other);
        assert!(s.set_conversation(&other, "t-2").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_conversation_of_a_run_is_remembered_after_reload() {
        let dir = tmp("talks");
        let mut s = Sessions::load(&dir).unwrap();
        s.started(rec("a")).unwrap();
        s.started(rec("b")).unwrap();
        for (id, conv) in [("a", "x"), ("a", "y"), ("b", "x"), ("b", "z")] {
            s.set_conversation(id, conv).unwrap();
        }
        // 届け出たときに分かっている会話(続きを、新しい ID で開いたとき)は、立てた記録に入る
        s.started(SessionRec { talks: ["t".to_string()].into(), ..rec("c") }).unwrap();
        // 同じ起動の書き直しでは、忘れない
        s.set_read_only("a", true).unwrap();
        let talks = |s: &Sessions, id: &str| s.get(id).unwrap().talks.iter().cloned().collect::<Vec<_>>().concat();
        for s in [&s, &Sessions::load(&dir).unwrap()] {
            assert_eq!((talks(s, "a"), talks(s, "b"), talks(s, "c")), ("xy".into(), "xz".into(), "t".into()));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_last_conversation_leads_to_the_session_that_took_it() {
        let dir = tmp("heir");
        let mut s = Sessions::load(&dir).unwrap();
        for id in ["a", "b", "c"] {
            s.started(rec(id)).unwrap();
        }
        let heir = |s: &Sessions| s.heir("a").map(|r| r.id.clone());
        let both = |s: &Sessions| {
            let again = heir(&Sessions::load(&dir).unwrap());
            assert_eq!(again, heir(s));
            again
        };
        s.set_conversation("a", "x").unwrap();
        assert_eq!(both(&s), None);
        s.set_conversation("b", "x").unwrap();
        // 止まっても、書き直しても、忘れない
        s.set_read_only("a", true).unwrap();
        s.stopped("a").unwrap();
        assert_eq!(both(&s).as_deref(), Some("b"));
        // さらに移ったら、いま持つもの
        s.set_conversation("c", "x").unwrap();
        assert_eq!(both(&s).as_deref(), Some("c"));
        // 止まっているものも、タスクリードとして始まる
        s.stopped("c").unwrap();
        s.make_lead("c").unwrap();
        for s in [&s, &Sessions::load(&dir).unwrap()] {
            let c = s.get("c").unwrap();
            assert_eq!((c.stopped, c.role, c.last_role), (true, None, Some(Role::Lead)));
        }
        assert_eq!(both(&s).as_deref(), Some("c"));
        // 別の会話に替えたら、もう誰も持っていない
        s.set_conversation("c", "y").unwrap();
        assert_eq!(both(&s), None);
        // 自分が別の会話を始めたあとでは、前の会話が移った先は見ない
        s.set_conversation("b", "x").unwrap();
        s.set_conversation("a", "z").unwrap();
        assert_eq!(both(&s), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn role_is_refused_for_stopped_and_unknown() {
        let dir = tmp("refuse");
        let mut s = Sessions::load(&dir).unwrap();
        s.started(rec("a")).unwrap();
        s.started(rec("b")).unwrap();
        s.set_role("b", Some(Role::Lead)).unwrap();
        s.stopped("b").unwrap();
        // 止まると役は外れる(読み直しても)
        assert_eq!(s.get("b").unwrap().role, None);
        assert_eq!(Sessions::load(&dir).unwrap().get("b").unwrap().role, None);
        assert!(s.set_role("b", Some(Role::Lead)).is_err());
        assert!(s.set_role("x", Some(Role::Lead)).is_err());
        assert_eq!(s.get("a").unwrap().role, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn env_drops_auth_and_marks_session() {
        let caller = BTreeMap::from([
            ("PATH".to_string(), "/bin:bin:.:".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "sk".to_string()),
            ("OPENAI_API_KEY".to_string(), "sk".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
            ("CODEX_SANDBOX_NETWORK_DISABLED".to_string(), "1".to_string()),
            ("SDKROOT".to_string(), "/nonexistent/MacOSX1.sdk".to_string()),
            ("DEVELOPER_DIR".to_string(), "/".to_string()),
            ("CLAUDE_CODE_TMPDIR".to_string(), "/s/garenne/claude-tmp/claude-other1".to_string()),
        ]);
        assert!(!clean_env(&caller).contains_key("CLAUDE_CODE_TMPDIR"));
        let mine = BTreeMap::from([("CLAUDE_CODE_TMPDIR".to_string(), "/mine".to_string())]);
        assert_eq!(clean_env(&mine), mine);
        let e = env(&caller, "x-1", Path::new("/g"), Path::new("/"), Path::new("/s"), Path::new("/d"));
        assert!(!e.contains_key("ANTHROPIC_API_KEY") && !e.contains_key("OPENAI_API_KEY"));
        assert!(!e.contains_key("CLAUDECODE") && !e.contains_key("CODEX_SANDBOX_NETWORK_DISABLED"));
        // もう無い SDK は渡さず、あるものは残す
        assert!(!e.contains_key("SDKROOT") && e["DEVELOPER_DIR"] == "/");
        assert_eq!(e["PATH"], "/:/bin");
        assert_eq!(e["GARENNE_SESSION_ID"], "x-1");
        assert_eq!(e["GARENNE_BIN"], "/g");
    }

    #[test]
    fn pane_dirs_are_taken_out_of_the_path() {
        let mut env: BTreeMap<String, String> = [
            ("PATH", "/w/bin:/w/cli/k:/usr/bin"),
            ("GARENNE_WRAP_DIR", "/w/bin"),
            ("GARENNE_CLI_DIR", "/w/cli/k"),
            ("HOME", "/h"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        strip_pane_env(&mut env);
        assert_eq!(env["PATH"], "/usr/bin");
        assert!(!env.contains_key("GARENNE_WRAP_DIR") && !env.contains_key("GARENNE_CLI_DIR"));
        assert_eq!(env["HOME"], "/h");
    }

    #[test]
    fn core_garenne_is_the_screens_unless_the_caller_is_newer() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("current");
        // umask に寄らないように、権限を決める
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let data = dir.join("data");
        let exe = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p.canonicalize().unwrap()
        };
        let (new, old) = (exe("new"), exe("old"));
        assert_eq!(garenne_for_core(&data), None);
        // セッションの PATH の garenne は、立てた本体やラッパーのもの
        claim_garenne(&data, &new).unwrap();
        garenne_bin_dir(&data, &old).unwrap();
        let bin = garenne_bin_dir(&data, &old).unwrap();
        assert_eq!(std::fs::canonicalize(bin.join("garenne")).unwrap(), old);
        // garenne ごとに分ける
        assert_ne!(garenne_bin_dir(&data, &new).unwrap(), bin);
        // 前の版が使っていた共用の場所も書く
        assert_eq!(std::fs::canonicalize(data.join("bin/garenne")).unwrap(), new);
        // 今の garenne に付け替えたものは、古い版の garenne が書いても戻さない
        relink_session_bins(&data, &new).unwrap();
        garenne_bin_dir(&data, &old).unwrap();
        assert_eq!(std::fs::canonicalize(bin.join("garenne")).unwrap(), new);
        assert_eq!(std::fs::canonicalize(data.join("bin/garenne")).unwrap(), new);
        // 本体は、画面が決めたもので立てる
        assert_eq!(garenne_for_core(&data), Some(new.clone()));
        // 画面の版が呼んだ garenne より古ければ、使わない
        let mark = data.join("current-garenne");
        let write = |v: u32| {
            std::fs::write(&mark, format!("{v}\n{}\n", new.display())).unwrap();
            std::fs::set_permissions(&mark, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        write(crate::proto::VERSION - 1);
        assert_eq!(garenne_for_core(&data), None);
        write(crate::proto::VERSION + 1);
        assert_eq!(garenne_for_core(&data), Some(new.clone()));
        // Nix の包みの中身を指していれば、包みを立てる
        let wrapped = exe(".garenne-wrapped");
        let outer = exe("garenne");
        claim_garenne(&data, &wrapped).unwrap();
        assert_eq!(garenne_for_core(&data), Some(outer.clone()));
        // 包みをほかの人が書けるなら使わない
        std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(garenne_for_core(&data), None);
        // ほかの人が書けるもの、消えたものは使わない
        claim_garenne(&data, &new).unwrap();
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(garenne_for_core(&data), None);
        std::fs::remove_file(&new).unwrap();
        assert_eq!(garenne_for_core(&data), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
