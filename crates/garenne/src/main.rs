use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use garenne::proto::{Kind, MAX_BODY, Op, Status};
use garenne::{client, codex, data_dir, server, socket_path, visible, visible_line};
use std::io::Read;
use tokio::io::AsyncBufReadExt;

mod routine_cmd;
mod scope_cmd;
mod ticket_cmd;

/// garenne の本体と CLI
#[derive(Parser)]
#[command(version = garenne::version())]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum SkillCmd {
    /// アプリに入っている skill を入れる(更新も同じ)。これから始める Claude Code のセッションに、ロールに合うものが渡る。人だけが使う
    Install,
    /// これから始めるセッションに渡さないようにする。人だけが使う
    Remove,
    /// skill のフォルダを、ロールごとの plugin にまとめる(ビルドが呼ぶ)
    #[command(hide = true)]
    Build { from: std::path::PathBuf, to: std::path::PathBuf },
}

#[derive(Subcommand)]
enum SetupCmd {
    /// この Mac の設定のファイルと記録を消す。--yes を付けなければ、消すものを見せるだけ
    Remove {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// 人が片付け終えたものに、印を付ける
    Done { id: String, what: String },
    /// 止めているが、のちに使うので残すと、人が決めたわけを書く。片付けるものとして出さなくなる(また使い始めたら外れる)
    Keep { id: String, why: String },
    /// 残すのをやめる
    Drop { id: String },
}

#[derive(Subcommand)]
enum Cmd {
    /// エージェントの道具を標準入出力で提供する
    Mcp,
    /// 本体を動かす(前に出たまま動く)
    Serve,
    /// セッションに通知を置く。本文は引数、無いか `-` なら標準入力から
    Notify {
        /// 宛て先のセッションの ID
        #[arg(long, required_unless_present_any = ["to_role", "up"], conflicts_with_all = ["to_role", "up"])]
        to: Option<String>,
        /// 宛て先の役(desk・lead・implement・review。main は desk と同じ)。その役を持つ、止まっていないセッションがちょうど1つのときだけ置く
        /// (タスクの中から lead に宛てると、そのタスクのタスクリード)
        #[arg(long, value_enum, conflicts_with = "up")]
        to_role: Option<garenne::session::Role>,
        /// 上に送る:タスクの中ならそのタスクのタスクリード、タスクリードなら親のタスクのタスクリード(無ければメインエージェント)、
        /// タスクの外ならメインエージェント。宛て先の ID を出す
        #[arg(long)]
        up: bool,
        #[arg(long, value_enum, default_value = "info")]
        kind: Kind,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)
        #[arg(long, value_name = "ID")]
        ticket: Option<String>,
        body: Vec<String>,
    },
    /// 自分(GARENNE_SESSION_ID)宛ての済んでいない通知を読み、読んだところまでを済んだとする
    Inbox {
        /// JSON で出す
        #[arg(long, conflicts_with = "follow")]
        json: bool,
        /// 読まずに、状態(届いた数・済んだ位置・割り込みの待ち)を変わるたびに1行の JSON で流す
        #[arg(long)]
        follow: bool,
        /// 済んだことにせずに見る(画面や人が、セッションに届いた通知を見るため。--session で宛て先を選ぶ)
        #[arg(long, conflicts_with = "follow")]
        peek: bool,
        /// 済んだことにせずに、済んでいない通知の要約(送り手・種類・件数)と、そのセッションの役を、1行の JSON で出す
        /// (Claude Code の mod が、メインエージェントの人の送信に要約を添えるのに使う)
        #[arg(long, conflicts_with_all = ["follow", "peek", "json"])]
        summary: bool,
        /// --follow・--peek・--summary で見るセッション(既定は自分)
        #[arg(long)]
        session: Option<String>,
        /// 自分宛ての通知を、通し番号がこの数の手前のものまで済んだとする(読むだけの役の Claude Code に、mod が
        /// 中身を渡したあとに使う)
        #[arg(long, hide = true, conflicts_with_all = ["follow", "peek", "summary", "json", "session"])]
        ack: Option<u64>,
        /// 自分宛ての通知のうち、この通し番号のもの(`1,3`)の中身を、mod がこれからメインエージェントに渡す(2度渡さない印)
        #[arg(long, hide = true, value_delimiter = ',', conflicts_with_all = ["follow", "peek", "summary", "json", "session", "ack"])]
        shown: Vec<u64>,
        /// --shown で渡し始めた通知を、mod がメインエージェントに渡し終えた(もう出さない)
        #[arg(long, hide = true, value_delimiter = ',', conflicts_with_all = ["follow", "peek", "summary", "json", "session", "ack", "shown"])]
        given: Vec<u64>,
        /// --peek で出す通知を、本文の合計がこのバイト数までにする(1件目はいつも出す。mod が一度に読みすぎないように)
        #[arg(long, hide = true, requires = "peek")]
        max_bytes: Option<usize>,
        /// --peek で、通し番号がこの数より前のものを出さない(mod が、もう渡したものを読み直さないように)
        #[arg(long, hide = true, requires = "peek")]
        from: Option<u64>,
    },
    /// Codex とのつなぎ
    Codex {
        #[command(subcommand)]
        cmd: CodexCmd,
    },
    /// いまの会話の ID を本体に知らせる(Claude Code の mod が、会話が始まるたびに使う。resume で同じ ID を引き直すため)
    #[command(hide = true)]
    Conversation { id: String },
    /// ターンで実際に使ったモデルを本体に知らせる(Claude Code の Stop の hook。始まったときのものは、使う前に替わりうるので送らない。標準入力の JSON の `model` を読む)
    #[command(hide = true)]
    Model,
    /// 会話が圧縮されたか、続きから始まったら、いまの役・仕事・決まりを出す(Claude Code の SessionStart の hook。標準入力の JSON を読む)
    #[command(hide = true)]
    Remind,
    /// 返事を書き終えたところで、メインエージェントの返事が、`garenne ask permit` を通さずに許しを聞いていないかを見る(Claude Code の Stop の hook。標準入力の JSON を読む)
    #[command(hide = true)]
    AskStop,
    /// 中で動いている副エージェントの全部を、標準入力の JSON で本体に知らせる(Claude Code の mod が、変わるたびに使う)
    #[command(hide = true)]
    Subagents,
    /// ターンの出来事を本体に知らせる(Claude Code の mod が使う)
    Turn {
        #[arg(value_enum)]
        event: TurnEvent,
    },
    /// エージェントのセッションを立て、ID を出す(ID と、通知を受ける仕掛けは本体が用意する)
    Start {
        /// エージェント(claude・codex)と、最初のプロンプト。`--tier` を付けたら、エージェントは書かず、プロンプトだけ
        #[arg(value_name = "AGENT] [PROMPT")]
        words: Vec<String>,
        #[arg(long, conflicts_with = "tier")]
        model: Option<String>,
        #[arg(long, conflicts_with = "tier")]
        effort: Option<String>,
        /// エージェントとモデルを、重さの段階(と `--role` の役)からプロファイルで引く
        #[arg(long, value_enum)]
        tier: Option<garenne::workflow::Tier>,
        /// 使うプロファイル(既定は profiles.toml の default)
        #[arg(long, requires = "tier")]
        profile: Option<String>,
        /// 動かす作業環境(名前は `garenne env list`)。エージェントが環境で決まるなら、エージェントは書かず、`--` のあとに頼みだけを
        /// 書いてよい
        #[arg(long = "in", value_name = "作業環境", conflicts_with = "tier")]
        environment: Option<String>,
        /// 作業フォルダ(既定は今のフォルダ)
        #[arg(long)]
        cwd: Option<std::path::PathBuf>,
        /// 立てたら、そのままつなぐ
        #[arg(long)]
        attach: bool,
        /// 付ける役(desk・lead・implement・review・none。main は desk と同じ)。無ければ、動いているメインエージェントがまだ無いときだけメインエージェントにする。
        /// review は Claude Code だけで、読むだけの道具(Read・Grep・Glob)で立てる
        #[arg(long, value_enum)]
        role: Option<RoleArg>,
    },
    /// プロファイル(重さの段階に当てるエージェントとモデル)を見る・確かめる
    Profile {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// 作業環境(セッションを動かす所。この Mac・Codex のクラウド)の一覧を見る・確かめる
    Env {
        #[command(subcommand)]
        cmd: EnvCmd,
    },
    /// エージェントの認証の種類を確かめる(立てる前に本体がするのと同じ)
    Auth {
        #[command(subcommand)]
        cmd: AuthCmd,
    },
    /// タスク:worktree の枠とブランチを用意して、その中にタスクリードのセッションを立てる
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// チケット:この Mac の中だけの、これからやる作業の書き置き。書く・見る・渡す先を決める材料を出す・渡す・済ませる
    Ticket {
        #[command(subcommand)]
        cmd: ticket_cmd::TicketCmd,
    },
    /// 任せる範囲:操作の種類ごとに、聞かずに進める・進めて知らせる・必ず人に聞く、のどれにするかの表を出す。違えたいところ
    /// だけを `$XDG_CONFIG_HOME/garenne/scope.toml` に書き、人が違いを見て決めると効く
    #[command(args_conflicts_with_subcommands = true)]
    Scope {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<scope_cmd::ScopeCmd>,
    },
    /// routine:決まった時刻に、本体がチケットを1枚書く。何も付けなければ、名前・オンか・次はいつ・前の回のチケットを出す。
    /// 中身は `$XDG_CONFIG_HOME/garenne/routines/<名前>.toml` に書く。既定はオフ
    #[command(args_conflicts_with_subcommands = true)]
    Routine {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<routine_cmd::RoutineCmd>,
    },
    /// 重い検査を、別の Mac に送って流す(相手は `places.toml` に書く。いつもは `garenne queue run` が選んで送る。これは、じかに試すとき)
    Far {
        #[command(subcommand)]
        cmd: FarCmd,
    },
    /// 重い処理(ビルド・試験・検査)の列。何も付けなければ、動いているものと待っているものを出す。流すのは
    /// `garenne queue run -- <コマンド>`
    #[command(args_conflicts_with_subcommands = true)]
    Queue {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<QueueCmd>,
    },
    /// 人がまだ読んでいない出来事を、同じ PR・チケット・質問ごとに1行にまとめて出す。出しただけでは、読んだことにならない。
    /// 印を動かせるのは人だけ
    Since {
        /// このタスクのものだけを、まとめずに出す
        #[arg(long, value_name = "タスクの ID")]
        task: Option<String>,
        /// 行ごとに、もとの出来事の全部を出す
        #[arg(long)]
        open: bool,
        /// この行を読んだとする(行の終わりに出た名前を、そのまま。いくつでも)。名前を書かなければ、いま出ているものの全部
        #[arg(long, value_name = "名前", num_args = 0.., conflicts_with_all = ["read_to", "unread_from"])]
        read: Option<Vec<String>>,
        /// この行までを、出ている順に、全部読んだとする
        #[arg(long, value_name = "名前", conflicts_with = "unread_from")]
        read_to: Option<String>,
        /// この出来事から後(起きた順)を、読んでいないことにする。出来事の名前は、--open に出る
        #[arg(long, value_name = "出来事の名前")]
        unread_from: Option<String>,
        /// 数だけを出す
        #[arg(long)]
        count: bool,
        #[arg(long)]
        json: bool,
    },
    /// 記録から、期間ごとの数字を出す(検査とビルド・ワークフローの段・チケットと PR の流れ・人の待ち)。前の同じ長さの期間と並べる
    Stats {
        /// 今までの何日分か
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// いまの作業場所の、コミットした変更を、ほかのエージェントに1回だけレビューさせて、指摘を出す。材料と頼み方は
    /// ワークフローの review の段と同じ。ワークフローは進めない。頼んだ会話は、Codex や Claude Code の履歴に残らない
    Review {
        /// 見せるエージェント(既定は codex)
        #[arg(long, value_enum)]
        agent: Option<garenne::session::Agent>,
        /// 重さ(方針がファイルごとに許す重さの中で、近いものになる)
        #[arg(long, value_enum, default_value = "standard")]
        tier: garenne::workflow::Tier,
        /// 比べる元のブランチ(PR を積んだとき、下のブランチを書く。無ければ、既定ブランチと違うものの全部)
        #[arg(long)]
        base: Option<String>,
        /// 変更の目的(チケットの題と説明など。書くと、目的とのずれも見る)。`-` なら標準入力から読む
        #[arg(long)]
        purpose: Option<String>,
        /// 待つ長さ(分)
        #[arg(long, default_value_t = 20)]
        timeout: u64,
        #[arg(long)]
        json: bool,
    },
    /// ディスク:garenne の作業が使っている量(枠・試しの置き場・Claude の一時フォルダ)と、この Mac の空き。最後に量ったものを出す
    Disk {
        /// いま量り直す(しばらくかかる)
        #[arg(long)]
        now: bool,
        #[arg(long)]
        json: bool,
    },
    /// 試しの置き場(`scripts/verify.sh new` が作る):残っているものと大きさを出す
    Trials {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<TrialsCmd>,
    },
    /// この Mac の重さ:負荷・CPU・メモリと、「どの仕事の、何が」重いか。本体が10秒ごとに残した記録から出す
    Load {
        /// 今までの何分ぶんか(跳ねたところを出す範囲)
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=20160))]
        minutes: u32,
        /// 残した行を、そのまま出す
        #[arg(long)]
        json: bool,
    },
    /// 記録の点検:記録の壊れ・残ったプロセス・使っていない枠・使っていないのに残っている設定を見つけて出す。見るだけで、
    /// 直しも消しもしない(片付け方のコマンドを添えるので、人が選んで流す)
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// 記録の形を JSON で出す。`--compare <前の版の garenne>` なら、この版が書いた記録を、前の版が読めるかを言う(記録そのものは読まない)。
    /// 終了コード:0 戻せる(見えなくなるものがあっても)、3 分からない、4 戻すと失うものがある
    Records {
        #[arg(long, value_name = "前の版の garenne")]
        compare: Option<std::path::PathBuf>,
        /// 比べる相手が、前の版でなく新しい版(その版が足したものは言わない)
        #[arg(long, requires = "compare")]
        ahead: bool,
        #[arg(long, requires = "compare")]
        json: bool,
    },
    /// 場面ごとの手順(skill)の、入っているもの・場所・渡るロールを見る。入れる・更新する・外す
    Skill {
        #[command(subcommand)]
        act: Option<SkillCmd>,
    },
    /// 人が手で作った設定(Apple の鍵・1Password のアイテム・設定のファイルなど)の様子と、片付け方
    Setup {
        #[command(subcommand)]
        act: Option<SetupCmd>,
    },
    /// 答えを待っていることを一覧する(閉じた PR・片付けると消える変更・止まったワークフロー)
    Asks {
        /// このタスクのものだけ
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 人に聞く(エージェントのセッションから)。ID を出してすぐ終わり、答えは通知で届く。人は、garenne の画面で答えるか、
    /// 口で言う(言われたセッションが `garenne answer <ID> <選ぶもの> --human "<言われたこと>"` で記録する)
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Ask {
        #[command(subcommand)]
        cmd: Option<AskCmd>,
        /// 聞くこと(1行)
        #[arg(required_unless_present = "withdraw")]
        question: Option<String>,
        /// 案と、選ぶと何が起きるか(困ることも)。1行ずつ。2〜8 個並べる。「どれでもない(文で答える)」は、いつも足す
        #[arg(long = "option", num_args = 2, value_names = ["案", "効果"])]
        options: Vec<String>,
        /// 前の版の書き方(効果が無いので、断る)
        #[arg(long = "choice", hide = true)]
        choices: Vec<String>,
        /// 決めるのに要る背景(課題・自分の意見。案ごとの効果は `--option` に)。`-` なら標準入力から読む
        #[arg(long)]
        background: Option<String>,
        /// くわしいこと(閉じて出て、開けば読める)。決めるのに、初めから要らないものを書く
        #[arg(long)]
        detail: Option<String>,
        /// 答えが出るまで止まるもの(1行。例:「2つめの PR の見た目」)。書いたもののほかは、答えを待たずに進める
        #[arg(long, value_name = "止まるもの")]
        blocks: Option<String>,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)
        #[arg(long, value_name = "ID")]
        ticket: Option<String>,
        /// 聞いたことを取り下げる(もう要らなくなった)
        #[arg(long, value_name = "ID", conflicts_with_all = ["question", "options", "choices", "background", "detail", "blocks", "ticket"])]
        withdraw: Option<String>,
    },
    /// 変更を人に見てもらう(タスクリードから)。決まった形にそろえて、人の画面に出す。答えは通知で届く
    ///
    /// 確かめたことは書かない。方針の検査が今の commit で通った記録(ワークフローの段か `garenne queue run`)と、実機チェックの
    /// 結果を、本体が埋める。欠けがあれば、足りないものを並べて断る。出したものは `garenne ask --withdraw <ID>` で取り下げる
    RequestReview {
        /// 人に決めてほしいこと(1行)
        question: String,
        /// なぜこの変更をするか
        #[arg(long, default_value = "")]
        intent: String,
        /// なぜこのやり方が妥当だと考えるか
        #[arg(long, default_value = "")]
        why: String,
        /// ほかの案と、選ばなかった理由(1つ以上。並べて書ける)
        #[arg(long, num_args = 2, value_names = ["案", "理由"])]
        instead: Vec<String>,
        /// とくに見てほしいところ(1つ以上。並べて書ける)。場所は `<根からのパス>:<行>` か `:<行>-<行>`。画像などの成果物は、
        /// 絶対パスか URL
        #[arg(long, num_args = 2, value_names = ["場所", "見てほしいこと"])]
        look: Vec<String>,
        /// 出さずに、そろっているかを確かめて中身を出す(Markdown。PR の本文に使える)
        #[arg(long)]
        print: bool,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)
        #[arg(long, value_name = "ID")]
        ticket: Option<String>,
    },
    /// 聞かれたことに答える(`garenne asks` に出る ID と、選ぶもの)
    Answer {
        /// 聞かれたことの ID(`t-xxxxxx/pr-1` など)
        ask: String,
        choice: String,
        /// 選ぶものによっては、添える文(置き換え先の PR の題など)
        text: Option<String>,
        /// 人に言われたこと。人が決めること(上限まで落ちた段)に、頼まれて代わりに答えるときに要る
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
    },
    /// 決定:タスクで決めたことを記録し、あとから引く。記録できるのは、タスクリードとメインエージェントだけ(人の決定は、
    /// garenne の画面から記録する。画面には、まだ入り口が無い)
    Decision {
        #[command(subcommand)]
        cmd: DecisionCmd,
    },
    /// ワークフロー(タスクを進める段の並び)の定義を見る・確かめる。動かすのは `garenne task flow`
    Workflow {
        #[command(subcommand)]
        cmd: WorkflowCmd,
    },
    /// 方針(リポジトリとファイルで決まる、テストの進め方・レビューの観点・検査など)を引く・確かめる
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
    /// 本体が立てたセッションの一覧
    Sessions {
        /// JSON で出す
        #[arg(long)]
        json: bool,
    },
    /// セッションに役を付ける(人とメインエージェントが使う。メインエージェントは1つだけで、付けるとほかのセッションから移る。メインエージェントは、ほかの
    /// セッションのタスクリード・実装を付け外しできる。メインエージェントの役を動かすのは人だけ)
    Role {
        id: String,
        /// desk(メインエージェント。main でも同じ)・lead(タスクリード)・implement(実装)・review(レビュー)・none(外す)
        #[arg(value_enum)]
        role: RoleArg,
        /// レビューの役を付ける・外すときに、エージェントを止めて同じ会話で立て直してよい(読むだけの道具の縛りを
        /// 付ける・外すので。シェルのペインで立てた Claude Code だけ。人だけが頼める)
        #[arg(long)]
        relaunch: bool,
    },
    /// 本体が立てたセッションを止める(止まっているものは、持ち手の一覧から外す)
    Stop { id: String },
    /// 動いているセッションを止め、同じ会話・同じロールのまま起動し直す(更新した skill を渡すときなど)。手が空いているときだけ。
    /// 人だけができる。Claude Code だけ
    Relaunch { id: String },
    /// 終わったセッションを、同じ ID・同じ会話・同じロールのまま、続きから始める(Mac の再起動で終わったものなど)。動いているものには
    /// 何もしない。人とメインエージェントができる。Claude Code だけ
    Resume { id: String },
    /// 画面用の口のソケットの場所を出す(画面が使う。本体が動いていなければ立てる)
    ScreenSocket,
    /// 本体が立てたセッションにつなぐ
    Attach { id: String },
    /// エージェントの状態を、PTY の持ち手に送る(hook が使う。garenne のセッションの外では何もしない)
    /// (hook の失敗でエージェントを止めないよう、引数が違っても書かずに 0 で終わる)
    Status {
        /// idle・working・done・blocked・error・clear
        state: String,
        /// blocked の種類(permission・question・auth)。blocked では要る
        #[arg(long)]
        kind: Option<String>,
        /// 短い説明(1行に詰め、長ければ切る)。- で始まってもよい
        #[arg(long, allow_hyphen_values = true)]
        msg: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        title: Option<String>,
    },
    /// シェルのペインを立てる前に、claude・codex のラッパーを用意し、シェルに渡す環境を1行の JSON で出す(画面が使う)
    #[command(hide = true)]
    ShellSetup {
        /// この garenne を今のものにする(本体を立てるときにこれを使う)。包んだ画面が付ける
        #[arg(long)]
        current: bool,
    },
    /// 動いている本体が、画面が決めた今の garenne と違う garenne で動いていれば、止めて今の garenne で立て直す
    /// (包んだ画面が、立ち上げたときに呼ぶ)
    #[command(hide = true)]
    RestartStaleCore {
        /// 口の版が、この garenne より新しい本体も止める(アプリを前の版に戻すとき)
        #[arg(long)]
        newer_too: bool,
    },
    /// PTY の持ち手として動く(試験で、garenne-pty の代わりに使う)
    #[command(hide = true)]
    PtyServe,
    /// ワークフローの段のコマンドを、見張りながら流す(本体が使う)
    #[command(hide = true)]
    StepRun {
        /// 出力を書くファイル
        #[arg(long)]
        output: std::path::PathBuf,
        /// 標準入力に渡すファイル(無ければ空)
        #[arg(long)]
        input: Option<std::path::PathBuf>,
        /// 標準出力だけを分けて書くファイル(無ければ、標準エラーと一緒に output に書く)
        #[arg(long)]
        answer: Option<std::path::PathBuf>,
        /// answer を、1行ごとの JSON として縮めて書く
        #[arg(long)]
        shrink: bool,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
}

