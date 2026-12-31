//! 作業環境:エージェントのセッションを、どこで動かすか(この Mac・Codex のクラウド)。
//!
//! 使う人が `$XDG_CONFIG_HOME/garenne/environments.toml` に書く。無ければ、この Mac(`here`)だけで、始め方は前と同じ。
//! 間違いは、読み込みのときに、見つかったものを全部まとめて断る(`profiles.toml` と同じ)。
//!
//! 種類ごとの違い(コマンドの作り方・環境の ID の渡し方・使えるエージェント・garenne とつながるか)は、このファイルだけが知っている。
//! ほかの所は、[`Environment`] に聞く。種類を足すときも、ここだけを直す。
//!
//! 重い処理をどの機械で動かすかの一覧(`places.toml`)は、別のもの([`crate::places`])。

use crate::adapter::Adapter;
use crate::profile::{Errors, read_table};
use crate::session::Agent;
use crate::setup::{Feature, Step, made};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// この Mac の名前。設定に書かなくても、いつもある
pub const HERE: &str = "here";

/// 種類
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// この Mac
    Local,
    /// Codex のクラウド。対話の画面だけがこの Mac で動き、作業は、環境 `id` で OpenAI の側が動かす
    CodexCloud { id: String },
}

const LOCAL: &str = "local";
const CODEX_CLOUD: &str = "codex-cloud";
/// Codex の画面を、クラウドにつなぐ指定
const CLOUD: &str = "--cloud";

/// 人がペインで打ったコマンドの引数 `args` が、この Mac の外で動くセッションを開くか(garenne の hook と MCP は、そこでは動かない)
pub fn elsewhere(agent: Agent, args: &[String]) -> bool {
    agent == Agent::Codex && args.iter().take_while(|a| *a != "--").any(|a| a == CLOUD)
}

/// 作業環境の1件
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub name: String,
    /// どのリポジトリのものか(`持ち主/名前`)
    pub repo: Option<String>,
    kind: Kind,
}

impl Environment {
    fn here() -> Environment {
        Environment { name: HERE.into(), repo: None, kind: Kind::Local }
    }

    /// 人に見せる、種類の名前
    pub fn label(&self) -> &'static str {
        match self.kind {
            Kind::Local => "この Mac",
            Kind::CodexCloud { .. } => "Codex のクラウド",
        }
    }

    /// この環境で始めるエージェント。`asked` は、頼んだ側が指したもの
    pub fn agent(&self, asked: Option<Agent>) -> Result<Agent> {
        match (&self.kind, asked) {
            (Kind::Local, Some(a)) => Ok(a),
            (Kind::Local, None) => bail!("作業環境 {} では、エージェント(claude・codex)も書く", self.name),
            (Kind::CodexCloud { .. }, None | Some(Agent::Codex)) => Ok(Agent::Codex),
            (Kind::CodexCloud { .. }, Some(a)) => {
                bail!("作業環境 {} で始められるのは codex だけ({} は使えない)", self.name, a.name())
            }
        }
    }

    /// セッションが garenne とつながるか(通知を読む・状態を送る・ロールを受け持つ)。つながらないものとは、人がペインで話す
    pub fn connected(&self) -> bool {
        self.kind == Kind::Local
    }

    /// ペインで起動するコマンド。None なら、この Mac のふつうの始め方([`crate::session::argv`])
    pub fn command(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        prompt: Option<&str>,
    ) -> Result<Option<Vec<String>>> {
        let Kind::CodexCloud { id } = &self.kind else { return Ok(None) };
        // Codex は、--cloud と一緒に渡した `-c` の上書きの多くを断って終わる(0.180.0 で、model_provider と
        // model_reasoning_effort を確かめた)。effort を渡す指定はほかに無い。プロバイダーも `-c` で固定しない
        if effort.is_some() {
            bail!("作業環境 {} では effort を指せない(ペインの中で変える)", self.name);
        }
        let codex = Adapter::of(Agent::Codex);
        // garenne の hook と MCP は渡さない(この Mac の場所を指すので、クラウドの中では動かない)
        let mut v = codex.command.clone();
        v.extend([CLOUD.into(), "--env".into(), id.clone()]);
        v.extend(model.map(|m| codex.model_args(m)).unwrap_or_default());
        // 最初の頼みは `--` のあとに置く(- で始まる文がオプションと読まれないように)
        v.extend(prompt.into_iter().flat_map(|p| ["--".into(), p.into()]));
        Ok(Some(v))
    }

    /// 一覧に出すもの
    pub fn view(&self) -> View {
        View { name: self.name.clone(), kind: self.label().into(), repo: self.repo.clone() }
    }

    /// セッションの記録に残すもの
    pub fn mark(&self) -> Mark {
        Mark { name: self.name.clone(), connected: self.connected() }
    }
}

