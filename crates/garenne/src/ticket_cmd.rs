//! `garenne ticket` の CLI

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use garenne::cloud::Where;
use garenne::proto::{Op, Response};
use garenne::ticket::{Edit, Leads, Priority, State, Ticket, TicketAct};
use garenne::{client, visible, visible_line};
use std::path::{Path, PathBuf};

/// 人に見せるときに並べる、変えているファイルの数(全部は --json で見る)
const SHOW_FILES: usize = 30;

#[derive(Subcommand)]
pub enum TicketCmd {
    /// 完了条件を JSON 配列で書き替える。条件なしの許可は人だけが --human に書ける
    Conditions {
        id: String,
        items: Option<String>,
        #[arg(long)]
        human: Option<String>,
        #[arg(long)]
        why: String,
    },
    /// 完了条件を origin/main で確かめる
    Check { id: String },
    /// 書いて、ID を出す。人が書いたものは未着手(着手してよいもの。すぐ渡せる)、ほかは候補(人が選ぶまで渡せない)から
    /// 始まる。メインエージェントは、人が着手してよいと言ったものだけ、その言葉を --human に添えて未着手にする
    Add {
        title: String,
        /// 短い名前(12字まで。一覧やタスクリードの呼び名に使う)。書かなければ、本体が付ける
        #[arg(long, value_name = "名前")]
        short: Option<String>,
        /// 説明(渡すときにタスクリードへ届く)。`-` なら標準入力から読む
        #[arg(long)]
        body: Option<String>,
        /// 済むと、人にとって何が変わるか(1文。例:「看板のカードを引っ張って並べ替えられる」)。作業のことを人に聞くときに、
        /// 題の代わりに見せる。内輪の言葉・ID・ファイル名は使わない
        #[arg(long, value_name = "1文")]
        change: Option<String>,
        #[arg(long, value_enum, default_value = "normal")]
        priority: Priority,
        /// 先に済ませるチケット(いくつでも)
        #[arg(long, value_name = "ID", value_delimiter = ',')]
        after: Vec<String>,
        /// リポジトリの中のフォルダ(既定は今のフォルダ)
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// 着手してよいと人が言った言葉(メインエージェントが添える)。人が実際に言った言葉を写す。言われていないのに添えない
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
        /// どこでできるか。mac:この Mac が要る(画面・Xcode・人のファイルなど)、anywhere:どこでもできる(Linux で試せる。付け
        /// られるのは人とメインエージェントだけ)。anywhere で、公開のリポジトリの未着手のものは、本体が「クラウドに未依頼」にし、メインエージェントに知らせる
        #[arg(long, value_enum, default_value = "undecided", hide_default_value = true, value_name = "どこ")]
        place: Where,
    },
    /// 一覧(状態・優先度・リポジトリ・題とタスクリード・ID)
    List {
        /// 済み・取りやめも出す
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// 1つを、説明と、状態を変えた記録も含めて出す
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// 直す(指したものだけ)
    Edit {
        id: String,
        #[arg(long)]
        title: Option<String>,
        /// 短い名前(12字まで)。本体に付け直させるなら `--short ""`
        #[arg(long, value_name = "名前")]
        short: Option<String>,
        /// `-` なら標準入力から読む。消すなら `--body ""`
        #[arg(long)]
        body: Option<String>,
        /// 済むと、人にとって何が変わるか(1文)。消すなら `--change ""`
        #[arg(long, value_name = "1文")]
        change: Option<String>,
        #[arg(long, value_enum)]
        priority: Option<Priority>,
        /// 先に済ませるチケットを、これに置き換える
        #[arg(long, value_name = "ID", value_delimiter = ',', conflicts_with = "no_after")]
        after: Vec<String>,
        /// 先に済ませるチケットを無くす
        #[arg(long)]
        no_after: bool,
        /// どこでできるか(`add` と同じ)。決まっていないに戻すなら undecided
        #[arg(long, value_enum, value_name = "どこ")]
        place: Option<Where>,
    },
    /// クラウドに未依頼のチケットを、クラウドのセッションに頼む文にして出す(セッションは立てない)
    ///
    /// 頼むかどうかは本体が決め、「クラウドに未依頼」にしてメインエージェントに知らせる。メインエージェントは、この文でセッションを立て、--sent で番号と
    /// ブランチを書く(「クラウドに依頼済み」になる)。どちらのときも、公開のリポジトリか・上限・任せる範囲の表を、その場で
    /// 確かめ直す(文を渡したあとの --sent は、確かめられなくても書く)。頼まないなら --back で手元に戻す(どこでできるかを付け直すまで、また未依頼にはならない)。使えるのは人とメインエージェント
    #[command(verbatim_doc_comment)]
    Cloud {
        id: String,
        /// 立てたセッションの番号を書く
        #[arg(long, value_name = "番号", requires = "branch")]
        sent: Option<String>,
        /// そのセッションが使うブランチの名前
        #[arg(long, value_name = "名前", requires = "sent")]
        branch: Option<String>,
        /// 始めてよいと人が言った言葉(任せる範囲の表で、始める前に人に聞くことにしてあるときに、頼む文を取るときと --sent のときに
        /// 要る)
        #[arg(long, value_name = "言われたこと", conflicts_with = "back")]
        human: Option<String>,
        /// 前に渡した頼む文を、もう一度出す(前の文でセッションを立てていないと分かっているときだけ)
        #[arg(long, conflicts_with_all = ["sent", "back"])]
        again: bool,
        /// 取りやめて、手元に戻す(もう立てたセッションは止まらないので、別に止める)
        #[arg(long, conflicts_with = "sent", requires = "why")]
        back: bool,
        /// 手元に戻すわけ(1行。記録に残る)
        #[arg(long, requires = "back")]
        why: Option<String>,
    },
    /// 未着手にする:候補を選ぶ、タスクリードを外す、済み・取りやめから戻す(`done --by-pr` で済みにしたものは、その前の状態に戻る)。
    /// 人が決める
    Pick {
        id: String,
        /// 人に言われたこと(メインエージェントが代わりに頼むときに要る)。人が実際に言った言葉を写す。言われていないのに添えない
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
    },
    /// 未着手のものを候補に戻す(着手してよいと言ったのを、取り消す)。人が決める
    Unpick {
        id: String,
        /// 人に言われたこと(メインエージェントが代わりに頼むときに要る)
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
    },
    /// 渡す先を決める材料を出す:開いているタスクごとの、タスクリードの様子・抱えているチケット・変えているファイル・開いている PR と、
    /// いま渡せるチケット
    ///
    /// 渡し方の目安:同じファイルを触っているタスクリードがいれば、そのタスクリードに続けて頼む(give)。近いが、そのタスクリードの仕事が
    /// 溜まっていれば、急ぎなら新しいタスクリード(start)、急がなければ順番を待つ。どれとも重ならなければ新しいタスクリード(start)。
    #[command(verbatim_doc_comment)]
    Leads {
        #[arg(long)]
        json: bool,
    },
    /// 開いているタスクのタスクリードに、続けて頼む(知らせで届く)。タスクリードの付け替えにも使う(メインエージェントが付け替えるとき・始める前に人に聞く
    /// ことにしてあるときは、--human が要る)
    Give {
        id: String,
        /// 渡す先のタスク
        #[arg(long, value_name = "タスクの ID")]
        to: String,
        /// この渡し先を選んだ理由(1行。チケットに残る)
        #[arg(long)]
        why: String,
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
    },
    /// 待っているタスクリードが、もう1つのタスクとして自分で始める(タスクリードのセッションから)。タスクの ID を出す
    ///
    /// 同じリポジトリの未着手のものを、元のタスクのほかに1つまで。別の worktree を用意するので、元のタスクのフォルダとブランチには
    /// 触らない。余裕の見方は start と同じ。始めたら、そのタスクのコマンドは、その worktree で打つ
    Take {
        id: String,
        /// 選んだ理由(1行。チケットに残る)
        #[arg(long)]
        why: String,
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
        /// 枝分かれのもとのブランチ(既定は origin の既定のブランチ)
        #[arg(long)]
        base: Option<String>,
        /// ブランチの名前に入れる語(既定は題の英数字)
        #[arg(long)]
        name: Option<String>,
    },
    /// 新しいタスクを立てて渡す。タスクの ID を出す。この Mac と枠に余裕が無いか、作業中のタスクリードが上限(既定は 8 人)に
    /// 達していれば断る(人の言葉を --human に添えれば通す。タスクリードを変える・始める前に人に聞くことに
    /// してあるときは、その許しとしてだけ扱い、余裕が無ければ断る)。しきい値は設定の tickets.toml
    Start {
        id: String,
        /// 新しいタスクリードにする理由(1行。チケットに残る)
        #[arg(long)]
        why: String,
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
        /// 枝分かれのもとのブランチ(既定は origin の既定のブランチ)
        #[arg(long)]
        base: Option<String>,
        /// ブランチの名前に入れる語(既定は題の英数字)
        #[arg(long)]
        name: Option<String>,
        /// 既定は claude。枠が余りそうなので routine が書いたチケットなら、余っているほう
        #[arg(long, value_enum)]
        agent: Option<garenne::session::Agent>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
    },
    /// PR の無い仕事(調べもの・見本など)を、済ませたと伝える(担当するタスクリード・メインエージェント・人)。PR を出した仕事は、最後の PR が
    /// マージされたら本体が済みにするので、伝えなくてよい。片付いていない PR があれば断る。
    /// まだ渡していないもの(候補・未着手)が、ほかの仕事で片付いていたら、`--by-pr` で根拠の PR を添える(メインエージェント・タスクリード・人)
    Done {
        id: String,
        /// 片付けた PR の URL。チケットのリポジトリの、マージ済みのもの
        #[arg(long, value_name = "PR の URL")]
        by_pr: Option<String>,
        /// 何を根拠に済んだとするか(1行。セッションから頼むときは要る)
        #[arg(long, conflicts_with = "by_pr")]
        why: Option<String>,
        /// 片付いていない PR があっても済みにする(人だけ)
        #[arg(long, conflicts_with = "by_pr")]
        anyway: bool,
    },
    /// 取りやめる。人が決める(自分の書いた候補は、書いたセッションが取りやめられる)
    Cancel {
        id: String,
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
    },
}

async fn ask(sock: &Path, act: TicketAct) -> Result<Response> {
    Ok(client::request(sock, Op::Ticket { act }).await?.0)
}

fn first(res: Response) -> Result<Ticket> {
    res.tickets.and_then(|v| v.into_iter().next()).context("本体がチケットを返さなかった")
}

pub async fn run(sock: &Path, cmd: TicketCmd) -> Result<()> {
    match cmd {
        TicketCmd::Add { title, short, body, change, priority, after, cwd, human, place } => {
            let cwd = std::path::absolute(cwd.unwrap_or_else(|| ".".into()))?;
            let cwd = cwd.into_os_string().into_string().map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            let res = ask(
                sock,
                TicketAct::Add {
                    title,
                    short,
                    body: crate::description(body)?,
                    change,
                    cwd,
                    priority,
                    after,
                    said: human,
                    place,
                },
            )
            .await?;
            // 付けなければ、前の版でも「決まっていない」になる
            check_place(&res, Some(place).filter(|p| !p.undecided()));
            let t = first(res)?;
            if t.state == State::Todo && t.by.is_some() && t.said.is_none() {
                eprintln!(
                    "garenne: 本体が前の版なので、着手してよいという人の言葉を記録していない。新しい版の本体に替えると、\
                     このチケットは候補に移る"
                );
            }
            if t.state == State::Candidate {
                eprintln!(
                    "garenne: 候補として書いた(人が選ぶまで渡せない)。メインエージェントは、人が着手してよいと言ったら、その言葉を写して `garenne ticket pick {} --human \"<人の言葉>\"` を頼む",
                    t.id
                );
            }
            println!("{}", t.id);
        }
        TicketCmd::List { all, json } => {
            let list = ask(sock, TicketAct::List).await?.tickets.unwrap_or_default();
            let shown: Vec<&Ticket> = list.iter().filter(|t| all || !t.state.closed()).collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&shown)?);
                return Ok(());
            }
            let names = Names::load(sock, Some(&list)).await?;
            for t in shown {
                print_line(t, &waiting(t, &list), &names);
            }
        }
        TicketCmd::Show { id, json } => {
            let list = ask(sock, TicketAct::List).await?.tickets.unwrap_or_default();
            let t = list.iter().find(|t| t.id == id).with_context(|| format!("チケット {id} が無い"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(t)?);
            } else {
                if let Some(c) = &t.conditions {
                    println!("完了条件 {}", serde_json::to_string_pretty(c)?);
                }
                print_ticket(t, &waiting(t, &list), &Names::load(sock, Some(&list)).await?);
            }
        }
        TicketCmd::Edit { id, title, short, body, change, priority, after, no_after, place } => {
            let after = (no_after || !after.is_empty()).then_some(after);
            let edit = Edit {
                title,
                short,
                body: crate::description(body)?,
                change,
                priority,
                after,
                place,
                ..Default::default()
            };
            if edit == Edit::default() {
                bail!("直すものを指す(--title・--short・--body・--change・--priority・--after・--no-after・--place)");
            }
            check_place(&ask(sock, TicketAct::Edit { id, edit }).await?, place);
        }
        TicketCmd::Conditions { id, items, human, why } => {
            let items = serde_json::from_str(items.as_deref().unwrap_or("[]"))?;
            ask(sock, TicketAct::Conditions { id, items, human, why }).await?;
        }
        TicketCmd::Check { id } => {
            ask(sock, TicketAct::Check { id }).await?;
        }
        TicketCmd::Cloud { id, sent, branch, human, again, back, why } => {
            match (sent.zip(branch), why.filter(|_| back)) {
                (Some((session, branch)), _) => {
                    ask(sock, TicketAct::CloudSent { id, session, branch, said: human }).await?;
                }
                (None, Some(why)) => {
                    let res = ask(sock, TicketAct::CloudBack { id, why }).await?;
                    tell_running(res.let_go);
                    if let Some(h) = res.hint {
                        eprintln!("garenne: {}", visible_line(&h));
                    }
                }
                (None, None) => {
                    let text = ask(sock, TicketAct::CloudPrompt { id, said: human, again }).await?.text;
                    let text = text.context("本体が、頼む文を返さなかった")?;
                    warn_local_paths(&text);
                    print!("{}", visible(&text));
                }
            }
        }
        TicketCmd::Pick { id, human } => {
            let t = first(ask(sock, TicketAct::Pick { id, said: human, seen: None }).await?)?;
            if t.state == State::Candidate {
                eprintln!("garenne: 候補に戻した(PR を根拠に済みにする前の状態)。渡せるようにするなら、もう一度選ぶ");
            }
        }
        TicketCmd::Unpick { id, human } => {
            ask(sock, TicketAct::Unpick { id, said: human, seen: None }).await?;
        }
        TicketCmd::Leads { json } => {
            let l = ask(sock, TicketAct::Leads).await?.leads.context("本体が材料を返さなかった")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&l)?);
            } else {
                print_leads(&l, &Names::load(sock, None).await?);
            }
        }
        TicketCmd::Give { id, to, why, human } => {
            ask(sock, TicketAct::Give { id, task: to.clone(), why, said: human }).await?;
            eprintln!("garenne: {}のタスクリードに頼んだ", Names::load(sock, None).await?.task(&to));
        }
        TicketCmd::Take { id, why, human, base, name } => {
            let res = ask(sock, TicketAct::Take { id, why, said: human, base, name }).await?;
            let t = res.tasks.as_ref().and_then(|v| v.first()).context("本体がタスクを返さなかった")?;
            eprintln!(
                "garenne: 「{}」を、もう1つのタスクとして始めた。worktree は {}(ブランチ {})。どちらのタスクのことかは、\
                 コマンドを打ったフォルダで決まる。シェルは次のコマンドで元のフォルダに戻ることがあるので、このタスクのコマンドには、\
                 git も含めて、毎回 `cd <worktree> && ` を付ける。元のタスクの待ちが終わったら、元のほうを先に進める\n",
                visible_line(&t.title),
                visible(&t.worktree),
                visible(&t.branch)
            );
            if let Some(b) = &t.body {
                eprintln!("{}\n", visible(b));
            }
            println!("{}", t.id);
        }
        TicketCmd::Start { id, why, human, base, name, agent, model, effort } => {
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let (cols, rows) = garenne_pty::client::terminal_size();
            let named = Some(agent.is_some() || model.is_some());
            let agent = match agent {
                Some(a) => a,
                None => {
                    let all =
                        client::lookup(sock, Op::Ticket { act: TicketAct::List }).await?.tickets.unwrap_or_default();
                    let spare = all.into_iter().find(|t| t.id == id).and_then(|t| t.spare);
                    let agent = spare.unwrap_or(garenne::session::Agent::Claude);
                    // 窓口がいつも指す Claude のモデルの名前を、Codex に渡さないように
                    if model.is_some() && agent != garenne::session::Agent::Claude {
                        bail!(
                            "このチケットは {0} の余った枠で始めるもの。--model を指すなら、--agent {0} も付けて、{0} のモデルを書く",
                            agent.name()
                        );
                    }
                    agent
                }
            };
            let act =
                TicketAct::Start { id, why, said: human, base, name, agent, named, model, effort, env, cols, rows };
            let res = ask(sock, act).await?;
            let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
            let at = match res.stage {
                // 人には、知らせを置く先が無い
                Some(s) if client::caller_session().is_none() => {
                    format!("。{}。始まったかは `garenne ticket leads` で見る", s.text())
                }
                Some(s) => format!("。{}。始まったら知らせを置く(`garenne inbox` で読める)", s.text()),
                None => String::new(),
            };
            eprintln!(
                "garenne: 「{}」のタスクリードを立てた(ブランチ {}){at}",
                visible_line(&t.title),
                visible(&t.branch)
            );
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", visible_line(h));
            }
            println!("{}", t.id);
        }
        TicketCmd::Done { id, by_pr, why, anyway } => {
            let act = match by_pr {
                Some(pr) => TicketAct::DoneByPr { id, pr },
                None => TicketAct::Done { id, why, anyway },
            };
            ask(sock, act).await?;
        }
        TicketCmd::Cancel { id, human } => {
            let t = first(ask(sock, TicketAct::Cancel { id, said: human, seen: None }).await?)?;
            tell_running(t.cloud.and_then(|o| o.ran.sent));
        }
    }
    Ok(())
}