/// 長い文を受ける引数。`-` なら標準入力から読む(流し込まれていないか、空なら断る)。`what` は、断るときの呼び名、
/// `max` は受け手の上限(バイト)
pub(crate) fn text_of(given: Option<String>, what: &str, max: usize) -> Result<Option<String>> {
    if given.as_deref() != Some("-") {
        return Ok(given);
    }
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        bail!("{what}が無い(標準入力に流し込むか、引数で渡す)");
    }
    let mut raw = Vec::new();
    std::io::stdin().take(max as u64 + 1).read_to_end(&mut raw).with_context(|| format!("{what}を読めない"))?;
    if raw.len() > max {
        bail!("{what}が長すぎる({max} バイトまで)。長いものはファイルに書き、その場所を書く");
    }
    let text = String::from_utf8(raw).with_context(|| format!("{what}が UTF-8 でない"))?;
    if text.trim().is_empty() {
        bail!("{what}が空(標準入力から読んだ)");
    }
    Ok(Some(text))
}

/// チケットとタスクの説明。リードを立てるときの引数の1つになるので、NUL も断る
pub(crate) fn description(given: Option<String>) -> Result<Option<String>> {
    let text = text_of(given, "説明", garenne::ticket::MAX_BODY)?;
    garenne::ticket::check_description(text.as_deref())?;
    Ok(text)
}