/// セッションの記録に残す、始めたときの作業環境(設定から消えたあとも、そのまま残る)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Mark {
    pub name: String,
    /// garenne とつながるか([`Environment::connected`])
    pub connected: bool,
}

/// 一覧の1行(環境の ID は出さない)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub name: String,
    /// 人に見せる、種類の名前
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

/// 一覧(この Mac が先頭で、あとは名前の順)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environments(Vec<Environment>);

impl Environments {
    pub fn all(&self) -> &[Environment] {
        &self.0
    }

    pub fn get(&self, name: &str) -> Result<&Environment> {
        self.0.iter().find(|e| e.name == name).with_context(|| {
            let names = self.0.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join("・");
            format!("作業環境 {name:?} が無い(あるのは {names}。environments.toml に書く)")
        })
    }
}

/// 設定のファイル(設定のフォルダが決まらなければ None)
pub fn user_file() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("environments.toml"))
}

/// 自分の設定を読む。ファイルが無ければ、この Mac だけ
pub fn load() -> Result<Environments> {
    let read = user_file().map_or(Ok(None), |p| read_file(&p))?;
    Ok(read.unwrap_or_else(|| Environments(vec![Environment::here()])))
}

/// ファイルを読んで確かめる。無ければ None
pub fn read_file(p: &Path) -> Result<Option<Environments>> {
    let what = || format!("作業環境の設定 {} が使えない", p.display());
    let text = crate::read_setting(p).with_context(what)?;
    text.map(|t| parse(&t)).transpose().with_context(what)
}

/// 書いてある文を読んで確かめる。間違いは、見つかったものを全部まとめて(1行に1つ)返す
pub fn parse(text: &str) -> Result<Environments> {
    let top = read_table(text)?;
    let mut errs = Errors::default();
    let mut all = BTreeMap::new();
    for (k, v) in &top {
        match (k.as_str(), v) {
            ("environment", Value::Table(list)) => {
                for (name, v) in list {
                    if let Some(e) = environment(name, v, &mut errs) {
                        all.insert(name.clone(), e);
                    }
                }
            }
            ("environment", _) => errs.add(k, "[environment.<名前>] で書く"),
            _ => errs.add(k, "書けない(書けるのは [environment.<名前>])"),
        }
    }
    errs.done()?;
    let here = all.remove(HERE).unwrap_or_else(Environment::here);
    Ok(Environments(std::iter::once(here).chain(all.into_values()).collect()))
}