/// どこでできるかを `want` にと頼んだのに、そう記録したと答えていなければ、言う(前の版の本体は、読み飛ばして成功を返す)
fn check_place(res: &Response, want: Option<Where>) {
    if want.is_some() && res.placed != want {
        eprintln!("garenne: 本体が前の版なので、どこでできるかを記録していない。新しい版の本体に替えてから付け直す");
    }
}

/// 立てたセッションは、本体からは止められない
fn tell_running(session: Option<String>) {
    if let Some(s) = session {
        eprintln!("garenne: クラウドのセッション {} は止めていない。動いていれば、別に止める", visible_line(&s));
    }
}

/// 頼む文に、クラウドには無い手元のパスがあれば、そう言う
fn warn_local_paths(text: &str) {
    let paths: Vec<_> = garenne::cloud::local_paths(text).into_iter().map(visible_line).collect();
    if !paths.is_empty() {
        eprintln!(
            "garenne: 手元のパスが入っている。クラウドには無いので、要る中身を説明に書くか、手元に戻す: {}",
            paths.join("・")
        );
    }
}

/// クラウドに未依頼か、依頼済みかの一言
fn cloud_note(t: &Ticket) -> Option<String> {
    let o = t.cloud.as_ref()?;
    Some(match &o.ran.sent {
        None if o.handed_ms.is_some() => "クラウドに未依頼(頼む文は渡した)".into(),
        None => "クラウドに未依頼".into(),
        Some(s) => format!("クラウドに依頼済み:{}", visible_line(s)),
    })
}