#[derive(Subcommand)]
enum FarCmd {
    /// 相手につながるかを確かめ、相手の事実(OS・道具の版)を出す
    Check {
        /// 実行先の名前
        at: String,
    },
    /// いまの作業フォルダの中身を送って流す。出力と終わり方は、手元で流したときと同じ。流せないか、結果が分からなければ 125
    Run {
        /// 実行先の名前
        at: String,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// 受ける側の口(SSH の鍵に、これだけを許す形で書く)
    #[command(hide = true)]
    Serve {
        #[arg(long)]
        root: Option<std::path::PathBuf>,
    },
    /// 受ける側で、1つの頼みを流す
    #[command(hide = true)]
    Work {
        #[arg(long)]
        root: std::path::PathBuf,
        job: String,
    },
}

#[derive(Subcommand)]
enum QueueCmd {
    /// 順番を待ってからコマンドを流す。出力・終了コード・Ctrl-C は、そのまま流したときと同じ。待つときだけ、標準エラーに
    /// そう出す。本体を使えなければ、一言出して、並ばずに流す
    Run {
        /// heavy(ビルド、試験や検査の全部。1つずつ)か light(試験を1つ2つ、など。並べて流す)
        #[arg(long, value_enum, default_value = "heavy")]
        weight: garenne::queue::Weight,
        /// merge(マージ待ちの検査)・normal・trial(試しの確認)の順に流す。長く待ったものは、追い越されなくなる
        #[arg(long, value_enum, default_value = "normal")]
        priority: garenne::queue::Priority,
        /// ほかの重いものが、いつも短いものも含めて、どれも動いていないときだけ流す(長さを測るときに付ける)
        #[arg(long)]
        alone: bool,
        /// 流す実行先(`places.toml` の名前。この機械は here)。付けなければ、要ることを満たす先から選ぶ
        #[arg(long, value_name = "実行先")]
        at: Option<String>,
        #[arg(last = true, required = true)]
        argv: Vec<std::ffi::OsString>,
    },
}

#[derive(Subcommand)]
enum AuthCmd {
    /// サブスクリプションで動くかを確かめる。そうでなければ、理由と次にすることを出して失敗で終わる
    Check {
        #[arg(value_enum)]
        agent: garenne::session::Agent,
        /// 作業フォルダ(既定は今のフォルダ。プロジェクトの設定も見る)
        #[arg(long)]
        cwd: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
enum AskCmd {
    /// 人に許しを聞く。項目は決まっていて、欠けていれば送らない。出た文を、そのまま返事に貼る
    ///
    /// PR の題・head・検査・変えたファイルは、本体が GitHub から取って書く。PR への許しは、聞いたときの中身だけのもので、動いたら
    /// 本体が取り下げる。答えは「いいよ」「だめ」「文で答える」の3つ。
    Permit {
        #[command(flatten)]
        draft: PermitArgs,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)
        #[arg(long, value_name = "ID")]
        ticket: Option<String>,
        /// 答えを待っている許しの質問を、いまの検査の結果で出し直す(ID を書かなければ、自分の聞いたもの全部)
        #[arg(long, value_name = "ID", num_args = 0..=1, exclusive = true)]
        show: Option<Option<String>>,
    },
}

/// 欠けは本体が見る(足りない項目を、一度に全部言うため)
#[derive(clap::Args)]
struct PermitArgs {
    /// 対象:PR の URL・チケットの ID・文(コマンドやファイルなど)
    #[arg(long, value_name = "対象", default_value = "", hide_default_value = true)]
    target: String,
    /// 聞くこと(「古いブランチを消していいですか?」のように、「…していいですか?」で終わる1文)
    #[arg(long = "question", value_name = "聞くこと", default_value = "", hide_default_value = true)]
    what: String,
    /// 聞く理由:任せる範囲の表の「必ず人に聞く」の決まりの名前(`garenne scope`。2つ以上なら並べる)
    #[arg(long = "reason", value_name = "決まり")]
    reasons: Vec<String>,
    /// 「いいよ」のあとに、聞いた側がすること(1行)
    #[arg(long = "if-yes", value_name = "効果", default_value = "", hide_default_value = true)]
    yes: String,
    /// 「だめ」の効果:読む人に起きること(1行)
    #[arg(long = "if-no", value_name = "効果", default_value = "", hide_default_value = true)]
    no: String,
    /// 答えが無いまま:`wait`(待ち続ける)か、取り下げる時刻(18:00 か "2027-01-02 09:00")。「いいよ」とみなすことはできない
    #[arg(long, value_name = "wait か時刻", default_value = "", hide_default_value = true)]
    silence: String,
    /// 「いいよ」の効果:読む人に起きること(1行)
    #[arg(long, value_name = "変わること", default_value = "", hide_default_value = true)]
    change: String,
    /// 「いいよ」のとき困ること(1行。無ければ「無い」と書く)
    #[arg(long, value_name = "困ること", default_value = "", hide_default_value = true)]
    harm: String,
    /// 課題:いま、読む人が困っていること(1行)
    #[arg(long = "problem", value_name = "課題", default_value = "", hide_default_value = true)]
    trouble: String,
}

impl From<PermitArgs> for garenne::permission::Draft {
    fn from(a: PermitArgs) -> Self {
        let PermitArgs { target, what, reasons, yes, no, silence, change, harm, trouble } = a;
        Self { target, what, reasons, yes, no, silence, change, harm, trouble }
    }
}

#[derive(Subcommand)]
enum CodexCmd {
    /// Codex を立てるときに渡す引数を、1行に1つずつ出す(SessionStart の hook と、その信頼の印の -c)
    Args,
    /// Codex の SessionStart の hook(標準入力の JSON から、Codex のスレッドを本体に届け出る)
    SessionStart,
    /// Codex の、エージェントの状態を送る hook(何も出力せず、いつも 0 で終わる)
    Hook {
        #[arg(value_enum)]
        event: CodexHookEvent,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum CodexHookEvent {
    /// 人のプロンプトでターンが始まる:working
    UserPromptSubmit,
    /// 承認を問う:blocked permission
    PermissionRequest,
    /// 道具が動き終わった(承認されて動いた):working
    PostToolUse,
    /// ターンが終わった:idle
    Stop,
    /// 人が割り込んでターンを止めた:idle
    Interrupt,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum RoleArg {
    #[value(alias = "main")]
    Desk,
    Lead,
    Implement,
    Review,
    /// 役を外す
    None,
}

#[derive(clap::Subcommand)]
enum TaskCmd {
    /// タスクを立てる。今のフォルダ(--cwd)のリポジトリに、`~/garenne/<リポジトリ>/slot-<N>` の worktree を用意して
    /// ブランチ `<持ち主>/<語>-<ID>` を切り、その中にタスクリードのセッションを立てる。空いた枠は、無視しているファイル
    /// (依存やビルドの結果)を残したまま使い回す。タスクの ID を出す
    New {
        /// 題
        title: String,
        /// 説明(タスクリードに題と一緒に渡す)。`-` なら標準入力から読む
        #[arg(long)]
        body: Option<String>,
        /// 枝分かれのもとのブランチ(既定は origin の既定のブランチ)
        #[arg(long)]
        base: Option<String>,
        /// ブランチの名前に入れる語(既定は題の英数字)
        #[arg(long)]
        name: Option<String>,
        /// タスクリードのエージェント(既定は claude)
        #[arg(long, value_enum)]
        agent: Option<garenne::session::Agent>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        /// リポジトリの中のフォルダ(既定は今のフォルダ)
        #[arg(long)]
        cwd: Option<std::path::PathBuf>,
        /// 人に言われたこと。タスクリードとメインエージェントから頼むとき、この Mac に余裕が無ければ断るので、それでも始めてよいと言われたら添える
        #[arg(long, value_name = "言われたこと")]
        human: Option<String>,
        /// 立てたら、タスクリードにそのままつなぐ
        #[arg(long)]
        attach: bool,
    },
    /// タスクの一覧
    List {
        /// JSON で出す
        #[arg(long)]
        json: bool,
    },
    /// タスクの記録を出す
    Show {
        id: String,
        /// JSON で出す
        #[arg(long)]
        json: bool,
    },
    /// 出す予定の PR を扱う
    Pr {
        #[command(subcommand)]
        cmd: PrCmd,
    },
    /// ワークフロー(段の並び)で、タスクを進める。今動かせるのは、agent の段と、run の script の段だけ
    Flow {
        #[command(subcommand)]
        cmd: FlowCmd,
    },
    /// 人に聞く前に待つこと。残っているあいだ、本体がこのタスクについて聞くこと(マージの前など)を、人に出さない
    Hold {
        #[command(subcommand)]
        cmd: HoldCmd,
    },
    /// 結び付いた PR の状態を GitHub に聞き直す
    Refresh {
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        id: Option<String>,
    },
    /// PR を出さないタスク(調べものなど)を、完了と決める。片付けは `garenne task clean`
    Done {
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        id: Option<String>,
    },
    /// タスクリードに任されて人に出ていない質問を、見立てを添えて人に上げる。止まったワークフロー(直しても片付かないもの
    /// だけ)と、枠に残った変更を捨ててよいか(中身を見て、捨ててよさそうなときだけ)
    Raise {
        /// 聞いていることの ID(`garenne asks` に出る。`<タスクの ID>/flow-<回>` か `<タスクの ID>/left-<回>`)
        ask: String,
        /// 何が足りないか・何が消えるかと、自分の見立て(画像は、絶対パスを書くとその場に並ぶ)
        note: String,
    },
    /// 本体が人に聞くことの、題と短い説明を書く(人の画面では、いちばん上に出る)。そのチケットを覚えていない人が、いきなり
    /// 読んで分かるように書く。通ったもの・確かめられなかったものの一覧と、選択肢の意味は、本体が下に出す
    Word {
        /// 聞いていることの ID(`garenne asks` に出る)
        ask: String,
        /// 題。何を決めてほしいか(1行。例:「看板のカードの並べ替えを、見た目を確かめないまま仕上げてよいですか?」)
        question: String,
        /// 短い説明。人にとって何が変わるのか、何が大丈夫で、何がまだか
        body: String,
    },
    /// 枠に残ったマージされていない変更を、残すと答える(様子が変わるまで、聞き直さず、片付けもしない)
    Keep {
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        id: Option<String>,
    },
    /// 片付ける:出す予定の PR がどれもマージ済み・置き換えた・取りやめのどれかなら(PR を出さないタスクは完了と
    /// 決めてあれば)、タスクのセッションを止め、ブランチを消して、worktree を枠として空ける(無視しているファイルは
    /// 残す)。マージされていない変更が残っていれば、捨ててよいと人が答えるまで片付けない
    Clean {
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        id: Option<String>,
    },
}

#[derive(Subcommand)]
enum FlowCmd {
    /// ワークフローを始める(名前は `garenne workflow list` で見る)
    Start {
        workflow: String,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)
        #[arg(long, value_name = "ID")]
        ticket: Option<String>,
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        #[arg(long)]
        task: Option<String>,
    },
    /// エージェントの段が終わった。変更はコミットしておく
    Done {
        /// 動かした番号(段の番の通知と、`garenne task show` に出る)
        n: u32,
        #[arg(long)]
        task: Option<String>,
    },
    /// レビューの指摘を、採用するか却下するか決める。採用した重い指摘があれば直しに戻り、無ければ次の段に進む
    Judge {
        /// レビューの番号(判定を頼む通知と、`garenne task show` に出る)
        n: u32,
        /// 採用する指摘の番号(`1,3` か、わけを添えて `1:わけ`)
        #[arg(long)]
        accept: Vec<String>,
        /// 却下する指摘の番号と理由(`2:理由`)
        #[arg(long)]
        reject: Vec<String>,
        #[arg(long)]
        task: Option<String>,
    },
    /// 止まって聞いているワークフローを、今の段からやり直す(落ちた回数は残す)
    Retry {
        #[arg(long)]
        task: Option<String>,
    },
    /// ワークフローをやめる(流しているコマンドは止める)
    Stop {
        #[arg(long)]
        task: Option<String>,
    },
    /// 動かした段の出力を出す(番号は `garenne task show` で見る)
    Log {
        n: u32,
        #[arg(long)]
        task: Option<String>,
    },
    /// 動かして確かめる段の証拠(画像・動画・記録)を、フォルダに書き出す
    Evidence {
        /// 動かした番号
        n: u32,
        /// 書き出す先(まだ無いフォルダ)
        #[arg(long)]
        to: std::path::PathBuf,
        #[arg(long)]
        task: Option<String>,
    },
}

#[derive(Subcommand)]
enum DecisionCmd {
    /// 決めたことを記録する。決定の ID を出す
    Add {
        /// 決めたことの要約
        title: String,
        /// 理由や、比べたほかの案など。`-` なら標準入力から読む
        #[arg(long)]
        body: Option<String>,
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        #[arg(long)]
        task: Option<String>,
        /// 任せる範囲の表のどれに当たるか(聞かずに決めたことに付ける。名前は `garenne scope` で見る)
        #[arg(long, value_enum, value_name = "表の名前")]
        scope: Option<garenne::scope::Kind>,
    },
    /// 決定を引く(決めた順)
    List {
        /// プロジェクト(リポジトリのフォルダの名前)で絞る
        #[arg(long)]
        project: Option<String>,
        /// タスクで絞る
        #[arg(long)]
        task: Option<String>,
        /// 要約と本文に含まれる語で絞る(大文字と小文字を区別しない)
        #[arg(long)]
        grep: Option<String>,
        /// JSON で出す
        #[arg(long)]
        json: bool,
    },
    /// 決定を1つ出す
    Show {
        id: String,
        /// JSON で出す
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HoldCmd {
    /// 待つことを付ける。まだ来ていない段の質問にも効く
    Add {
        /// 何を待つか(「スクショの確認」のように書く。画面に「〜を待っている」と出る)
        why: String,
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        #[arg(long)]
        task: Option<String>,
    },
    /// 済んだ。ほかに待つことが無ければ、そのとき質問が人に出る
    Done {
        /// 待つことの番号(`garenne task show` で見る)
        n: u32,
        /// 確かめた結果。マージの質問に添える(画像は、絶対パスを書くとその場に並ぶ)。`-` なら標準入力から読む
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        task: Option<String>,
    },
}

/// チケットの PR が、このあとも続くか
#[derive(clap::Args, Clone, Copy)]
struct MoreArgs {
    /// チケットの、最後の PR(マージされたら、本体がチケットを済みにする)
    #[arg(long)]
    last: bool,
    /// このあとも、チケットの PR が続く(マージされても、チケットはタスクリードありのまま)
    #[arg(long, conflicts_with = "last")]
    more: bool,
}

impl MoreArgs {
    fn said(self) -> Option<bool> {
        (self.last || self.more).then_some(self.more)
    }
}

#[derive(Subcommand)]
enum PrCmd {
    /// 出す予定の PR を足す。番号を出す
    Plan {
        /// PR の題(予定の名前)
        title: String,
        /// PR の本文のファイル(ワークフローの、PR を出す段が使う)
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
        /// 上に積んだ、下の PR の予定の番号。下がマージされたら、本体が、この PR のブランチへの取り込みを GitHub に頼む
        #[arg(long, value_name = "番号")]
        on: Option<u32>,
        /// どのチケットのものか(担当しているチケットが1枚なら、書かなくてよい)。1本で何枚か片付けるなら、何度か書く
        #[arg(long, value_name = "ID")]
        ticket: Vec<String>,
        #[command(flatten)]
        more: MoreArgs,
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        #[arg(long)]
        task: Option<String>,
    },
    /// このあともチケットの PR が続くかを、言い直す
    Mark {
        /// 出す予定の PR の番号
        n: u32,
        #[command(flatten)]
        more: MoreArgs,
        #[arg(long)]
        task: Option<String>,
    },
    /// まだ作っていない PR の、本文(と題)を書く。ワークフローの、PR を出す段が使う
    Write {
        /// 出す予定の PR の番号
        n: u32,
        #[arg(long)]
        body_file: std::path::PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        task: Option<String>,
    },
    /// 出す予定の PR に、作った GitHub の PR(番号か URL)を結び付ける
    Link {
        /// 出す予定の PR の番号
        n: u32,
        /// GitHub の PR の番号か URL
        pr: String,
        #[command(flatten)]
        more: MoreArgs,
        #[arg(long)]
        task: Option<String>,
    },
    /// PR を積んだ先を付け直すか、外す。取りやめた PR の上に積んだものは、その変更が残っていないのを確かめてから外す
    Stack {
        /// 予定の番号
        n: u32,
        /// 下の PR の予定の番号
        #[arg(long, value_name = "番号", required_unless_present = "none", conflicts_with = "none")]
        on: Option<u32>,
        /// 積んだことを外す
        #[arg(long)]
        none: bool,
        /// タスクの ID(既定は、いまいるフォルダのタスク)
        #[arg(long)]
        task: Option<String>,
    },
    /// まだ作っていない PR の予定を取りやめる
    Drop {
        n: u32,
        #[arg(long)]
        task: Option<String>,
    },
    /// マージされずに閉じた PR に答える:別の PR で置き換えるか、取りやめるか
    Answer {
        n: u32,
        /// 置き換える(この題の PR を、出す予定に足す)
        #[arg(long, conflicts_with = "cancel", required_unless_present = "cancel")]
        replace_with: Option<String>,
        /// 取りやめる
        #[arg(long)]
        cancel: bool,
        #[arg(long)]
        task: Option<String>,
    },
}

/// タスクの ID:指したもの、無ければ、このセッションがいまいるフォルダでしている仕事のもの。セッションの外か、前の版の
/// 本体なら GARENNE_TASK_ID
async fn task_id(sock: &std::path::Path, id: Option<String>) -> Result<String> {
    task_id_for(sock, id, None, false).await
}

/// 同じく、あとから戻しにくい頼み(PR を結び付ける・ワークフローを進める・終わりにするなど)のとき。タスクを2つ持つあいだは、
/// フォルダだけでは決めない
async fn task_id_sure(sock: &std::path::Path, id: Option<String>) -> Result<String> {
    task_id_for(sock, id, None, true).await
}

/// 同じく、チケット `ticket` を指しているとき
async fn task_id_for(sock: &std::path::Path, id: Option<String>, ticket: Option<String>, sure: bool) -> Result<String> {
    if let Some(id) = id {
        return Ok(id);
    }
    // 環境の ID は、セッションを立てたときのもの。もう1つのタスクも持つことがあるので、本体に、いまいるフォルダで聞く
    if client::caller_session().is_some() {
        let named = ticket.is_some();
        match client::request(sock, Op::Here { ticket }).await {
            Ok((res, _)) => {
                // 本体は、タスクを2つ持つときだけ一言を返す。シェルが元のフォルダに戻っていることがあるので、ID も求める
                // (ID を指せば、フォルダと食い違うときに本体が断る)
                if let (true, false, Some(h)) = (sure, named, &res.hint) {
                    bail!(
                        "タスクを2つ持っているあいだは、この頼みはタスクの ID を指す(いまいるフォルダからだと、{}ことになる)",
                        visible(&h.replace("のこととして扱った", "のこととして扱う"))
                    );
                }
                print_link(&res, None);
                if let Some(t) = res.tasks.and_then(|v| v.into_iter().next()) {
                    return Ok(t.id);
                }
            }
            // 前の版の本体は、この頼みを知らない
            Err(e) if format!("{e:#}").starts_with("頼みが読めない") => {}
            Err(e) => return Err(e),
        }
    }
    let env = std::env::var(garenne::task::TASK_ENV).ok().filter(|s| !s.is_empty());
    env.with_context(|| format!("タスクの ID を指す(タスクの中のセッションなら {} から取る)", garenne::task::TASK_ENV))
}

fn role_of(r: RoleArg) -> Option<garenne::session::Role> {
    use garenne::session::Role;
    match r {
        RoleArg::Desk => Some(Role::Desk),
        RoleArg::Lead => Some(Role::Lead),
        RoleArg::Implement => Some(Role::Implement),
        RoleArg::Review => Some(Role::Review),
        RoleArg::None => None,
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum TurnEvent {
    /// 人がターンを割り込みで止めた(人の次の1行までリマインドを待たせる)
    Interrupted,
    /// 人が1行送った(割り込みの待ちを解く)
    HumanLine,
    /// 最初の頼みを受け取った
    Begun,
}

fn main() {
    // ラッパーは clap を通さない(エージェントへの引数を、そのまま渡すため)。自分で非同期の仕掛けを立てるので、
    // ほかのコマンドの仕掛けの外で動かす
    // UTF-8 でない引数(ファイルの名前など)でも落ちないよう、OsString のまま渡す
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if argv.get(1).is_some_and(|a| a == "wrap") {
        let Some(agent) = argv.get(2).and_then(|a| a.to_str()) else {
            eprintln!("garenne: garenne wrap <claude|codex> <引数…>");
            std::process::exit(2);
        };
        garenne::wrap::run(agent, &argv[3..], &socket_path(), &data_dir());
    }
    // 窓を出させない包みも、本物への引数をそのまま渡す
    if argv.get(1).is_some_and(|a| a == "window-gate") {
        let tool = argv.get(2).map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
        garenne::windows::gate(&tool, argv.get(3..).unwrap_or_default(), &data_dir());
    }
    // 鍵を持つ子。`op run` の中でだけ流れる
    if argv.get(1).is_some_and(|a| a == "push-send") {
        return garenne::push::send_main();
    }
    // 人が、通知の鍵の置き方を確かめる(何も送らない)
    if argv.get(1).is_some_and(|a| a == "push-check") {
        match garenne::push::check(&data_dir()) {
            Ok(said) => println!("{said}"),
            Err(e) => {
                eprintln!("garenne: {}", visible(&format!("{e:#}")));
                std::process::exit(1);
            }
        }
        return;
    }
    if argv.get(1).is_some_and(|a| a == "git-gate") {
        garenne::git_gate::gate(argv.get(2..).unwrap_or_default(), &data_dir());
    }
    if argv.get(1).is_some_and(|a| a == "codex-gate") {
        garenne::codex_gate::run(argv.get(2..).unwrap_or_default(), &data_dir());
    }
    // 本体と持ち手は、出力の先が閉じても動き続ける
    if argv.get(1).is_none_or(|a| a != "serve" && a != "pty-serve") {
        garenne_pty::quit_when_stdout_closes();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("非同期の仕掛けを立てられない");
    if let Err(e) = rt.block_on(run()) {
        // 書いた値や外の道具の文が入ることがあるので、端末の制御文字は見える形にする
        eprintln!("garenne: {}", visible(&format!("{e:#}")));
        std::process::exit(1);
    }
}

#[derive(Subcommand)]
enum WorkflowCmd {
    /// 使える定義の一覧(名前・出どころ・説明)。壊れているものは、その印を付ける
    List,
    /// 定義の段を、書いていない項目の既定も入れて出す
    Show { name: String },
    /// 定義を確かめる。ファイルを指さなければ、使えるもの全部。間違いがあれば 1 で終わる
    Check { files: Vec<std::path::PathBuf> },
}

fn workflow(cmd: &WorkflowCmd) -> Result<()> {
    use garenne::workflow::{list, load, read_file, user_dir};
    let dir = user_dir();
    let dir = dir.as_deref();
    match cmd {
        WorkflowCmd::List => {
            for (name, src) in list(dir)? {
                let what = load(dir, &name)
                    .map_or_else(|_| "壊れている(garenne workflow check で見る)".into(), |w| w.1.description);
                println!("{}\t{}\t{}", visible_line(&name), visible_line(&src.to_string()), visible_line(&what));
            }
        }
        WorkflowCmd::Show { name } => {
            let (src, wf) = load(dir, name)?;
            println!("{}({}): {}", visible_line(name), visible_line(&src.to_string()), visible_line(&wf.description));
            for (i, s) in wf.steps.iter().enumerate() {
                println!("{}. {}: {}", i + 1, visible_line(&s.id), visible_line(&s.kind.to_string()));
            }
        }
        WorkflowCmd::Check { files } => {
            let results: Vec<(String, Result<()>)> = if files.is_empty() {
                list(dir)?.into_iter().map(|(n, src)| (format!("{n}({src})"), load(dir, &n).map(drop))).collect()
            } else {
                files.iter().map(|f| (f.display().to_string(), read_file(f).map(drop))).collect()
            };
            let bad = results.iter().filter(|(_, r)| r.is_err()).count();
            if bad > 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            for (what, r) in results {
                let what = visible_line(&what);
                match r {
                    Ok(()) => println!("ok\t{what}"),
                    Err(e) => {
                        println!("だめ\t{what}");
                        for l in e.root_cause().to_string().lines() {
                            println!("  {}", visible(l));
                        }
                    }
                }
            }
            if bad > 0 {
                bail!("使えない定義が {bad} 個ある");
            }
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// 段階ごとに、当たるエージェントとモデルを出す
    Show {
        /// 見るプロファイル(既定は profiles.toml の default)
        #[arg(long)]
        profile: Option<String>,
        /// この役で引いたときのもの(役ごとの上書きを当てる)
        #[arg(long, value_enum)]
        role: Option<garenne::session::Role>,
    },
    /// プロファイルのファイルを確かめる。指さなければ、自分の profiles.toml。間違いがあれば 1 で終わる
    Check { file: Option<std::path::PathBuf> },
}

#[derive(Subcommand)]
enum EnvCmd {
    /// 名前・種類・リポジトリを、1行に1つずつ出す(本体が読む設定から)。始めるのは `garenne start --in <名前>`
    List,
    /// 設定のファイルを確かめる。指さなければ、自分の environments.toml。間違いがあれば 1 で終わる
    Check { file: Option<std::path::PathBuf> },
}

fn check_environments(file: Option<&std::path::Path>) -> Result<()> {
    use garenne::environment::{read_file, user_file};
    let p = file.map(Into::into).or_else(user_file).context("設定のフォルダが分からない(HOME が無い)")?;
    let at = visible_line(&p.display().to_string());
    match read_file(&p)? {
        Some(all) => {
            let names: Vec<_> = all.all().iter().map(|e| e.name.as_str()).collect();
            println!("ok\t{at}({})", names.join("・"));
        }
        // 指さなかったものは、無くてもよい
        None if file.is_none() => println!("無い\t{at}"),
        None => bail!("ファイルが無い: {}", p.display()),
    }
    Ok(())
}

fn profile(cmd: &ProfileCmd) -> Result<()> {
    use clap::ValueEnum;
    use garenne::profile::{load, read_file, user_file};
    use garenne::session::Role;
    use garenne::workflow::Tier;
    match cmd {
        ProfileCmd::Show { profile, role } => {
            let all = load()?.with_context(no_profiles)?;
            let (name, p) = all.pick(profile.as_deref())?;
            println!("プロファイル {name}{}", if name == all.default { "(既定)" } else { "" });
            // 系列の名前を garenne が解決するもの(Codex)には、いま始めるとどれになるかを添える
            let now = |a: &garenne::profile::Assignment| match garenne::models::resolve(
                a.agent,
                &a.model,
                &garenne::models::own_env,
            ) {
                Ok(Some(id)) => format!("{a}[いまは {}]", visible_line(&id)),
                Ok(None) => a.to_string(),
                Err(e) => format!("{a}[いまは始められない: {}]", visible_line(&format!("{e:#}"))),
            };
            let line = |t: Tier, r: Option<Role>| {
                // 先頭でなく、`start --role` で立つものを頭に出す(レビューの役は、候補の中の Claude Code)
                let first = p.to_start(r, t);
                let others: Vec<_> = p.candidates(r, t).iter().filter(|a| *a != first).map(now).collect();
                let others = if others.is_empty() {
                    String::new()
                } else {
                    format!("、ほかの候補 {}", others.join("・"))
                };
                println!("{}\t{}{others}", t.name(), now(first));
            };
            for &t in Tier::value_variants() {
                line(t, *role);
            }
            // 役を指さなければ、上書きも出す
            for &r in Role::value_variants().iter().filter(|_| role.is_none()) {
                for &t in Tier::value_variants().iter().filter(|&&t| p.overridden(r, t)) {
                    print!("役 {} の ", r.name());
                    line(t, Some(r));
                }
            }
            for r in garenne::profile::STARTS.into_iter().filter(|r| role.is_none_or(|x| x == *r)) {
                let set: Vec<_> = p.starts(r).iter().map(now).collect();
                if !set.is_empty() {
                    println!("役 {} を、モデルを指さずに始めるとき\t{}", r.name(), set.join("・"));
                }
            }
            let others: Vec<_> = all.names().filter(|n| *n != name).collect();
            if !others.is_empty() {
                println!("ほかのプロファイル: {}", others.join("・"));
            }
            warn_reviews(name, p);
        }
        ProfileCmd::Check { file } => {
            let p = file.clone().or_else(user_file).with_context(no_profiles)?;
            match read_file(&p)? {
                Some(all) => {
                    let names: Vec<_> = all.names().collect();
                    println!(
                        "ok\t{}({}、既定は {})",
                        visible_line(&p.display().to_string()),
                        visible_line(&names.join("・")),
                        visible_line(&all.default)
                    );
                    for n in names {
                        warn_reviews(n, all.pick(Some(n))?.1);
                    }
                }
                // 指さなかったものは、無くてもよい
                None if file.is_none() => println!("無い\t{}", visible_line(&p.display().to_string())),
                None => bail!("ファイルが無い: {}", p.display()),
            }
        }
    }
    Ok(())
}

/// レビューの役で立てられない段階を知らせる(間違いではない)
fn warn_reviews(name: &str, p: &garenne::profile::Profile) {
    let tiers: Vec<_> = p.unstartable_reviews().iter().map(|t| t.name()).collect();
    if !tiers.is_empty() {
        eprintln!(
            "garenne: 注意:プロファイル {name} の {} は、--role review では立てられない(レビューの役は Claude Code だけ)",
            tiers.join("・")
        );
    }
}

fn no_profiles() -> String {
    match garenne::profile::user_file() {
        Some(p) => format!("プロファイルが無い({} に書く)", p.display()),
        None => "プロファイルの置き場が決まらない(HOME か XDG_CONFIG_HOME が要る)".into(),
    }
}

/// 立てるもの
struct Starting {
    agent: Option<garenne::session::Agent>,
    model: Option<String>,
    effort: Option<String>,
    /// 重さで選んだなら、その重さと、選んだわけ
    tier: Option<garenne::workflow::Tier>,
    why: Option<garenne::pick::Why>,
    /// プロファイルの候補の並び(本体が、枠を見て選び直す)
    choices: Vec<garenne::profile::Assignment>,
    prompt: Option<String>,
}

fn joined(words: &[String]) -> Option<String> {
    (!words.is_empty()).then(|| words.join(" "))
}

/// エージェントの名前で立てる(`words` の最初が名前)
fn start_by_name(words: &[String], model: Option<String>, effort: Option<String>) -> Result<Starting> {
    use clap::ValueEnum;
    let (name, prompt) = words.split_first().context("エージェント(claude・codex)か、--tier を書く")?;
    let agent = garenne::session::Agent::from_str(name, false)
        .map_err(|_| anyhow::anyhow!("知らないエージェント {name:?}(claude・codex。段階で選ぶなら --tier)"))?;
    Ok(Starting {
        agent: Some(agent),
        model,
        effort,
        tier: None,
        why: Some(garenne::pick::Why::Named),
        choices: Vec::new(),
        prompt: joined(prompt),
    })
}

/// 作業環境を指して立てる。エージェントは、書いてあれば読む(書かなくてよいかは、環境を読む本体が決める)
fn start_in(words: &[String], model: Option<String>, effort: Option<String>) -> Result<Starting> {
    use clap::ValueEnum;
    // `--` のあとの語は、エージェントの名前と同じでもプロンプト
    let after = std::env::args_os().skip_while(|a| a != "--").skip(1).count();
    let first = words.first().filter(|_| words.len() > after);
    // 名前の書き間違いを、頼みの一部にして始めない
    let agent = first.map(|w| garenne::session::Agent::from_str(w, false)).transpose().map_err(|_| {
        let name = first.map_or("", |w| w);
        anyhow::anyhow!("知らないエージェント {name:?}(claude・codex。書かずに頼むなら、頼みは `--` のあとに書く)")
    })?;
    let prompt = joined(&words[usize::from(agent.is_some())..]);
    Ok(Starting { agent, model, effort, tier: None, why: None, choices: Vec::new(), prompt })
}

/// 重さの段階と役から、プロファイルで引いて立てる。引くのは、頼んだ人の設定から
fn start_by_tier(
    tier: garenne::workflow::Tier,
    profile: Option<&str>,
    role: Option<garenne::session::Role>,
    words: &[String],
) -> Result<Starting> {
    use clap::ValueEnum;
    // `--` のあとの語は、エージェントの名前と同じでもプロンプト
    let after = std::env::args_os().skip_while(|a| a != "--").skip(1).count();
    let bare = words.len() > after;
    if let Some(w) = words.first().filter(|w| bare && garenne::session::Agent::from_str(w, false).is_ok()) {
        bail!("--tier を付けたら、エージェント({w})は書かない(プロファイルが決める)");
    }
    let all = garenne::profile::load()?.with_context(no_profiles)?;
    let (name, p) = all.pick(profile)?;
    let a = p.to_start(role, tier).clone();
    eprintln!("garenne: プロファイル {name} の {} は {a}", tier.name());
    let why = Some(p.why(role, tier, &a));
    Ok(Starting {
        agent: Some(a.agent),
        model: Some(a.model),
        effort: a.effort,
        tier: Some(tier),
        why,
        choices: p.candidates(role, tier).to_vec(),
        prompt: joined(words),
    })
}

#[derive(Subcommand)]
enum PolicyCmd {
    /// ファイルごとに、効く方針と、それを決めた規則を出す。リポジトリの方針は、作業フォルダでなく、既定ブランチの
    /// 先端から読む
    Show {
        #[arg(long)]
        json: bool,
        /// origin に聞かず、手元にある origin の既定ブランチから読む(古いかもしれない)
        #[arg(long)]
        offline: bool,
        /// 変えたファイル(リポジトリの根からの相対パス)。名前を変えたものは、前と後の両方
        #[arg(required = true)]
        files: Vec<std::ffi::OsString>,
    },
    /// 方針ファイルを確かめる。指さなければ、自分の既定と、今の作業フォルダの .garenne/policy.toml(リポジトリの外では断る)。間違いがあれば 1 で終わる
    Check {
        /// `.garenne/policy.toml` で終わるものはリポジトリの方針、ほかは自分の既定として確かめる
        files: Vec<std::path::PathBuf>,
    },
}

fn policy(cmd: &PolicyCmd) -> Result<()> {
    use garenne::policy::{Layer, REPO_FILE, load, read_file, user_file};
    use garenne::worktree::{Repo, TipFrom, git};
    let cwd = std::env::current_dir()?;
    match cmd {
        PolicyCmd::Show { json, offline, files } => {
            let (tip, policy) = load(&Repo::find(&cwd)?, user_file().as_deref(), *offline)?;
            let effects = files.iter().map(|f| policy.effect(f)).collect::<Result<Vec<_>>>()?;
            if *json {
                println!("{}", serde_json::json!({ "base": tip, "files": effects }));
                return Ok(());
            }
            let from = match tip.from {
                TipFrom::Origin => "origin に聞いた先端",
                TipFrom::Offline => "origin に聞いていない。古いかもしれない",
                TipFrom::Local => "origin が無いので、今のブランチ",
            };
            println!("リポジトリの方針の版: {} の {}({from})", visible_line(&tip.branch), tip.commit);
            effects.iter().for_each(print_effect);
        }
        PolicyCmd::Check { files } => {
            let targets = if files.is_empty() {
                // 作業フォルダが分からないまま、リポジトリの方針を見ずに通さない
                let top = git(&cwd, &["rev-parse", "--show-toplevel"]).with_context(|| {
                    format!("作業フォルダが分からず、{REPO_FILE} を確かめられない(リポジトリの外では、ファイルを指す)")
                })?;
                user_file().into_iter().chain([std::path::Path::new(&top).join(REPO_FILE)]).collect()
            } else {
                files.clone()
            };
            let read = |f| read_file(f, if cwd.join(f).ends_with(REPO_FILE) { Layer::Repo } else { Layer::Default });
            let results: Vec<_> = targets.iter().map(|f| (f, read(f))).collect();
            // 指さなかったものは、無くてもよい
            let fine = |r: &Result<Option<_>>| matches!(r, Ok(Some(_))) || matches!(r, Ok(None) if files.is_empty());
            let bad = results.iter().filter(|(_, r)| !fine(r)).count();
            if bad > 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            for (f, r) in results {
                match r {
                    Ok(Some(rules)) => {
                        println!("ok\t{}(規則 {} 個)", visible_line(&f.display().to_string()), rules.len())
                    }
                    Ok(None) if files.is_empty() => println!("無い\t{}", visible_line(&f.display().to_string())),
                    r => {
                        println!("だめ\t{}", visible_line(&f.display().to_string()));
                        let why = r.err().map_or("ファイルが無い".into(), |e| e.root_cause().to_string());
                        why.lines().for_each(|l| println!("  {}", visible(l)));
                    }
                }
            }
            if bad > 0 {
                bail!("使えない方針ファイルが {bad} 個ある");
            }
        }
    }
    Ok(())
}

fn print_effect(e: &garenne::policy::Effect) {
    use garenne::policy::{Approval, Decided, RuleRef, TestMode, VerifyEffect};
    let by = |rules: &[RuleRef]| rules.iter().map(|r| r.to_string()).collect::<Vec<_>>().join("、");
    let line =
        |name: &str, value: &str, rules: &[RuleRef]| println!("  {name}: {} ← {}", visible(value), visible(&by(rules)));
    let lines = |name: &str, all: &[Decided<String>]| all.iter().for_each(|d| line(name, &d.value, &d.by));
    // 名前の中の改行で、ほかのファイルや項目の行に見せかけられないように
    println!("\n{}", visible_line(&e.path));
    if e.rules.is_empty() {
        println!("  当たる規則が無い");
        return;
    }
    if let Some(d) = &e.test {
        let v = match d.value {
            TestMode::Tdd => "tdd",
            TestMode::Later => "later",
            TestMode::None => "none",
        };
        line("test", v, &d.by);
    }
    lines("review", &e.review);
    lines("checks", &e.checks);
    lines("ci", &e.ci);
    match &e.verify {
        VerifyEffect::Steps { steps } => lines("verify", steps),
        VerifyEffect::None { by } => line("verify", "none", by),
        VerifyEffect::Unset => {}
    }
    lines("context", &e.context);
    if let Some(d) = &e.approval {
        line("approval", if d.value == Approval::User { "user" } else { "none" }, &d.by);
    }
    if let Some(d) = &e.models_review {
        let allow: Vec<_> = d.value.allow.iter().map(|t| t.name()).collect();
        line("models.review", &format!("{}(許す範囲: {})", d.value.default.name(), allow.join("・")), &d.by);
    }
}

async fn run() -> Result<()> {
    let sock = socket_path();
    let data = data_dir();
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        // hook が呼ぶ status は、引数が違っても 0 で終わる(hook の失敗でエージェントを止めないように)
        Err(e)
            if e.use_stderr()
                && (std::env::args().nth(1).as_deref() == Some("status")
                    || (std::env::args().nth(1).as_deref() == Some("codex")
                        && std::env::args().nth(2).as_deref() == Some("hook"))) =>
        {
            return Ok(());
        }
        Err(e) => e.exit(),
    };
    match &cli.cmd {
        Cmd::Mcp => return garenne::mcp::serve(&sock).await,
        Cmd::Serve => return server::serve(&sock, data).await,
        // 手元だけで済むので、本体を立てない
        Cmd::Auth { cmd: AuthCmd::Check { agent, cwd } } => {
            let (agent, cwd) = (*agent, cwd.clone());
            let cwd = std::path::absolute(cwd.unwrap_or_else(|| ".".into()))?;
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let mut env = garenne::session::clean_env(&env);
            env.insert("PWD".into(), cwd.to_string_lossy().into_owned());
            if let Some(why) = garenne::auth::check(agent, &env, &cwd).refusal(agent) {
                anyhow::bail!("{why}");
            }
            println!("{}: サブスクリプション", agent.name());
            return Ok(());
        }
        Cmd::PtyServe => return garenne_pty::server::serve(&garenne_pty::socket_path()).await,
        Cmd::StepRun { output, input, answer, shrink, argv } => {
            let files =
                garenne::runner::Files { output, input: input.as_deref(), answer: answer.as_deref(), shrink: *shrink };
            return garenne::runner::supervisor_main(files, argv);
        }
        // 記録を読むだけなので、本体は要らない
        Cmd::Stats { days, json } => {
            let r = garenne::stats::report(&data, *days, garenne::routine::now())?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                garenne::stats::print(&r);
            }
            return Ok(());
        }
        Cmd::Trials { json, cmd } => return trials_cmd(*json, cmd.as_ref()),
        Cmd::Disk { now, json } => {
            use garenne::disk;
            let limits = disk::Limits::load()?;
            let look = match disk::last(&data).filter(|_| !*now) {
                Some(l) => l,
                None => disk::measure(&data),
            };
            let free = disk::least_free(&data);
            if *json {
                let all = serde_json::json!({"look": look, "used": look.used(), "limits": limits, "free": free});
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else {
                let now = garenne::routine::now();
                print!("{}", disk::text(&look, &limits, free, now));
                let (n, ms) = disk::waits_since(&data, now.saturating_sub(14 * 86_400_000));
                println!("空きが足りずに、重い処理を待たせた(この14日): {n} 回・合わせて {} 分", ms / 60_000);
            }
            return Ok(());
        }
        Cmd::Load { minutes, json } => {
            let now = garenne::routine::now();
            let span = u64::from(*minutes) * 60_000;
            let mut all = garenne::load::read(&data, now.saturating_sub(span), now);
            // 本体が長く止まっていても、止まる前の様子が分かるように
            if all.is_empty() && !*json {
                all = garenne::load::last(&data, span);
            }
            if *json {
                for s in &all {
                    println!("{}", serde_json::to_string(s)?);
                }
            } else {
                print!("{}", visible(&garenne::load::report(&all, now)));
            }
            return Ok(());
        }
        // 本体が立たないときに使うものなので、本体を立てない
        Cmd::Records { compare: None, .. } => {
            println!("{}", serde_json::to_string(&garenne::records::shapes())?);
            return Ok(());
        }
        Cmd::Records { compare: Some(old), ahead, json } => {
            let a = garenne::records::ask(old, *ahead);
            // 読み手が途中で閉じても(`| head -1` など)、「戻せる」の 0 で終わらない
            if a.verdict.code() != 0 {
                garenne_pty::fail_if_stdout_closes();
            }
            if *json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                garenne::records::print(&a, *ahead);
            }
            std::process::exit(a.verdict.code());
        }
        Cmd::Doctor { json } => {
            let r = garenne::doctor::run(&data).await?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                garenne::doctor::print(&r);
            }
            return Ok(());
        }
        Cmd::Skill { act } => return skill(&data, act.as_ref()),
        // 機能をやめたあとに使うものなので、本体を立てない
        Cmd::Setup { act } => {
            let said = match act {
                None => garenne::setup::list(&data),
                Some(SetupCmd::Remove { id, yes }) => garenne::setup::remove(&data, id, *yes),
                Some(SetupCmd::Done { id, what }) => garenne::setup::done(&data, id, what),
                Some(SetupCmd::Keep { id, why }) => garenne::setup::keep(&data, id, Some(why)),
                Some(SetupCmd::Drop { id }) => garenne::setup::keep(&data, id, None),
            };
            print!("{}", visible(&said?));
            return Ok(());
        }
        Cmd::Review { agent, tier, base, purpose, timeout, json } => {
            let purpose = text_of(purpose.clone(), "目的", MAX_BODY)?;
            let ask = garenne::review_cmd::Ask {
                agent: *agent,
                tier: *tier,
                base: base.clone(),
                purpose: purpose.into_iter().filter(|p| !p.trim().is_empty()).collect(),
                timeout: std::time::Duration::from_secs(timeout.saturating_mul(60)),
            };
            let (cwd, data) = (std::env::current_dir()?, data.clone());
            let r = tokio::task::spawn_blocking(move || garenne::review_cmd::run(&cwd, &data, ask)).await??;
            if *json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{}", r.text());
            }
            return Ok(());
        }
        Cmd::Far { cmd } => {
            use garenne::{far, far_serve};
            match cmd {
                FarCmd::Serve { root } => {
                    far_serve::serve(&root.clone().map_or_else(far_serve::default_root, Ok)?)?;
                }
                FarCmd::Work { root, job } => far_serve::work(root, job)?,
                FarCmd::Check { at } => {
                    let facts = far::hello(&garenne::places::ssh(at, false)?)?;
                    println!("使える: {}", visible(at));
                    facts.iter().for_each(|(k, v)| println!("  {} = {}", visible(k), visible(v)));
                }
                FarCmd::Run { at, argv } => far::finish(match garenne::places::ssh(at, true) {
                    Ok(h) => far::run(&h, &std::env::current_dir()?, argv, |_| {}),
                    Err(e) => far::Outcome::NotStarted(format!("{e:#}")),
                }),
            }
            return Ok(());
        }
        // 本体を使えなくても流す
        Cmd::Queue { cmd: Some(QueueCmd::Run { weight, priority, alone, at, argv }), .. } => {
            if *alone && *weight == garenne::queue::Weight::Light {
                bail!("--alone は、重いもの(--weight heavy)にだけ付けられる");
            }
            // 読めない設定のわけは、列に並んでから `garenne queue` に出す
            if let (Some(at), Ok(all)) = (at, garenne::places::load()) {
                match all.iter().find(|p| p.name == *at).map(|p| &p.connect) {
                    None => bail!("{} という実行先は、places.toml に無い", visible(at)),
                    Some(garenne::places::Connect::Handoff) => {
                        bail!("{} では、コマンドを流せない(仕事だけを任せる先)", visible(at))
                    }
                    _ => {}
                }
            }
            let ask = garenne::queue::Ask {
                argv: argv.clone(),
                weight: *weight,
                priority: *priority,
                alone: *alone,
                at: at.clone(),
            };
            return garenne::queue::run(&sock, &data, ask).await;
        }
        Cmd::ShellSetup { current } => {
            let exe = std::env::current_exe()?;
            // 今のものにできなくても、ペインのラッパーは用意する(画面は、失敗するとシェルに何も足さないので)
            if *current && let Err(e) = garenne::session::claim_garenne(&data, &exe) {
                eprintln!("garenne: この garenne を今のものにできない: {}", visible(&format!("{e:#}")));
            }
            let env = garenne::wrap::setup(&data, &exe)?;
            println!("{}", serde_json::to_string(&env)?);
            return Ok(());
        }
        // 定義のファイルを読むだけなので、本体を立てない
        Cmd::Workflow { cmd } => return workflow(cmd),
        Cmd::Policy { cmd } => return policy(cmd),
        Cmd::Profile { cmd } => return profile(cmd),
        Cmd::Env { cmd: EnvCmd::Check { file } } => return check_environments(file.as_deref()),
        Cmd::RestartStaleCore { newer_too } => {
            // 画面は裏で呼んで答えを見ないので、失敗したら本体の記録(`<ソケット>.log`)にも書き残す
            let done = client::restart_stale_server(&sock, &data, *newer_too).await;
            // 前の版に戻すときは、黙って何もしないで終わると、戻したつもりで元の本体が動き続ける
            let done = match done {
                Ok(false) if *newer_too => client::runs_current(&sock, &data).await.map(|_| false),
                d => d,
            };
            return match done {
                Ok(true) => {
                    println!("立て直した");
                    Ok(())
                }
                Ok(false) => Ok(()),
                Err(e) => {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut log = sock.as_os_str().to_owned();
                    log.push(".log");
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .append(true)
                        .custom_flags(libc::O_NOFOLLOW)
                        .open(std::path::PathBuf::from(log))
                    {
                        let _ = writeln!(f, "garenne: 前の版の本体を入れ替えられなかった: {e:#}");
                    }
                    Err(e)
                }
            };
        }
        // 本体には頼まない(hook から速く終わるように)。失敗しても 0 で終わる
        Cmd::Status { state, kind, msg, title } => {
            use clap::ValueEnum;
            let state = garenne::status::State::from_str(state, true).ok();
            let kind = kind.as_deref().map(|k| garenne::status::BlockedKind::from_str(k, true).ok());
            use garenne::status::State::Blocked;
            let st = match (state, kind) {
                (Some(Blocked), Some(Some(k))) => {
                    Some(garenne::status::status(Blocked, Some(k), msg.as_deref(), title.as_deref()))
                }
                (Some(s), None) if s != Blocked => {
                    Some(garenne::status::status(s, None, msg.as_deref(), title.as_deref()))
                }
                _ => None,
            };
            // 違えば何もしない(セッションの端末に出さないよう、黙る)
            if let Some(st) = st {
                garenne::status::send(st).await;
            }
            return Ok(());
        }
        Cmd::Codex { cmd: CodexCmd::Args } => {
            let session = client::caller_session();
            // Codex が立ってから hook の届け出で断られるより先に、ここで断る
            if let Some(id) = &session
                && !garenne::valid_session_id(id)
            {
                bail!("セッションの ID に使えない: {id:?}");
            }
            for a in codex::args(&std::env::current_exe()?, session.as_deref())? {
                println!("{a}");
            }
            return Ok(());
        }
        Cmd::Codex { cmd: CodexCmd::Hook { event } } => {
            // 標準入力の JSON を読む(読めなくても状態は送る)。何も出力しない(PermissionRequest の出力は、
            // Codex に承認の答えとして読まれるので)
            // 読み終えるのを待つのは 1 秒まで(Codex が標準入力を閉じなくても、状態は送る)
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut raw = String::new();
                let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
                let _ = tx.send(raw);
            });
            let raw = rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap_or_default();
            let input: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            use garenne::status::{BlockedKind, State, status};
            let st = match event {
                CodexHookEvent::UserPromptSubmit | CodexHookEvent::PostToolUse => {
                    status(State::Working, None, None, None)
                }
                // Codex の自動の審査に回るものは、人を待っていない。何も送らない(並んで動く別の道具が人を待っていたら、
                // working で消さないように。待っていなければ、もう working になっている)
                CodexHookEvent::PermissionRequest => match codex::reviewer(&input) {
                    codex::Reviewer::Auto => return Ok(()),
                    codex::Reviewer::Person => {
                        let msg = codex::permission_msg(&input);
                        status(State::Blocked, Some(BlockedKind::Permission), Some(&msg), None)
                    }
                },
                CodexHookEvent::Stop | CodexHookEvent::Interrupt => status(State::Idle, None, None, None),
            };
            garenne::status::send(st).await;
            // 最初の頼みを受け取った(2回めからは、本体が何もしない)。頼みが1つだけのセッションでも届くように、道具が
            // 済んだとき・ターンが終わったときにも送る
            let begun =
                matches!(event, CodexHookEvent::UserPromptSubmit | CodexHookEvent::PostToolUse | CodexHookEvent::Stop);
            if begun && client::caller_session().is_some() {
                // ターンの終わりに、実際に使ったモデルを届ける(書いてなければ、届けない)
                if let (CodexHookEvent::Stop, Some(model)) = (&event, input["model"].as_str()) {
                    let tell = client::request(&sock, Op::Model { model: model.into() });
                    let _ = tokio::time::timeout(std::time::Duration::from_millis(500), tell).await;
                }
                let begun = client::request(&sock, Op::Begun);
                // 本体が遅いあいだ、道具のたびに Codex を待たせないように短く切る(届かなければ、次の hook で届く)
                let _ = tokio::time::timeout(std::time::Duration::from_millis(500), begun).await;
            }
            // 窓口なら、人の送信に、本体が作った要約(送り手・種類・件数。本文は入れない)を添える。窓口かと、前に
            // 添えたあと新しく届いたかは、本体が決める。聞けなければ添えない(hook の失敗で Codex を止めないように)
            if matches!(event, CodexHookEvent::UserPromptSubmit)
                && client::caller_session().is_some()
                && let Ok(Ok((res, _))) =
                    tokio::time::timeout(std::time::Duration::from_secs(3), client::request(&sock, Op::TakeSummary))
                        .await
                && let Some(text) = res.summary
            {
                let out = serde_json::json!({
                    "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": text }
                });
                println!("{out}");
                // 出せたあとで、渡したとする(出す前に期限が切れたら、次の送信で添え直す)
                if std::io::Write::flush(&mut std::io::stdout()).is_ok()
                    && let Some(st) = res.status
                {
                    let shown = client::request(&sock, Op::SummaryShown { upto: st.arrived });
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), shown).await;
                }
            }
            return Ok(());
        }
        Cmd::Remind => {
            let mut raw = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
            remind(&sock, &serde_json::from_str(&raw).unwrap_or_default()).await;
            return Ok(());
        }
        Cmd::Model => {
            let mut raw = String::new();
            let _ = std::io::stdin().take(1 << 20).read_to_string(&mut raw);
            let input: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            // 届かなくても、次のターンの終わりに届く。Claude Code を待たせず、本体も立てない
            if let (Some(_), Some(model)) = (client::caller_session(), input["model"].as_str()) {
                let tell = client::request(&sock, Op::Model { model: model.into() });
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), tell).await;
            }
            return Ok(());
        }
        Cmd::AskStop => {
            // うまくいかなければ、止めずに通す(人への返事が出なくなるのを防ぐ)。本体も立てない
            if let Some(me) = client::caller_session()
                && let Some(out) = garenne::ask_stop::hook(&sock, &data, &me, garenne::ask_stop::input()).await
            {
                println!("{out}");
            }
            return Ok(());
        }
        Cmd::Codex { cmd: CodexCmd::SessionStart } => {
            // hook の失敗で Codex を止めないよう、いつも 0 で終わる(うまくいかなければ知らせるだけ)
            if let Err(e) = codex_session_start(&sock, &data).await {
                eprintln!("garenne: Codex のスレッドを届け出られない: {}", visible(&format!("{e:#}")));
            }
            return Ok(());
        }
        _ => {}
    }
    // 書き間違いは、本体を立てる前に断る
    let starting = match &cli.cmd {
        Cmd::Start { words, model, effort, environment: Some(_), .. } => {
            Some(start_in(words, model.clone(), effort.clone())?)
        }
        Cmd::Start { words, model, effort, tier: None, .. } => {
            Some(start_by_name(words, model.clone(), effort.clone())?)
        }
        Cmd::Start { words, tier: Some(t), profile, role, .. } => {
            Some(start_by_tier(*t, profile.as_deref(), role.and_then(role_of), words)?)
        }
        _ => None,
    };
    client::ensure_server(&sock, &data).await?;
    match cli.cmd {
        Cmd::Serve
        | Cmd::Mcp
        | Cmd::Auth { .. }
        | Cmd::Model
        | Cmd::Remind
        | Cmd::AskStop
        | Cmd::Codex { .. }
        | Cmd::PtyServe
        | Cmd::Far { .. }
        | Cmd::ShellSetup { .. }
        | Cmd::RestartStaleCore { .. }
        | Cmd::Workflow { .. }
        | Cmd::Policy { .. }
        | Cmd::Profile { .. }
        | Cmd::Env { cmd: EnvCmd::Check { .. } }
        | Cmd::StepRun { .. }
        | Cmd::Stats { .. }
        | Cmd::Load { .. }
        | Cmd::Trials { .. }
        | Cmd::Disk { .. }
        | Cmd::Doctor { .. }
        | Cmd::Records { .. }
        | Cmd::Setup { .. }
        | Cmd::Skill { .. }
        | Cmd::Review { .. }
        | Cmd::Status { .. } => unreachable!(),
        Cmd::ScreenSocket => {
            // 動いている本体に、実際に待っている場所を聞く(本体を立てたときの環境で決まるので)。頼みにはデータの置き場が
            // 付くので、違う置き場の本体なら断られる(画面が別の置き場の本体のセッションを止めたりしないように)
            let (res, _) = client::request(&sock, Op::ScreenSocket).await?;
            println!("{}", res.screen.context("本体が画面用の口の場所を返さなかった")?);
            Ok(())
        }
        Cmd::Notify { to, to_role, up, kind, ticket, body } => {
            let body = if body.is_empty() { "-".to_string() } else { body.join(" ") };
            let body = text_of(Some(body), "本文", MAX_BODY)?.unwrap_or_default();
            client::check_notice(&body)?;
            let wanted = ticket.clone();
            let op = match (to, to_role) {
                (Some(to), _) => Op::Notify { to, kind, body, answer: None, ticket, about: None, once: None },
                (None, Some(role)) => Op::NotifyRole { role, kind, body, ticket },
                (None, None) if up => Op::NotifyUp { kind, body, ticket },
                (None, None) => unreachable!(),
            };
            let (res, _) = client::request(&sock, op).await?;
            print_link(&res, wanted.as_deref());
            if let Some(s) = res.stage {
                eprintln!("garenne: 通知は置いたが、相手は{}。読まれるのは、始まってから", s.text());
            }
            // 役で宛てたとき・上に送ったときは、どのセッションに置いたかを出す
            if let Some(id) = res.session {
                println!("{id}");
            }
            Ok(())
        }
        Cmd::Inbox { follow: true, session, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, mut rd) = client::request(&sock, Op::Follow { session }).await?;
            print_status(&res.status.context("本体が状態を返さなかった")?)?;
            let mut line = String::new();
            loop {
                line.clear();
                if rd.read_line(&mut line).await? == 0 {
                    bail!("本体が切った");
                }
                let st: Status = serde_json::from_str(&line).context("本体の状態が読めない")?;
                print_status(&st)?;
            }
        }
        Cmd::Inbox { peek: true, session, json, max_bytes, from, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, _) = client::request(&sock, Op::Peek { session }).await?;
            let mut notices = res.notices.unwrap_or_default();
            if let Some(from) = from {
                notices.retain(|n| n.seq >= from);
            }
            if let Some(max) = max_bytes {
                let mut total = 0;
                let keep = notices
                    .iter()
                    .take_while(|n| {
                        total += n.body.len();
                        total <= max
                    })
                    .count()
                    .max(1);
                notices.truncate(keep);
                // 1件目がそれだけで上限を超えるときは、本文を切り、切ったことを本文に書く(出力が大きすぎて、受け手が
                // 読めなくならないように)
                if let Some(n) = notices.first_mut()
                    && n.body.len() > max
                {
                    let whole = n.body.len();
                    let mut cut = max;
                    while !n.body.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    n.body.truncate(cut);
                    n.cut = true;
                    n.body.push_str(&format!("\n…(長いので {cut} バイトで切った。元は {whole} バイト)"));
                }
            }
            print_notices(&notices, json, false)
        }
        Cmd::Inbox { summary: true, session, .. } => {
            let session = session
                .or_else(client::caller_session)
                .with_context(|| format!("見るセッションが無い(--session か {})", garenne::SESSION_ENV))?;
            let (res, _) = client::request(&sock, Op::Peek { session }).await?;
            let notices = res.notices.unwrap_or_default();
            let out = serde_json::json!({
                "role": res.role,
                "arrived": res.status.as_ref().map(|s| s.arrived),
                "unread": notices.len(),
                "text": garenne::proto::summarize(&notices),
            });
            println!("{out}");
            Ok(())
        }
        Cmd::Inbox { ack: Some(upto), .. } => {
            client::request(&sock, Op::Ack { upto }).await?;
            Ok(())
        }
        Cmd::Inbox { shown, .. } if !shown.is_empty() => {
            client::request(&sock, Op::Shown { seqs: shown }).await?;
            Ok(())
        }
        Cmd::Inbox { given, .. } if !given.is_empty() => {
            client::request(&sock, Op::Given { seqs: given }).await?;
            Ok(())
        }
        Cmd::Inbox { session: Some(_), .. } => bail!("--session は --follow・--peek・--summary と使う"),
        Cmd::Inbox { json, .. } => {
            let (res, _) = client::request(&sock, Op::Inbox).await?;
            // もう済みにしたので、見せられなかったのに通ったとはしない
            garenne_pty::fail_if_stdout_closes();
            print_notices(&res.notices.unwrap_or_default(), json, true)
        }
        Cmd::Conversation { id } => {
            client::request(&sock, Op::Conversation { conversation: id }).await?;
            Ok(())
        }
        Cmd::Subagents => {
            let report = serde_json::from_reader(std::io::stdin().take(MAX_BODY as u64))
                .context("副エージェントの一覧が読めない")?;
            client::request(&sock, Op::Subagents { report }).await?;
            Ok(())
        }
        Cmd::Turn { event } => {
            let op = match event {
                TurnEvent::Interrupted => Op::Interrupted,
                TurnEvent::HumanLine => Op::HumanLine,
                TurnEvent::Begun => Op::Begun,
            };
            client::request(&sock, op).await?;
            Ok(())
        }
        Cmd::Start { cwd, attach, role, environment, .. } => {
            let Starting { agent, model, effort, tier, why, choices, prompt } =
                starting.context("立てるものを読んでいない")?;
            let cwd = match cwd {
                Some(c) => std::path::absolute(c)?,
                None => std::env::current_dir()?,
            };
            let cwd = cwd.into_os_string().into_string().map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            // 呼んだ人の環境を渡す(UTF-8 でないものは落とす)。本体が認証の変数を外し、セッションの印を入れる
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let (cols, rows) = garenne_pty::client::terminal_size();
            let no_role = matches!(role, Some(RoleArg::None));
            let role = role.and_then(role_of);
            let op = match environment {
                Some(environment) => {
                    let env_partial = false;
                    Op::StartIn {
                        environment,
                        env_partial,
                        agent,
                        model,
                        effort,
                        prompt,
                        cwd,
                        env,
                        cols,
                        rows,
                        role,
                        no_role,
                    }
                }
                None => Op::Start {
                    agent: agent.context("エージェント(claude・codex)か、--tier を書く")?,
                    model,
                    effort,
                    tier,
                    why,
                    choices,
                    prompt,
                    cwd,
                    env,
                    cols,
                    rows,
                    role,
                    no_role,
                    for_task: None,
                    environment: None,
                },
            };
            let (res, _) = client::request(&sock, op).await?;
            let id = res.session.context("本体が ID を返さなかった")?;
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", visible(h));
            }
            // 指した役が付かなかったら知らせる(前の版の本体は、役を読み飛ばして立てる)
            if let Some(want) = role
                && res.role != Some(want)
            {
                eprintln!(
                    "garenne: {id} を立てたが、役 {} は付かなかった(本体が前の版なら立て直す)。garenne role で付ける",
                    want.name()
                );
            }
            if let Some(r) = res.role {
                eprintln!("garenne: {id} の役は {}", r.name());
            }
            if let Some(prev) = res.unassigned {
                eprintln!("garenne: {prev} はメインエージェントでなくなった");
            }
            if !attach {
                println!("{id}");
                return Ok(());
            }
            eprintln!("garenne: {id} を立てた");
            attach_to(&sock, &id).await
        }
        Cmd::Task { cmd } => task_cmd(&sock, cmd).await,
        Cmd::Ticket { cmd } => ticket_cmd::run(&sock, cmd).await,
        Cmd::Scope { json, cmd } => scope_cmd::run(&sock, json, cmd).await,
        Cmd::Routine { json, cmd } => routine_cmd::run(&sock, json, cmd).await,
        Cmd::Queue { json, .. } => {
            let (res, _) = client::request(&sock, Op::Queue).await?;
            let q = res.queue.context("本体が列の様子を返さなかった")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&q)?);
            } else {
                garenne::queue::print(&q);
            }
            Ok(())
        }
        Cmd::Asks { task, json } => {
            if let Some(id) = &task {
                client::lookup(&sock, Op::Task { id: id.clone() }).await?;
            }
            let (res, _) = client::request(&sock, Op::Asks).await?;
            let mut asks = res.asks.unwrap_or_default();
            asks.retain(|a| task.is_none() || a.task == task);
            let quiet = res.quiet.unwrap_or_default();
            let quiet: Vec<_> = quiet.into_iter().filter(|q| task.is_none() || q.ask.task == task).collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&asks)?);
            } else {
                print_asks(&asks);
                if !quiet.is_empty() {
                    println!("まだ人に出していないこと:");
                }
                for q in &quiet {
                    println!("「{}」を待っている", visible(&q.why));
                    print_asks(std::slice::from_ref(&q.ask));
                }
            }
            Ok(())
        }
        Cmd::Ask { cmd: Some(AskCmd::Permit { draft, ticket, show }), .. } => {
            let op = match show {
                Some(ask) => Op::ShowPermits { ask },
                None => Op::AskPermit { draft: draft.into(), ticket: ticket.clone() },
            };
            let (res, _) = client::request(&sock, op).await?;
            print_link(&res, ticket.as_deref());
            println!("{}", visible(&res.text.context("本体が、質問の文を返さなかった")?));
            for a in res.asks.unwrap_or_default() {
                // 前の版の本体は、新しい欄を読まずに捨てる
                if a.brief.is_none() {
                    eprintln!(
                        "garenne: 本体が前の版なので、課題は、人に見えない。返事に書き足すか、本体が新しくなってから聞き直す"
                    );
                }
                eprintln!(
                    "garenne: 許しの質問 {id}。上の文を、そのまま返事に貼る。画面で答えれば通知で届く。口で答えをもらったら `garenne answer {id} <yes か no。文なら other \"…\"> --human \"<言われたこと>\"`、出し直すなら `garenne ask permit --show {id}`、要らなくなったら `garenne ask --withdraw {id}`",
                    id = a.id
                );
            }
            Ok(())
        }
        Cmd::Ask { withdraw: Some(ask), .. } => {
            client::request(&sock, Op::Withdraw { ask }).await?;
            Ok(())
        }
        Cmd::Ask { question, options, choices, background, detail, blocks, ticket, .. } => {
            if !choices.is_empty() {
                bail!(
                    "`--choice` は、`--option <案> <効果(選ぶと起きること。困ることも)>` に変わった。案ごとに書き直す"
                );
            }
            // clap が2つずつに決めている
            let (choices, effects): (Vec<String>, Vec<String>) =
                options.chunks(2).map(|p| (p[0].clone(), p[1].clone())).unzip();
            let background = text_of(background, "背景", MAX_BODY)?;
            let wanted = ticket.clone();
            let stops = blocks.clone();
            let told = (Vec::clone(&effects), detail.clone());
            let op = Op::Ask {
                question: question.unwrap_or_default(),
                background,
                detail,
                blocks,
                choices,
                effects,
                ticket,
            };
            let (res, _) = client::request(&sock, op).await?;
            print_link(&res, wanted.as_deref());
            let a = res.asks.and_then(|mut v| v.pop()).context("本体が聞いたことを返さなかった")?;
            println!("{}", a.id);
            let how = if res.role == Some(garenne::session::Role::Desk) {
                "人が画面で答えれば、Claude Code のメインエージェントには答えが届く(ターンを終えて待ってよい)。Codex のメインエージェントは、人が次に話しかけたときに `garenne inbox` で読む"
            } else {
                "答えは通知で届く(待つあいだにできることが無ければ、ターンを終えてよい)"
            };
            eprintln!(
                "garenne: 人に聞いた。{how}。口で答えをもらったら `garenne answer {} <選ぶもの> --human \"<言われたこと>\"`、要らなくなったら `garenne ask --withdraw {}`",
                a.id, a.id
            );
            if !client::effects_shown(&a, &told.0, told.1.as_deref()) {
                eprintln!(
                    "garenne: 本体が前の版なので、案ごとの効果とくわしいことは、人に見えない(背景に書いて聞き直すか、本体が新しくなってから聞く)"
                );
            }
            if let Some(blocks) = stops {
                // 前の版の本体は、止まるものを読まずに捨てる
                match client::blocks_shown(&a, &blocks) {
                    true => eprintln!("garenne: 止まるもののほかは、答えを待たずに進める"),
                    false => eprintln!(
                        "garenne: 本体が前の版なので、止まるものは人に見えない(背景に書いて聞き直すか、本体が新しくなってから聞く)。ほかは、答えを待たずに進める"
                    ),
                }
            }
            Ok(())
        }
        Cmd::RequestReview { question, intent, why, instead, look, print, ticket } => {
            // clap が2つずつに決めている
            let pairs = |v: Vec<String>| v.chunks(2).map(|p| (p[0].clone(), p[1].clone())).collect();
            let draft = garenne::request::Draft { question, intent, why, instead: pairs(instead), look: pairs(look) };
            // 形を見るだけのときは、記録しない
            let wanted = ticket.clone().filter(|_| !print);
            let (res, _) = client::request(&sock, Op::RequestReview { draft, print, ticket }).await?;
            print_link(&res, wanted.as_deref());
            if let Some(t) = res.text {
                print!("{}", visible(&t));
                return Ok(());
            }
            let a = res.asks.and_then(|mut v| v.pop()).context("本体が頼んだものを返さなかった")?;
            println!("{}", a.id);
            eprintln!(
                "garenne: 人にレビューを頼んだ。答えは通知で届く(待つあいだにできることが無ければ、ターンを終えてよい)。見せたのは今の commit まで。進めたら、もう一度頼む(前のものは本体が取り下げる)。口で答えをもらったら `garenne answer {} <ok か fix> --human \"<言われたこと>\"`",
                a.id
            );
            Ok(())
        }
        Cmd::Answer { ask, choice, text, human } if ask.starts_with(garenne::question::PREFIX) => {
            client::request(&sock, Op::Reply { ask, choice, text, said: human }).await?;
            eprintln!("garenne: 答えた");
            Ok(())
        }
        Cmd::Answer { ask, choice, text, human } => {
            let id = ask.split_once('/').map(|(t, _)| t.to_string());
            let id = id.with_context(|| format!("聞かれたことの ID でない: {ask:?}(garenne asks で見る)"))?;
            // 本体も断るが、まだ立て直していない前の版の本体は、人の言葉無しでも捨ててしまうので、ここでも断る
            if choice == garenne::ask::DISCARD && human.as_ref().is_none_or(|h| h.trim().is_empty()) {
                bail!("{}", garenne::ask::human_decides(&ask, &choice));
            }
            let act = garenne::proto::TaskAct::Reply { ask: ask.clone(), choice, text, said: human };
            let t = task_act(&sock, id, act).await?;
            if let Some(a) = t.answers.iter().rev().find(|a| a.ask == ask) {
                eprintln!("garenne: 答えた: {} → {}", visible(&a.question), visible(&a.label));
            }
            Ok(())
        }
        Cmd::Decision { cmd } => decision_cmd(&sock, cmd).await,
        Cmd::Since { task, open, read, read_to, unread_from, count, json } => {
            use garenne::since::{self, MarkAct, Since};
            let ask = async |act| -> Result<Since> {
                let (res, _) = client::request(&sock, Op::Since { act, task: task.clone() }).await?;
                res.since.context("本体が、読んでいない出来事を返さなかった")
            };
            let act = match (read_to, unread_from, read) {
                (_, Some(key), _) => Some(MarkAct::UnreadFrom { key }),
                (Some(to), ..) => Some(MarkAct::Rows { names: vec![to], upto: true }),
                // いま出ているものの全部(頼むあいだに起きたものは、残る)
                (.., Some(names)) if names.is_empty() => {
                    Some(MarkAct::Read { keys: ask(None).await?.unread.into_iter().map(|e| e.key).collect() })
                }
                (.., Some(names)) => Some(MarkAct::Rows { names, upto: false }),
                _ => None,
            };
            let s = ask(act).await?;
            if let Some(k) = &s.undo {
                eprintln!(
                    "garenne: 読んだとした。戻すなら `garenne since --unread-from {k}`(その出来事から後の全部が、読んでいないことに戻る)"
                );
            }
            if count {
                s.unknown
                    .iter()
                    .for_each(|u| eprintln!("garenne: 読めない記録(数に入っていない): {}", garenne::visible_line(u)));
                println!("{}", s.unread.len());
            } else if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                since::print(&s, task.as_deref(), open);
            }
            Ok(())
        }
        Cmd::Env { cmd: EnvCmd::List } => {
            let (res, _) = client::request(&sock, Op::Environments).await?;
            for e in res.environments.context("本体が一覧を返さなかった")? {
                println!("{}\t{}\t{}", e.name, e.kind, e.repo.as_deref().unwrap_or("-"));
            }
            Ok(())
        }
        Cmd::Sessions { json } => {
            let (res, _) = client::request(&sock, Op::Sessions).await?;
            let list = res.sessions.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for s in &list {
                    let state = match (s.rec.stopped, s.state.as_str(), s.exit) {
                        (_, "exited", Some(c)) => format!("exited({c})"),
                        (true, "running", _) => "stopping".into(),
                        (_, "running", _) if s.rec.stage.is_some() => "not-begun".into(),
                        (_, st, _) => st.into(),
                    };
                    let role = s.rec.role.map_or("-", |r| r.name());
                    let at = s.rec.environment.as_ref().map_or(garenne::environment::HERE, |e| &e.name);
                    let cwd = visible(&s.rec.cwd);
                    println!("{}\t{}\t{role}\t{state}\t{cwd}\t{at}", s.rec.id, s.rec.agent.name());
                }
            }
            Ok(())
        }
        Cmd::Role { id, role, relaunch } => {
            let (res, _) =
                client::request(&sock, Op::SetRole { id: id.clone(), role: role_of(role), relaunch }).await?;
            if let Some(prev) = res.unassigned {
                eprintln!("garenne: {prev} はメインエージェントでなくなった");
            }
            if res.relaunching {
                eprintln!("garenne: {id} の立て直しを頼んだ(役は、同じ会話で立て直したときに付く)");
            }
            Ok(())
        }
        Cmd::Stop { id } => {
            client::request(&sock, Op::Stop { id }).await?;
            Ok(())
        }
        Cmd::Resume { id } => {
            let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
            let (res, _) = client::request(&sock, Op::ResumeSession { id: id.clone(), env, cols, rows }).await?;
            let role = res.role.map_or("無し", |r| r.name());
            eprintln!("garenne: {id} を、会話の続きから始めた(ロール:{role})。開くなら `garenne attach {id}`");
            if let Some(h) = res.hint {
                eprintln!("garenne: {h}");
            }
            Ok(())
        }
        Cmd::Relaunch { id } => {
            let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
            let (res, _) = client::request(&sock, Op::RelaunchSession { id: id.clone(), env, cols, rows }).await?;
            match res.relaunching {
                true => eprintln!("garenne: {id} の起動し直しを、ペインのラッパーに頼んだ"),
                false => eprintln!("garenne: {id} を起動し直した"),
            }
            if let Some(h) = res.hint {
                eprintln!("garenne: {h}");
            }
            Ok(())
        }
        Cmd::Attach { id } => attach_to(&sock, &id).await,
    }
}