fn environment(name: &str, v: &Value, errs: &mut Errors) -> Option<Environment> {
    let at = format!("environment.{name}");
    if !crate::workflow::valid_name(name) {
        errs.add(&at, "名前は、小文字の英字で始め、小文字の英字・数字・- だけで 32 文字まで");
    }
    let Value::Table(t) = v else {
        errs.add(&at, "表([environment.<名前>])で書く");
        return None;
    };
    let kind = text(&at, t, "kind", errs);
    let cloud = match kind {
        Some(LOCAL) => false,
        Some(CODEX_CLOUD) => true,
        Some(k) => {
            errs.add(&format!("{at}.kind"), format!("知らない種類 {k:?}(使えるのは {LOCAL}・{CODEX_CLOUD})"));
            return None;
        }
        None => {
            if !t.contains_key("kind") {
                errs.add(&at, format!("kind(種類)が無い({LOCAL}・{CODEX_CLOUD})"));
            }
            return None;
        }
    };
    if cloud && name == HERE {
        errs.add(&at, format!("{HERE} は、この Mac の名前。kind は {LOCAL} だけ"));
    }
    let keys: &[&str] = if cloud { &["kind", "repo", "id"] } else { &["kind", "repo"] };
    for k in t.keys().filter(|k| !keys.contains(&k.as_str())) {
        errs.add(&format!("{at}.{k}"), format!("書けない(書けるのは {})", keys.join("・")));
    }
    for k in keys.iter().skip(1).filter(|k| cloud && !t.contains_key(**k)) {
        errs.add(&at, format!("{k} が無い"));
    }
    let repo = text(&at, t, "repo", errs);
    if let Some(r) = repo.filter(|r| !is_repo(r)) {
        errs.add(&format!("{at}.repo"), format!("持ち主/名前 の形で書く: {r:?}"));
    }
    let kind = if cloud {
        let id = text(&at, t, "id", errs)?;
        // 値は出さない(ほかのものを貼り間違えていることがある)
        if !usable_id(id) {
            errs.add(&format!("{at}.id"), "環境の ID に使えない(空・- で始まる・改行などが入っている)");
        }
        Kind::CodexCloud { id: id.into() }
    } else {
        Kind::Local
    };
    Some(Environment { name: name.into(), repo: repo.map(String::from), kind })
}

/// 文字列の項目。無ければ None(文字列でなければ、間違いに足す)
fn text<'a>(at: &str, t: &'a Table, key: &str, errs: &mut Errors) -> Option<&'a str> {
    let v = t.get(key)?;
    if v.as_str().is_none() {
        errs.add(&format!("{at}.{key}"), "文字列で書く");
    }
    v.as_str()
}

fn is_repo(s: &str) -> bool {
    let word = |w: &str| {
        !w.is_empty() && !w.starts_with('-') && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    s.split_once('/').is_some_and(|(owner, name)| word(owner) && word(name))
}

/// 環境の ID を、1つの引数のまま渡せるか。形は決めない(決めるのは OpenAI の側)
fn usable_id(s: &str) -> bool {
    !s.trim().is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control)
}

/// 人が作るもの([`crate::setup`])
pub fn setup() -> Feature {
    Feature {
        id: "codex-cloud".into(),
        name: "Codex のクラウドの作業環境".into(),
        files: vec!["environments.toml".into()],
        data: vec![],
        made: vec![made(
            "environment",
            "Codex のクラウドの環境",
            "ChatGPT の Codex の設定の「環境」",
            "ほかで使っていなければ、環境を開いて消す。",
        )],
        by_hand: Some(
            "`environments.toml` から、`kind = \"codex-cloud\"` の `[environment.…]` の節を、手で消す(ほかの作業環境も書いてあることがあるので、ファイルは消さない)。"
                .into(),
        ),
    }
}

/// 用意の手順(`docs/setup/codex-cloud.md` に書き出す)
pub const STEPS: &[Step] = &[
    Step {
        makes: &["environment"],
        how: "ChatGPT の Codex の設定で、リポジトリの環境を作る。クラウドで作るコミットの作者は、環境変数 `GIT_AUTHOR_NAME`・`GIT_AUTHOR_EMAIL`・`GIT_COMMITTER_NAME`・`GIT_COMMITTER_EMAIL` で決まる。書かないと、本名とメールアドレスが入ることがある。",
    },
    Step {
        makes: &["environments.toml"],
        how: "この Mac の `~/.config/garenne/environments.toml` に、その環境を足す。`id` は、環境の設定画面の URL の終わりにある ID(`%7E` は `~` に戻す)。リポジトリには書かない。

```toml
[environment.garenne-cloud]
kind = \"codex-cloud\"
repo = \"<持ち主>/<リポジトリ>\"
id = \"<環境の ID>\"
```",
    },
    Step { makes: &[], how: "`garenne env check` で書き間違いが無いかを見て、`garenne env list` に出ることを確かめる。" },
];

/// 設定の中身に、クラウドの環境が書いてあるか(読めない形なら None)
pub fn about(text: &str) -> Option<bool> {
    Some(parse(text).ok()?.0.iter().any(|e| e.kind != Kind::Local))
}