/// 先に済ませるもののうち、残っているもの
fn waiting(t: &Ticket, all: &[Ticket]) -> Vec<String> {
    let closed = |id: &String| all.iter().any(|a| a.id == *id && a.state.closed());
    t.after.iter().filter(|a| !closed(a)).cloned().collect()
}

fn repo_name(repo: &str) -> String {
    visible_line(repo.rsplit('/').next().unwrap_or(repo))
}

/// セッションとタスクを、仕事と役で呼ぶための名簿(ID は、人が見ても区別がつかないので)
struct Names {
    tasks: Vec<garenne::task::TaskRec>,
    /// タスクの短い呼び名
    shorts: std::collections::BTreeMap<String, String>,
    desk: Option<String>,
}

impl Names {
    async fn load(sock: &Path, list: Option<&[Ticket]>) -> Result<Names> {
        let tasks = client::request(sock, Op::Tasks).await?.0.tasks.unwrap_or_default();
        let sessions = client::request(sock, Op::Sessions).await?.0.sessions.unwrap_or_default();
        let desk = |s: &garenne::proto::SessionView| s.rec.role == Some(garenne::session::Role::Desk);
        let fetched;
        let tickets = match list {
            Some(tickets) => tickets,
            None => {
                fetched = client::lookup(sock, Op::Ticket { act: TicketAct::List }).await?.tickets.unwrap_or_default();
                &fetched
            }
        };
        let shorts = garenne::ticket::task_names(tickets);
        Ok(Names { tasks, shorts, desk: sessions.into_iter().find(desk).map(|s| s.rec.id) })
    }