/// この CLI の環境(UTF-8 で読めるもの)
fn own_env() -> std::collections::BTreeMap<String, String> {
    std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect()
}

/// 本体が立てたセッションの持ち手につなぎ、離れるか終わるまで待つ。終わったら、その終了コードで終わる
async fn attach_to(sock: &std::path::Path, id: &str) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let look = async || {
        let (res, _) = client::request(sock, Op::Sessions).await?;
        anyhow::Ok(res.sessions.unwrap_or_default().into_iter().find(|s| s.rec.id == id))
    };
    let s = look().await?.with_context(|| format!("本体が立てたセッションに無い: {id}"))?;
    if s.rec.pane {
        bail!("{id} はシェルのペインで立てたエージェント。そのペインで使う(シェルの持ち手に二重につながないように)");
    }
    if let Some(code) = garenne_pty::client::attach(std::path::Path::new(&s.rec.pty_sock), &s.rec.pty).await? {
        // 起動し直したのなら、新しいほうにつなぎ直す
        loop {
            match look().await.ok().flatten() {
                Some(n) if n.rec.pty != s.rec.pty => break,
                Some(n) if n.relaunching => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                _ => std::process::exit(code as i32),
            }
        }
        // 自分を起動し直す(前のつなぎの、入力を読むスレッドが残っていて、次に打ったものを取ってしまうので)
        print!("\x1bc");
        std::io::Write::flush(&mut std::io::stdout())?;
        let e = std::process::Command::new(std::env::current_exe()?).args(["attach", id]).exec();
        return Err(e).context("つなぎ直せない");
    }
    Ok(())
}