/// 設定に書いてある、クラウドの環境の名前とリポジトリ(ID は出さない)
pub fn made_for(text: &str) -> Vec<String> {
    let all = parse(text).map(|a| a.0).unwrap_or_default();
    let cloud = all.into_iter().filter(|e| e.kind != Kind::Local);
    cloud.map(|e| format!("{}({})", e.name, e.repo.unwrap_or_default())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本物の ID の形にしない
    const ID: &str = "env one; $(touch x) ~";

    fn cloud(id: &str) -> String {
        format!("[environment.box]\nkind = \"codex-cloud\"\nrepo = \"me/tool\"\nid = {id:?}\n")
    }

    fn command(id: &str) -> Vec<String> {
        parse(&cloud(id)).unwrap().get("box").unwrap().command(None, None, None).unwrap().unwrap()
    }

    #[test]
    fn the_codex_cloud_command_is_built_as_an_argv() {
        assert_eq!(command("dummy"), ["codex", "--cloud", "--env", "dummy"]);
        let all = parse(&cloud("dummy")).unwrap();
        let e = all.get("box").unwrap();
        assert_eq!(
            e.command(Some("gpt-x"), None, Some("-v を直して; ls")).unwrap().unwrap(),
            ["codex", "--cloud", "--env", "dummy", "-m", "gpt-x", "--", "-v を直して; ls"]
        );
        assert!(e.command(None, Some("high"), None).unwrap_err().to_string().contains("effort"));
        assert_eq!(e.agent(None).unwrap(), Agent::Codex);
        assert!(e.agent(Some(Agent::Claude)).is_err() && !e.connected());
    }

    #[test]
    fn an_environment_id_is_never_split_or_interpreted() {
        assert_eq!(command(ID), ["codex", "--cloud", "--env", ID]);
        // 別の指定に読まれるもの・1つの値でないものは、断る。値は出さない
        for bad in ["", " ", "--remote=ws://secret", "secret\nx"] {
            let e = parse(&cloud(bad)).unwrap_err().to_string();
            assert!(e.contains("environment.box.id") && !e.contains("secret"), "{e}");
        }
    }

    #[test]
    fn a_cloud_screen_opened_by_hand_is_not_ours() {
        let at = |agent, args: &[&str]| elsewhere(agent, &args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert!(at(Agent::Codex, &["--cloud"]) && at(Agent::Codex, &["resume", "--cloud", "--last"]));
        assert!(!at(Agent::Codex, &["resume"]) && !at(Agent::Codex, &["--", "--cloud"]));
        assert!(!at(Agent::Claude, &["--cloud"]));
    }

    #[test]
    fn mistakes_are_reported_together() {
        let e = parse(
            "color = 1\n[environment.here]\nkind = \"codex-cloud\"\nid = \"x\"\nrepo = \"a/b\"\n\
             [environment.a]\nkind = \"moon\"\n[environment.b]\n[environment.c]\nkind = \"local\"\nid = \"x\"\nrepo = \"tool\"\n\
             [environment.d]\nkind = \"codex-cloud\"\nid = 3\n[environment.E]\nkind = \"local\"\n",
        )
        .unwrap_err()
        .to_string();
        for at in [
            "color:",
            "environment.here:",
            "environment.a.kind:",
            "environment.b: kind",
            "environment.c.id:",
            "environment.c.repo:",
            "environment.d: repo",
            "environment.d.id:",
            "environment.E:",
        ] {
            assert!(e.lines().any(|l| l.starts_with(at)), "{at}\n{e}");
        }
        assert!(parse("[environment").unwrap_err().to_string().contains("1 行目"));
    }

    #[test]
    fn this_mac_is_always_first() {
        let names = |t: &str| parse(t).unwrap().0.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(""), [HERE]);
        assert_eq!(names(&cloud("x")), [HERE, "box"]);
        assert_eq!((about(""), about(&cloud("x")), about("[")), (Some(false), Some(true), None));
        assert_eq!(made_for(&cloud("x")), ["box(me/tool)"]);
    }
}