    fn name(&self, t: &garenne::task::TaskRec) -> String {
        visible_line(self.shorts.get(&t.id).unwrap_or(&t.title))
    }

    fn task(&self, id: &str) -> String {
        let t = self.tasks.iter().find(|t| t.id == id);
        t.map_or_else(|| "記録の無いタスク".into(), |t| format!("「{}」", self.name(t)))
    }

    /// 書いた・渡したセッション(無ければ人)
    fn who(&self, by: Option<&str>) -> String {
        let Some(id) = by else { return "人".into() };
        if id == garenne::TASK_SENDER {
            return "本体".into();
        }
        if self.desk.as_deref() == Some(id) {
            return "メインエージェント".into();
        }
        match self.tasks.iter().rev().find(|t| t.sessions.iter().any(|s| s == id)) {
            Some(t) if t.lead.as_deref() == Some(id) => format!("「{}」のタスクリード", self.name(t)),
            Some(t) => format!("「{}」の中のセッション", self.name(t)),
            None => "ほかのセッション".into(),
        }
    }
}

fn on_screen(screen: bool) -> &'static str {
    if screen { "(画面)" } else { "" }
}

fn print_line(t: &Ticket, waiting: &[String], names: &Names) {
    let mut notes = Vec::new();
    if let Some(a) = t.assignee() {
        notes.push(format!("{}のタスクリードに渡してある", names.task(&a.task)));
    }
    if !waiting.is_empty() {
        notes.push(format!("先に {}", waiting.join("・")));
    }
    if let Some(a) = t.spare {
        notes.push(format!("{} の余った枠で", a.name()));
    }
    if !t.state.closed() {
        notes.push(match t.place {
            Where::Undecided => "どこでできるかは決まっていない".into(),
            p => p.label().into(),
        });
        notes.extend(cloud_note(t));
    }
    let notes = if notes.is_empty() { String::new() } else { format!("({})", notes.join("、")) };
    println!(
        "{}\t{}\t{}\t{}{notes}\t{}",
        t.state.label(),
        t.priority.label(),
        repo_name(&t.repo),
        visible_line(&t.title),
        t.id
    );
}