/// 通知を出す。`marked` は、読んだところまでを済んだとしたか
fn print_notices(notices: &[garenne::proto::Notice], json: bool, marked: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(notices)?);
    } else if notices.is_empty() {
        println!("済んでいない通知は無い。");
    } else {
        let note = if marked { "ここまでを済んだとした" } else { "済んだことにはしていない" };
        println!("通知 {} 件({note})", notices.len());
        for n in notices {
            println!("\n--- #{} {} から({}) ---", n.seq, n.from, kind_name(n.kind));
            // 本文の行には印を付ける(本文の中に見出しに似た行を書いて、別の知らせに見せかけられないように)
            for l in visible(n.body.trim_end()).lines() {
                println!("│ {l}");
            }
        }
    }
    Ok(())
}

/// SessionStart の hook の入力を見て、会話が圧縮されたか続きから始まったのなら、足し直す文を出す(標準出力が、そのまま文脈に入る)。
/// 聞けなければ、何も出さない(セッションを止めないように)
async fn remind(sock: &std::path::Path, input: &serde_json::Value) {
    let source = input.get("source").and_then(|v| v.as_str()).and_then(garenne::duties::Source::read);
    let (Some(source), Some(_)) = (source, client::caller_session()) else { return };
    let ask = client::request(sock, Op::Remind { source });
    match tokio::time::timeout(std::time::Duration::from_secs(5), ask).await {
        Ok(Ok((res, _))) => {
            if let Some(t) = res.text {
                println!("{}", visible(&t));
            }
        }
        Ok(Err(e)) => eprintln!("garenne: 決まりを足し直せない: {}", visible(&format!("{e:#}"))),
        Err(_) => eprintln!("garenne: 本体が答えないので、決まりを足し直せない"),
    }
}