fn print_ticket(t: &Ticket, waiting: &[String], names: &Names) {
    println!("{}({})", visible_line(&t.title), t.state.label());
    if let Some(s) = &t.short {
        println!("短い名前: {}{}", visible_line(s), if t.short_auto { "(本体が付けた)" } else { "" });
    }
    println!("ID: {}", t.id);
    println!("優先度: {}", t.priority.label());
    println!("リポジトリ: {}", visible_line(&t.repo));
    match &t.routine {
        Some(r) => println!("書いた: 本体(routine {})", visible_line(r)),
        None => println!("書いた: {}{}", names.who(t.by.as_deref()), on_screen(t.screen)),
    }
    if let Some(s) = &t.said {
        println!("人の言葉: {}", visible_line(s));
    }
    if let Some(a) = t.spare {
        println!("枠: {} の週の枠が余りそうなので書いた(新しいタスクリードは {} で立てる)", a.name(), a.name());
    }
    println!("どこでできるか: {}", t.place.label());
    if let Some(o) = &t.cloud {
        println!("クラウド: {}", cloud_note(t).unwrap_or_default());
        if let Some(b) = &o.branch {
            println!("  ブランチ: {}", visible_line(b));
        }
        println!("  理由: {}", visible_line(&o.ran.why));
    } else if let Some(s) = t.stay.as_ref().filter(|_| t.state == State::Todo) {
        println!("クラウド: 出さない({})", visible_line(&s.why));
    }
    if !t.after.is_empty() {
        let left =
            if waiting.is_empty() { "どれも済んだ".into() } else { format!("残り {}", waiting.join("・")) };
        println!("先に済ませるもの: {}({left})", t.after.join("・"));
    }
    if let Some(a) = t.assignee() {
        println!("渡した先: {}のタスクリード(タスク {})", names.task(&a.task), a.task);
    }
    if let Some(c) = &t.change {
        println!("人にとって変わること: {}", visible(c));
    }
    if let Some(b) = &t.body {
        println!("説明:");
        b.lines().for_each(|l| println!("  {}", visible(l)));
    }
    if !t.moves.is_empty() {
        println!("これまで:");
    }
    for m in &t.moves {
        let to = m.assignee.as_ref().map(|a| format!("({}のタスクリード)", names.task(&a.task))).unwrap_or_default();
        println!("  {}{to}\t{}{}", m.to.label(), names.who(m.by.as_deref()), on_screen(m.screen));
        if let Some(w) = &m.why {
            println!("    理由: {}", visible_line(w));
        }
        if let Some(s) = &m.said {
            println!("    人の言葉: {}", visible_line(s));
        }
    }
}

fn print_leads(l: &Leads, names: &Names) {
    println!("動いているタスクリード: {} 人(作業中のものの上限 {} 人)", l.running, l.max);
    if let Some(r) = &l.room {
        let can = if r.open() { "始めてよい".into() } else { format!("始めない:{}", visible_line(&r.why())) };
        println!("新しいタスクリード: {can}\n  {}", visible_line(&r.text()));
        let kinds = r.kinds();
        if !kinds.is_empty() && kinds.into_iter().all(garenne::room::fine_for_second) {
            println!("  待っているタスクリードが自分で始めるもう1つ(`garenne ticket take`)は、列と負荷では断らない");
        }
    }
    for t in &l.tasks {
        let state = match (t.running, t.stage, t.free) {
            (false, _, _) => "動いていない",
            (_, Some(s), _) => s.text(),
            (_, _, true) => "手が空いている",
            _ => "作業中",
        };
        // 下の「重なりそう」と同じ呼び名にする(どのリードのことか、突き合わせられるように)
        println!("\n{}のタスクリード: {state}(済んでいない知らせ {} 件)", names.task(&t.task), t.unread);
        println!("  タスク: {}(リポジトリ {}、ブランチ {})", t.task, repo_name(&t.repo), visible_line(&t.branch));
        for h in &t.tickets {
            println!("  チケット: {}(優先度 {})\t{}", visible_line(&h.title), h.priority.label(), h.id);
        }
        for p in &t.prs {
            println!("  開いている PR: {} {}", visible_line(&p.title), visible_line(&p.url));
        }
        if let Some(e) = &t.files_error {
            println!("  変えているファイル: 調べられない({})", visible_line(e));
            continue;
        }
        println!("  変えているファイル: {} 個", t.files.len());
        for f in t.files.iter().take(SHOW_FILES) {
            println!("    {}{}", visible_line(&f.path), if f.uncommitted { "(未コミット)" } else { "" });
        }
        if t.files.len() > SHOW_FILES {
            println!("    ほか {} 個(--json で全部出す)", t.files.len() - SHOW_FILES);
        }
    }
    println!("\nいま渡せるチケット: {} 件", l.ready.len());
    for t in &l.ready {
        print_line(t, &[], names);
        for o in l.overlaps.iter().filter(|o| o.ticket == t.id) {
            let files: Vec<_> = o.files.iter().map(|f| visible_line(f)).collect();
            println!("  重なりそう: {}のタスクリードが {} を変えている", names.task(&o.task), files.join("・"));
        }
    }
    if !l.cloud.is_empty() {
        println!(
            "\nクラウドに未依頼のチケット: {} 件(手元のタスクリードには渡さない。`garenne ticket cloud <ID>`)",
            l.cloud.len()
        );
        l.cloud.iter().for_each(|t| print_line(t, &[], names));
    }
}