/// Codex の SessionStart の hook:標準入力の JSON の session_id を、このセッションの Codex のスレッドとして届け出る
async fn codex_session_start(sock: &std::path::Path, data: &std::path::Path) -> Result<()> {
    // garenne のセッションでなければ何もしない(全体に入ってしまっても動かないように)
    if client::caller_session().is_none() {
        return Ok(());
    }
    let mut raw = String::new();
    std::io::stdin().take(1 << 20).read_to_string(&mut raw)?;
    let input: serde_json::Value = serde_json::from_str(&raw).context("hook の入力が読めない")?;
    let thread = input.get("session_id").and_then(|v| v.as_str()).context("hook の入力に session_id が無い")?;
    client::ensure_server(sock, data).await?;
    client::request(sock, Op::RegisterCodex { thread: thread.to_string() }).await?;
    remind(sock, &input).await;
    Ok(())
}

fn skill(data: &std::path::Path, act: Option<&SkillCmd>) -> Result<()> {
    use garenne::skills;
    let exe = std::env::current_exe()?;
    // 何を入れるかは人が決める
    let human = || match client::caller_session() {
        Some(_) => bail!("skill を入れる・外すのは、人だけ。セッションからはできない"),
        None => Ok(()),
    };
    match act {
        Some(SkillCmd::Build { from, to }) => {
            println!("{}", skills::build(from, to)?.version);
            return Ok(());
        }
        Some(SkillCmd::Install) => {
            human()?;
            let p = skills::install(data, &exe)?;
            println!(
                "skill を入れた(バージョン {})。次に始める Claude Code のセッションから渡る(アプリを更新したばかりなら、開き直してから)",
                p.version
            );
        }
        Some(SkillCmd::Remove) => {
            human()?;
            let had = skills::remove(data)?;
            println!(
                "{}",
                if had {
                    "これから始めるセッションには渡さない。動いているセッションは、そのまま"
                } else {
                    "入っていない"
                }
            );
            return Ok(());
        }
        None => {}
    }
    let s = skills::status(data, &exe)?;
    match (&s.trouble, &s.installed) {
        (Some(t), _) => println!("渡せない:{t}。`garenne skill install` で入れ直せる"),
        (None, None) => println!("まだ入っていない。`garenne skill install` で、下のものが入る"),
        (None, Some(i)) if s.outdated() => {
            println!("更新がある({} → {})。`garenne skill install` で更新する", i.version, s.bundled.version)
        }
        (None, Some(i)) => println!("最新(バージョン {})", i.version),
    }
    if let Some(p) = &s.path {
        println!("場所: {}", visible(&p.to_string_lossy()));
    }
    for k in &s.installed.as_ref().unwrap_or(&s.bundled).skills {
        let roles = if k.for_all() {
            "全部のロール".to_string()
        } else {
            k.roles.iter().map(|r| r.name()).collect::<Vec<_>>().join("・")
        };
        println!("- {}({roles}):{}", visible(&k.name), visible(&k.description));
    }
    Ok(())
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Info => "通知",
        Kind::Report => "報告",
        Kind::Question => "質問",
    }
}

fn print_status(st: &Status) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(st)?)?;
    out.flush()?;
    Ok(())
}

async fn task_cmd(sock: &std::path::Path, cmd: TaskCmd) -> Result<()> {
    match cmd {
        TaskCmd::New { title, body, base, name, agent, model, effort, cwd, human, attach } => {
            // 標準入力を読み切ると、つないだあとに人が打てない
            if attach && body.as_deref() == Some("-") {
                bail!("--body - と --attach は、一緒に使えない(立ててから `garenne attach` でつなぐ)");
            }
            let body = description(body)?;
            let cwd = match cwd {
                Some(c) => std::path::absolute(c)?,
                None => std::env::current_dir()?,
            };
            let cwd = cwd.into_os_string().into_string().map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let (cols, rows) = garenne_pty::client::terminal_size();
            let named = Some(agent.is_some() || model.is_some());
            let agent = agent.unwrap_or(garenne::session::Agent::Claude);
            let op =
                Op::TaskNew { title, body, cwd, base, name, agent, named, model, effort, env, cols, rows, said: human };
            let (res, _) = client::request(sock, op).await?;
            let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
            let lead = res.session.context("本体がタスクリードの ID を返さなかった")?;
            eprintln!(
                "garenne: タスク {} の worktree は {}(ブランチ {})",
                t.id,
                visible(&t.worktree),
                visible(&t.branch)
            );
            eprintln!("garenne: タスクリードは {lead}");
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", visible(h));
            }
            if !attach {
                println!("{}", t.id);
                return Ok(());
            }
            attach_to(sock, &lead).await
        }
        TaskCmd::List { json } => {
            let (res, _) = client::request(sock, Op::Tasks).await?;
            let list = res.tasks.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for t in &list {
                    let state = if t.closed { "closed" } else { "open" };
                    let lead = t.lead.as_deref().unwrap_or("-");
                    println!("{}\t{state}\t{lead}\t{}\t{}", t.id, visible(&t.branch), visible(&t.title));
                }
            }
            Ok(())
        }
        TaskCmd::Show { id, json } => {
            let (res, _) = client::request(sock, Op::Task { id }).await?;
            let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
            let (res, _) = client::request(sock, Op::Sessions).await?;
            let lead = res.sessions.unwrap_or_default().into_iter().find(|s| Some(&s.rec.id) == t.lead.as_ref());
            let stage = lead.filter(|s| s.state == "running").and_then(|s| s.rec.stage);
            if json {
                let mut v = serde_json::to_value(&t)?;
                if let (Some(s), Some(o)) = (stage, v.as_object_mut()) {
                    o.insert("lead_stage".into(), serde_json::to_value(s)?);
                }
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            // 人に出しているかは、本体が決める(知らせる先がいるかも見るので)
            let (res, _) = client::request(sock, Op::Asks).await?;
            print_task(&t, &res.quiet.unwrap_or_default(), stage);
            Ok(())
        }
        TaskCmd::Pr { cmd } => {
            use garenne::proto::TaskAct;
            let read =
                |p: &std::path::Path| std::fs::read_to_string(p).with_context(|| format!("{} を読めない", p.display()));
            let mut body = None;
            let (id, act) = match cmd {
                PrCmd::Plan { title, body_file, on, mut ticket, more, task } => {
                    body = body_file.as_deref().map(read).transpose()?;
                    // 本文の無い予定だけが残らないように、足す前に見る
                    if body.as_ref().is_some_and(|b| b.trim().is_empty()) {
                        bail!("PR の本文が空");
                    }
                    let also = ticket.split_off(ticket.len().min(1));
                    (task, TaskAct::Plan { title, ticket: ticket.pop(), on, also, more: more.said() })
                }
                PrCmd::Write { n, body_file, title, task } => {
                    (task, TaskAct::WritePr { n, title, body: read(&body_file)? })
                }
                PrCmd::Link { n, pr, more, task } => (task, TaskAct::Link { n, pr, more: more.said() }),
                PrCmd::Mark { n, more, task } => {
                    let more = more.said().context("--last か --more を付ける")?;
                    (task, TaskAct::Mark { n, more })
                }
                PrCmd::Drop { n, task } => (task, TaskAct::Drop { n }),
                PrCmd::Stack { n, on, none: _, task } => (task, TaskAct::Stack { n, on }),
                PrCmd::Answer { n, replace_with, cancel: _, task } => (task, TaskAct::Answer { n, replace_with }),
            };
            let plan = matches!(act, TaskAct::Plan { .. });
            let ticket = if let TaskAct::Plan { ticket, .. } = &act { ticket.clone() } else { None };
            // 予定と本文は直せるので、フォルダで決めてよい
            let sure = !matches!(act, TaskAct::Plan { .. } | TaskAct::WritePr { .. });
            let id = task_id_for(sock, id, ticket, sure).await?;
            let t = task_act(sock, id.clone(), act).await?;
            if plan {
                // 足した予定の番号を出す
                let n = t.prs.iter().map(|p| p.n).max().unwrap_or(0);
                println!("{n}");
                if let Some(body) = body {
                    task_act(sock, id, TaskAct::WritePr { n, title: None, body }).await?;
                }
            } else {
                print_prs(&t);
            }
            Ok(())
        }
        TaskCmd::Flow { cmd } => {
            use garenne::proto::TaskAct;
            let (id, act) = match cmd {
                FlowCmd::Start { workflow, ticket, task } => {
                    use garenne::workflow::{load_text, user_dir};
                    let (def, _) = load_text(user_dir().as_deref(), &workflow)?;
                    (task, TaskAct::FlowStart { name: workflow, def, ticket, named: false })
                }
                FlowCmd::Done { n, task } => (task, TaskAct::FlowDone { run: n }),
                FlowCmd::Judge { n, accept, reject, task } => {
                    (task, TaskAct::FlowJudge { run: n, judgements: judgements(&accept, &reject)? })
                }
                FlowCmd::Retry { task } => (task, TaskAct::FlowRetry),
                FlowCmd::Stop { task } => (task, TaskAct::FlowStop),
                FlowCmd::Log { n, task } => {
                    let res = client::lookup(sock, Op::Task { id: task_id(sock, task).await? }).await?;
                    let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
                    let run = t.flow.as_ref().and_then(|f| f.runs.iter().find(|r| r.n == n));
                    let run = run.with_context(|| format!("動かした段 {n} が無い"))?;
                    let out = run.output.as_ref().with_context(|| format!("段 {}({n})の出力は無い", run.step))?;
                    // 成果物は書き換わらないので、本体を通さずに読む
                    let out = garenne::blob::get(&data_dir(), out)?;
                    // 端末に出すときだけ、画面を操作する文字を通さない(ファイルやほかのコマンドには、そのまま渡す)
                    if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                        print!("{}", garenne::visible_output(&out));
                    } else {
                        std::io::Write::write_all(&mut std::io::stdout(), &out)?;
                    }
                    return Ok(());
                }
                FlowCmd::Evidence { n, to, task } => {
                    let res = client::lookup(sock, Op::Task { id: task_id(sock, task).await? }).await?;
                    let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
                    let run = t.flow.as_ref().and_then(|f| f.runs.iter().find(|r| r.n == n));
                    let run = run.with_context(|| format!("動かした段 {n} が無い"))?;
                    let v = run.verify.as_ref().with_context(|| format!("段 {}({n})に証拠は無い", run.step))?;
                    for p in garenne::verify::write_evidence(&data_dir(), &v.checks, &to)? {
                        println!("{}", visible(&p.display().to_string()));
                    }
                    return Ok(());
                }
            };
            let ticket = if let TaskAct::FlowStart { ticket, .. } = &act { ticket.clone() } else { None };
            let t = task_act(sock, task_id_for(sock, id, ticket, true).await?, act).await?;
            print_flow(&t);
            Ok(())
        }
        TaskCmd::Hold { cmd } => {
            use garenne::proto::TaskAct;
            let (id, act) = match cmd {
                HoldCmd::Add { why, task } => (task, TaskAct::Hold { why }),
                HoldCmd::Done { n, note, task } => (
                    task,
                    TaskAct::HoldDone {
                        n, note: text_of(note, "確かめた結果", garenne::task::MAX_LONG_NOTE * 4)?
                    },
                ),
            };
            let add = matches!(act, TaskAct::Hold { .. });
            let t = task_act(sock, task_id(sock, id).await?, act).await?;
            if add {
                println!("{}", t.holds.last().map_or(0, |h| h.n));
            }
            let left: Vec<_> = t.open_holds().map(|h| h.why.as_str()).collect();
            match left.is_empty() {
                true => eprintln!("garenne: 待つことは残っていない。聞くことがあれば、人に出る"),
                false => eprintln!("garenne: 済むまで、人に出さない: {}", visible(&left.join("・"))),
            }
            Ok(())
        }
        TaskCmd::Refresh { id } => {
            let t = task_act(sock, task_id(sock, id).await?, garenne::proto::TaskAct::Refresh).await?;
            print_prs(&t);
            Ok(())
        }
        TaskCmd::Done { id } => {
            let t = task_act(sock, task_id_sure(sock, id).await?, garenne::proto::TaskAct::Done).await?;
            eprintln!("garenne: タスク {} を完了と決めた。片付けは `garenne task clean {}`", t.id, t.id);
            Ok(())
        }
        TaskCmd::Keep { id } => {
            let t = task_act(sock, task_id(sock, id).await?, garenne::proto::TaskAct::Keep).await?;
            eprintln!("garenne: タスク {} の枠に残った変更は、残す(様子が変われば、聞き直す)", t.id);
            Ok(())
        }
        TaskCmd::Word { ask, question, body } => {
            let id = ask.split_once('/').map(|(t, _)| t.to_string());
            let id = id.with_context(|| format!("聞いていることの ID でない: {ask:?}"))?;
            task_act(sock, id, garenne::proto::TaskAct::Word { ask, question, body, unchecked: None }).await?;
            eprintln!("garenne: 質問の文を書いた。人には、これが題と説明として出る");
            Ok(())
        }
        TaskCmd::Raise { ask, note } => {
            let id = ask.split_once('/').map(|(t, _)| t.to_string());
            let id = id.with_context(|| format!("聞いていることの ID でない: {ask:?}"))?;
            use garenne::proto::TaskAct;
            let flow = ask.contains("/flow-");
            let can_word = true;
            let act = match flow {
                true => TaskAct::FlowRaise { ask, note, can_word },
                false => TaskAct::LeftRaise { ask, note, can_word },
            };
            print_raised(&task_act(sock, id, act).await?);
            Ok(())
        }
        TaskCmd::Clean { id } => {
            let t = task_act(sock, task_id_sure(sock, id).await?, garenne::proto::TaskAct::Clean).await?;
            eprintln!("garenne: タスク {} を片付けた。枠 {} は空いた", t.id, visible(&t.worktree));
            Ok(())
        }
    }
}

async fn decision_cmd(sock: &std::path::Path, cmd: DecisionCmd) -> Result<()> {
    match cmd {
        DecisionCmd::Add { title, body, task, scope } => {
            let body = text_of(body, "理由", MAX_BODY)?;
            let op = Op::Decide { task: task_id(sock, task).await?, title, body, scope };
            let (res, _) = client::request(sock, op).await?;
            let d = res.decisions.and_then(|v| v.into_iter().next()).context("本体が決定を返さなかった")?;
            if scope.is_some() && d.decision.scope.is_none() {
                eprintln!("garenne: 本体が前の版なので、任せる範囲の表のどれに当たるかは記録していない");
            }
            println!("{}", d.decision.id);
            Ok(())
        }
        DecisionCmd::List { project, task, grep, json } => {
            let (res, _) = client::request(sock, Op::Decisions { project, task, grep }).await?;
            let list = res.decisions.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for d in &list {
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        d.decision.id,
                        visible(&d.project),
                        d.task,
                        d.decision.by,
                        visible(&d.decision.title)
                    );
                }
            }
            Ok(())
        }
        DecisionCmd::Show { id, json } => {
            let (res, _) = client::request(sock, Op::Decisions { project: None, task: None, grep: None }).await?;
            let d = res
                .decisions
                .unwrap_or_default()
                .into_iter()
                .find(|d| d.decision.id == id)
                .with_context(|| format!("決定 {id} が無い"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&d)?);
                return Ok(());
            }
            println!("決定 {}", d.decision.id);
            println!("要約: {}", visible(&d.decision.title));
            if let Some(b) = &d.decision.body {
                println!("本文:");
                for l in b.lines() {
                    println!("  {}", visible(l));
                }
            }
            let role = d.decision.role.as_deref().map(|r| format!("({r})")).unwrap_or_default();
            println!("決めた: {}{role}", d.decision.by);
            if let Some(k) = &d.decision.scope {
                let rule = garenne::scope::RULES.iter().find(|r| r.kind.name() == *k);
                println!("任せる範囲: {}({})", rule.map_or("", |r| r.what), visible(k));
            }
            println!("タスク: {}(プロジェクト {})", d.task, visible(&d.project));
            Ok(())
        }
    }
}

/// どのチケットのものかを付けられなかったことを出す。`wanted` は、指したチケット(前の版の本体は、読み飛ばして成功を返す)
fn print_link(res: &garenne::proto::Response, wanted: Option<&str>) {
    if let Some(id) = wanted.filter(|id| !client::ticket_recorded(res, id)) {
        eprintln!(
            "garenne: 頼んだことは済んだが、チケット {} のものだとは記録されていない(動いている本体が前の版)。本体を新しくしてから頼んだものに付く",
            visible(id)
        );
    }
    if let Some(h) = &res.hint {
        eprintln!("garenne: {}", visible(h));
    }
}

async fn task_act(sock: &std::path::Path, id: String, act: garenne::proto::TaskAct) -> Result<garenne::task::TaskRec> {
    use garenne::proto::TaskAct;
    let wanted = match &act {
        TaskAct::Plan { ticket, .. } | TaskAct::FlowStart { ticket, .. } => ticket.clone(),
        _ => None,
    };
    let (res, _) = client::request(sock, Op::TaskAct { id, act }).await?;
    print_link(&res, wanted.as_deref());
    res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")
}

fn print_task(t: &garenne::task::TaskRec, quiet: &[garenne::ask::Quiet], stage: Option<garenne::session::Stage>) {
    println!("タスク {}{}", t.id, if t.closed { "(終わった)" } else { "" });
    println!("題: {}", visible(&t.title));
    if let Some(b) = &t.body {
        println!("説明:");
        for l in b.lines() {
            println!("  {}", visible(l));
        }
    }
    println!("リポジトリ: {}", visible(&t.repo));
    println!("worktree: {}", visible(&t.worktree));
    println!("ブランチ: {}({} から)", visible(&t.branch), visible(&t.start));
    if let Some(p) = &t.parent {
        println!("親のタスク: {p}");
    }
    let at = stage.map_or(String::new(), |s| format!("({})", s.text()));
    println!("タスクリード: {}{at}", t.lead.as_deref().unwrap_or("-"));
    if !t.sessions.is_empty() {
        println!("セッション: {}", t.sessions.join(" "));
    }
    if !t.prs.is_empty() {
        println!("出す予定の PR:");
        print_prs(t);
    } else if t.done {
        println!("PR を出さずに完了と決めた");
    }
    print_flow(t);
    if !t.holds.is_empty() {
        println!("人に聞く前に待つこと:");
        for h in &t.holds {
            println!("  {}\t{}\t{}", h.n, if h.done.is_some() { "済んだ" } else { "待っている" }, visible(&h.why));
            for l in h.done.iter().flat_map(|d| &d.note).flat_map(|n| n.lines()) {
                println!("    {}", visible(l));
            }
        }
    }
    let asks = t.asks();
    if !asks.is_empty() {
        println!("答えを待っていること:");
        for a in &asks {
            if let Some(q) = quiet.iter().find(|q| q.ask.id == a.id) {
                println!("(「{}」を待っているので、まだ人に出していない)", visible(&q.why));
            }
            print_asks(std::slice::from_ref(a));
        }
    }
    if !t.answers.is_empty() {
        println!("答えたこと:");
        for a in &t.answers {
            let text = a.text.as_ref().map(|t| format!("({})", visible(t))).unwrap_or_default();
            let by = a.by.as_deref().unwrap_or(if a.screen { "人の画面" } else { "人の CLI" });
            println!("  {}\t{}{text}\t{by}", visible(&a.question), visible(&a.label));
            if let Some(n) = &a.note {
                println!("    ひとこと: {}", visible(n));
            }
            if let Some(n) = &a.said {
                println!("    人の指示: {}", visible(n));
            }
        }
    }
    if let Some(r) = &t.closed_reason {
        println!("終わった理由: {}", visible(r));
    }
}

/// 見立てを添えて人に上げたあとの、人に出たかの返事
#[derive(Subcommand)]
enum TrialsCmd {
    /// 止まった置き場の、組み立てたもの(cargo の target など)だけを消す。記録・画面の写し・証拠は残す
    Trim { place: std::path::PathBuf },
    /// 古い置き場を、丸ごと消す。動いているものと、外のリポジトリの git の作業場所のあるものは消さない
    Sweep {
        /// これより前に作ったもの(日)
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..))]
        days: u32,
    },
}

fn trials_cmd(json: bool, cmd: Option<&TrialsCmd>) -> Result<()> {
    use garenne::trial;
    let mb = |b: u64| format!("{} MB", b.div_ceil(1 << 20));
    match cmd {
        Some(TrialsCmd::Trim { place }) => {
            println!("組み立てたものを消した: {}", mb(trial::trim(place)?));
        }
        Some(TrialsCmd::Sweep { days }) => {
            let before = garenne::routine::now().saturating_sub(u64::from(*days) * 86_400_000);
            let (gone, kept) = trial::sweep(before)?;
            println!("消した: {} 個、{}", gone.len(), mb(gone.iter().map(|t| t.bytes).sum()));
            for (t, why) in kept {
                println!("残した: {}({})", visible(&t.path.to_string_lossy()), visible(&why));
            }
        }
        None => {
            let all = trial::list(true)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            for t in &all {
                let state = if t.alive { "動いている" } else { "止まっている" };
                let (p, r) = (t.path.to_string_lossy(), t.root.to_string_lossy());
                println!("{}\t{state}\t{}\t{}", visible(&p), mb(t.bytes), visible(&r));
            }
            eprintln!("garenne: {} 個、合わせて {}", all.len(), mb(all.iter().map(|t| t.bytes).sum()));
        }
    }
    Ok(())
}

fn print_raised(t: &garenne::task::TaskRec) {
    let left: Vec<_> = t.open_holds().map(|h| h.why.as_str()).collect();
    match left.is_empty() {
        true => eprintln!("garenne: 見立てを添えて、人に出した"),
        false => eprintln!(
            "garenne: 見立ては残したが、「{}」が済むまで人には出ない(済んだら `garenne task hold done`)",
            visible(&left.join("・"))
        ),
    }
}

fn print_asks(asks: &[garenne::ask::Ask]) {
    for a in asks {
        let title = a.title.as_ref().map(|t| format!("「{}」", visible(t))).unwrap_or_default();
        let from = a.from.as_ref().map(|f| format!("({f} から)")).unwrap_or_default();
        println!("{}\t{}{title}{from}", a.id, visible(&a.question));
        for l in a.brief.as_ref().or(a.background.as_ref()).iter().flat_map(|b| b.lines()) {
            println!("  {}", visible(l));
        }
        if let Some(d) = &a.detail {
            println!("  くわしく:");
            d.lines().for_each(|l| println!("    {}", visible(l)));
        }
        if a.human {
            println!("  人が決める(画面で答えるか、人に言われたことを --human に添えて答える)");
        }
        if a.stuck {
            println!("  タスクリードだけでは片付かないので、人にも出している(直せたら、タスクリードも答えられる)");
        }
        for c in &a.choices {
            let text = c.text.as_ref().map(|t| format!(" <{}>", visible(t))).unwrap_or_default();
            let human = if a.needs_human(&c.key) && !a.human { "(人が決める。--human が要る)" } else { "" };
            let effect = c.effect.as_ref().map(|e| format!(":{}", visible(e))).unwrap_or_default();
            println!("  - {}{text}\t{}{effect}{human}", c.key, visible(&c.label));
        }
    }
}

/// `--accept 1,3`・`--accept 1:わけ`・`--reject 2:理由` を読む
fn judgements(accept: &[String], reject: &[String]) -> Result<Vec<garenne::flow::Judgement>> {
    let mut all = Vec::new();
    for (list, accept) in [(accept, true), (reject, false)] {
        for s in list {
            let (ns, reason) = match s.split_once([':', ':']) {
                Some((n, r)) => (n, Some(r.trim().to_string()).filter(|r| !r.is_empty())),
                None => (s.as_str(), None),
            };
            for n in ns.split(',') {
                let finding =
                    n.trim().parse().with_context(|| format!("指摘の番号でない: {n:?}(書き方は 1,3 か 2:理由)"))?;
                all.push(garenne::flow::Judgement { finding, accept, reason: reason.clone() });
            }
        }
    }
    Ok(all)
}

fn print_flow(t: &garenne::task::TaskRec) {
    use garenne::flow::{FlowStatus, RunResult};
    let Some(f) = &t.flow else { return };
    let state = match &f.status {
        FlowStatus::Ready => format!("段 {} をこれから始める", f.at),
        FlowStatus::Running { .. } if f.waits_on().is_some() => {
            format!("段 {}: {}を待っている", f.at, f.waits_on().unwrap_or(""))
        }
        FlowStatus::Running { run } => format!("段 {} を動かしている({run})", f.at),
        FlowStatus::Judging { run, .. } => format!("段 {} のレビュー({run})の、指摘の判定を待っている", f.at),
        FlowStatus::Asking { reason, .. } => format!("段 {} で止まって、答えを待っている: {reason}", f.at),
        FlowStatus::Done { .. } => "最後まで済んだ".into(),
        FlowStatus::Stopped => format!("段 {} でやめた", f.at),
    };
    println!("ワークフロー {}: {}", visible(&f.name), visible(&state));
    if f.active()
        && let Some((role, tier)) = f.agent()
    {
        println!("  今の段: 役 {}、重さ {}", role.name(), tier.name());
    }
    for r in &f.runs {
        let what = r.on_ci_text().unwrap_or_else(|| match r.result {
            None if f.judging().is_some_and(|(n, _)| n == r.n) => "指摘の判定を待っている",
            None => "動かしている",
            Some(RunResult::Passed) => "通った",
            Some(RunResult::Failed) => "落ちた",
            Some(RunResult::Interrupted) => "途中で止まった",
            Some(RunResult::Void) => "数えない",
            Some(RunResult::Skipped) => "流さずに通した",
            Some(RunResult::Waived) => "人が進めると決めた",
        });
        let why = r.exit.filter(|c| *c != 0).map(|c| format!("(終了コード {c})")).unwrap_or_default();
        let note = r.note.as_deref().map(|n| format!("\t{}", visible(n))).unwrap_or_default();
        let head = r.head.get(..7).unwrap_or(&r.head);
        let made = r.made_text().map(|m| format!("\t{}", visible(&m))).unwrap_or_default();
        println!("  {}\t{}\t{what}{why}\t{head}{made}{note}", r.n, visible(&r.step));
    }
}

fn print_prs(t: &garenne::task::TaskRec) {
    use garenne::task::PrState;
    for p in &t.prs {
        let state = match p.state {
            PrState::NotCreated => "未作成",
            PrState::Open => "開いている",
            PrState::Merged => "マージ済み",
            PrState::Closed => "閉じた(答えを待つ)",
            PrState::Superseded => "置き換えた",
            PrState::Cancelled => "取りやめ",
        };
        let rep = p.replaces.map(|r| format!("(PR {r} の置き換え)")).unwrap_or_default();
        let of = p.ticket.as_ref().map(|t| {
            let all: Vec<_> = std::iter::once(t).chain(&p.also).map(String::as_str).collect();
            let last = match p.more {
                Some(true) => "、続きがある",
                Some(false) => "、最後",
                None => "",
            };
            format!("(チケット {}{last})", all.join("・"))
        });
        let of = of.unwrap_or_default();
        println!(
            "  {}\t{state}\t{}\t{}{rep}{of}",
            p.n,
            p.url.as_deref().map(visible).unwrap_or("-".into()),
            visible(&p.title)
        );
    }
}
