# garenne

自分用の、コーディングエージェントの作業環境(macOS)。

- 人がやり取りするのは窓口のセッション1つだけ。実装やレビューのセッションは、タスクの下で動く。
- 決まった手順はアプリ(Rust の常駐の本体)が守らせ、LLM には判断だけを任せる。
- タスクに、資料・成果物・指摘のスレッドが積み上がり、直った経緯を追える。
- Claude Code と Codex を入れ替えて使える。ほかのエージェントも持ち込める。

実装は試作を始めたところ。設計の文書は非公開。設計のうち状態機械の部分は Quint、方針の重ね方とプロファイルの上書きは Alloy の[モデル](spec/README.md)で検査している。

```sh
nix run github:shiroinock/garenne   # 設計のモデルを検査する
nix flake check                     # 手元で同じ検査(と持ち手の試験)を Nix の中で流す
```

## 本体と知らせ(試作)

`garenne` は本体と、その CLI。今はセッションどうしの知らせの配達だけを持つ。知らせは宛て先のセッションごとに記録し、そのセッションが `garenne inbox` で読んだところまでを済んだとする。

```sh
GARENNE_SESSION_ID=impl-a garenne notify --to lead --kind report できた   # lead 宛てに置く(本文は引数か標準入力)
GARENNE_SESSION_ID=impl-a garenne notify --to-role desk --kind report できた   # 窓口の役のセッション宛てに置き、その ID を出す
GARENNE_SESSION_ID=lead garenne inbox            # 自分宛ての済んでいない知らせを読み、そこまでを済んだとする
garenne inbox --follow --session lead            # 読まずに、状態(届いた数・済んだ位置・割り込みの待ち)を流す
garenne inbox --peek --session lead              # 済ませずに、済んでいない知らせを見る(人と画面のため)
```

- `garenne` は `nix run github:shiroinock/garenne#garenne -- <コマンド>` でも動く。
- `garenne turn interrupted|human-line` は、Claude Code の mod が、人の割り込みと人の送信を本体に知らせるためのもの(人が手で呼ぶものではない)。
- セッションの ID は、小文字の英字・数字と `.` `_` `-`(`human` は使えない)。
- `--to-role` は、その役(`desk`・`lead`・`implement`・`review`)を持つ、止まっていないセッションがちょうど1つのときだけ置く。無いか、2つ以上あれば断る(取り違えて置かないように。そのときは `--to` で ID を指す)。前の版の本体は、この頼みを読めずに断る。
- `inbox` は、返すことと済んだとすることを一度にする。返す途中で本体が落ちると、その知らせは済んだことになる。
- 呼び手のセッションは `GARENNE_SESSION_ID` で渡す(本体がセッションを起動するときに入れる)。無ければ人の CLI として受け、送り手は `human` になる。報告(`report`)と質問(`question`)は、ID が無ければ断る。これは宛て先を取り違えないための印で、偽りを防ぐものではない。
- 本体が動いていなければ、CLI が別のセッション(`setsid`)で立てる。ソケットは `$XDG_RUNTIME_DIR/garenne/core.sock`(無ければ `$XDG_STATE_HOME`、`~/.local/state` の下)。`GARENNE_CORE_SOCK` で変えられる。
- 記録は `$XDG_DATA_HOME/garenne/inbox/<セッション>.jsonl`(`GARENNE_DATA_DIR` で変えられる)。1行ずつ追記して同期し、途中で切れた最後の行は、次に読み直すときに切り詰める。本体は1台に1つで、データの置き場で鍵を取る(取れなければ、2つ目は断って終わる)。データの置き場とソケットの場所の両方を変えると、別の本体として動く(試験用など。知らせは混ざらない)。
- `inbox --peek` は、人(セッションの外の CLI と画面)と宛て先自身だけが使える。済んだことにはしない。
- まだ無いもの:人が画面で済ませる道。

### セッションを立てる

本体が、エージェントのセッションを PTY の持ち手の上に立てる。ID は本体が決め(`claude-<6 桁>`・`codex-<6 桁>`)、知らせを受ける仕掛けも本体が用意する。

```sh
garenne start claude --model sonnet -- "最初のプロンプト"   # ID を出す。--attach で、そのままつなぐ
garenne start codex --model gpt-6.2-sol --effort high --cwd ~/git/foo
garenne sessions                                          # ID・エージェント・役・様子(running・exited・gone)・作業フォルダ
garenne attach claude-k3x9q2
garenne stop claude-k3x9q2                                # 止める。止まったものをもう一度止めると、持ち手の一覧から外れる
```

### 役

セッションの役(窓口・リード・実装・レビュー)は、ふつうは立てるときに決まる。

```sh
garenne start claude                    # 役を指さずに人が立てたものは、動いている窓口がまだ無ければ窓口になる
garenne start codex --role implement    # 役を指す(desk・lead・implement・review)。none なら付けない
garenne start claude --role review      # レビューは Claude Code だけで、読むだけの道具(--tools Read,Grep,Glob)で立てる
```

- エージェントの中から立てたもの(リードが立てる実装など)は、指さなければ役を付けない。窓口は指せない(窓口は人が決める)。人か、エージェントの中からかは `GARENNE_SESSION_ID` で見分ける(取り違えを防ぐ印で、偽りは防がない)。
- 指した役が付かなかったとき(立ててすぐ終わった、前の版の本体など)は、セッションは立てたまま、CLI が知らせる。

人があとから付け直すこともできる(シェルのペインで立てたエージェントを組み込む、窓口を引き継ぐ、など)。画面では、一覧の行を右クリックして「役」から選ぶ。

```sh
garenne role claude-k3x9q2 desk        # 窓口にする。窓口は1つだけで、ほかのセッションが窓口なら、そちらから外れる
garenne role codex-8f2m1a lead         # lead(リード)・implement(実装)
garenne role codex-8f2m1a none         # 外す
```

- 窓口のセッションは、中から `garenne role` で、ほかのセッションのリード・実装を付け外しできる。窓口を付ける・外す・移すのは人だけ(エージェントが窓口を取り違えて動かさないように)。窓口でないセッションの中からは、役を変えられない。
- 役は `sessions.jsonl` に記録し、`garenne sessions` と画面の一覧に出る。セッションが止まると(シェルのペインのエージェントが終わったときも)外れる。
- 役を付けられるのは、持ち手で動いているセッションだけ。エージェントが自分で終わったものは、本体が持ち手の見張り(`garenne-pty watch`)で終わりを知った時点で役を外す(前の版の持ち手で見張れないときは、一覧を出すときに外す)。
- セッションの中(`GARENNE_SESSION_ID` のある呼び手)から役を変えられるのは、上の窓口の場合だけ。呼び手は `GARENNE_SESSION_ID` で見分ける。これも取り違えを防ぐための印で、偽りは防がない(エージェントが変数を外せば、人の頼みになる)。
- 前の版の本体が動いたままだと、役の頼みが読めないと断られる。本体を立て直す(`pkill -f "garenne serve"` のあと、CLI が立て直す)。
- 試作の限界:役は知らせの宛て先(`notify --to-role`)と、窓口の要約と、レビューの役の道具の縛りに使う。ワークフローにはまだ使っていない。

#### レビューの役

レビューの役のセッションは、読むだけの道具(Read・Grep・Glob)で動く(設計の文書の「6.」の「役ごとの起動の設定」。守りではなく、役の仕事を取り違えないための既定)。対話のレビューは Claude Code だけで、Codex には付けられない(シェルが無いと、知らせの中身を渡す道が無いので)。

```sh
garenne role claude-k3x9q2 review --relaunch   # シェルのペインで立てた Claude Code を、同じ会話のまま、読むだけの道具で立て直す
garenne role claude-k3x9q2 none --relaunch     # 外す。普段の道具で立て直す
```

- 道具の縛りは立てるときに決まるので、動いているセッションにレビューの役を付ける・外すには、立て直しが要る。`--relaunch` を付けずに頼むと、本体は立て直しが要ると答えて断る(人が確かめてから頼む)。立て直しは人だけが頼める(窓口のセッションからも頼めない)。
- 本体はラッパーに SIGUSR1 を送り、ラッパーは本物に SIGTERM を送って止める。本物が終わったら、ラッパーは本体から引数(mod・`--resume <会話の ID>`・道具の縛り)をもらい、同じ garenne の ID で立て直す。役は、立て直す引数を渡したときに付く。人の引数のうち、モデル・effort・設定・権限のモード・足したフォルダは引き継ぎ、最初のプロンプトや `--resume`・道具の指定は引き継がない。
- 待っている(idle)と分かっているときだけ立て直す。動いているあいだ(ターンの最中や、人の答えを待っているとき)と、状態が分からないときは断る。会話の ID が本体に届いていないもの、前の版のラッパーで立てたもの(SIGUSR1 を受けられない)も断る。本体に聞くあいだに人が Ctrl+C を押したりペインを閉じたりしたら、立て直さない。立て直しの途中(頼んでから、ラッパーが引数を取りに来るまで)は、ほかの役の付け替えも断る(30 秒たっても取りに来なければ、頼み直せる)。SIGUSR1 を送る前に、記録したラッパーの PID が届け出のときと同じプロセスかを、立った時刻(届け出のときに本体が読んだ値)で確かめる(PID が使い回されたほかのプロセスを終わらせないように)。立て直す引数を渡したら、止めたエージェントの状態を消す(新しいエージェントが idle を知らせるまで、次の立て直しは通らない)。
- 本体が立てたセッションは、まだ立て直せない。初めから `garenne start claude --role review` で立てる。読むだけで立てたものは、レビューの役を外すことも、ほかの役を付けることもできない(外すと mod がふつうの声かけをするが、`garenne inbox` を呼べないので。道具の縛りは役と別に `read_only` として記録する)。止めて立て直す。
- 人が `claude --resume <ID>` で立て直したときは、レビューの役を戻さない(道具を絞っていないので)。
- レビューの役は `garenne inbox` を呼べないので、mod が声かけの代わりに知らせの中身を渡す。中身は、本体からの知らせとして、出どころ(送り手・種類・時刻)を付け、本文の行すべてに `>` を付けた引用の形にする(人の言葉や、本体の文に見せかけられないように)。渡した文そのもののターンが始まってから(`turn.start`)、渡した分までを `garenne inbox --ack <通し番号>` で済ませる。前に渡した文のターンが始まらなかったとき(人が取り戻した、など)は、見ていない知らせまで済ませないよう、あとの文が始まっても済ませず、抜けたところから渡し直す(重複しうる)。済ませる頼みが失敗したら、その分をターンのあとに渡し直す。中身は `garenne inbox --peek --json --from <通し番号> --max-bytes <バイト数>` で、まだ渡していないところから1回に渡す分だけ読む(1件目がそれだけで上限を超えるときは、本文を切り、切ったことを本文に書く)(人の送信のうしろに積まれたまま終わっても、渡す前に mod が落ちても、知らせが既読で消えないように)。1回に渡すのは 10 万字までで、残りは、渡した文のターンが終わってから渡す(1件目が 10 万バイトを超えるときは、そこで切る)。
- 試作の限界:
  - 画面の「役」のメニューからは、まだレビューを選べない(立て直しを確かめる画面が無いので)。CLI で頼む。
  - 状態(idle)は mod が非同期で送るので、人が送った直後の、状態がまだ届いていないすきに頼むと、始まったばかりのターンを止めうる。会話は残り、同じ会話で立て直す。
  - 頼みは本体の中だけに持つ。止めたあとに本体が答えられない(立て直した、など)と、立て直さずに終わる。会話は残っているので、Claude Code が終わりに出す `claude --resume <ID>` で続けられる(人が立てた resume なので、役は戻らない)。

- Claude Code には、同梱の mod を `--plugin-dir` で入れる。Codex には、`garenne codex args` と同じ hook と信頼の印、`shell_environment_policy.set.GARENNE_SESSION_ID` を渡す。
- 子の環境は、`garenne start` を呼んだ人の環境から、認証の変数(`ANTHROPIC_API_KEY`・`CLAUDE_CODE_OAUTH_TOKEN`・`OPENAI_API_KEY` など)と、親のエージェントの印(`CLAUDECODE`・`CODEX_SANDBOX*` など)を外して組み立てる(サブスクリプションで動かす。エージェントの中から立てても入れ子にしない)。`GARENNE_SESSION_ID`・`GARENNE_BIN`・本体のソケットとデータの置き場を入れ、`garenne` だけを置いたフォルダ(`<データの置き場>/bin`)を `PATH` の先頭に置く(相対の項目は外す)。
- 立てたセッションは `$XDG_DATA_HOME/garenne/sessions.jsonl` に記録する。持ち手は本体の環境の `GARENNE_PTY_SOCK`(無ければ既定の場所)のものを使い、無ければ立てる。
- 持ち手は `GARENNE_PTY_BIN`、無ければ本体の隣、無ければ `PATH` から探す。mod は `GARENNE_CLAUDE_MOD`、無ければ `share/garenne/mods/`(Nix のパッケージ)、無ければリポジトリの `mods/` から探す。`nix build .#garenne` は、本体と持ち手と mod を一緒に入れる。
- 試作の限界:
  - プロファイル(重さの段階からエージェントとモデルを決める)はまだ無い。エージェントとモデルは引数で渡す。
  - 設定ファイルの `apiKeyHelper` などから API キーを拾わないかを、立てる前に確かめることはまだしない。
  - 画面は、本体が立てたセッションをまだ出さない(`garenne attach` でつなぐ)。
  - 持ち手が立ててから記録するまでのあいだに本体が落ちると、そのセッションは記録に残らない(`garenne-pty list` で見て、`garenne-pty kill` で止める)。
  - 口の版が変わる更新のあとは、前の版の `garenne` を指したまま動いているセッションから本体を呼べない。立て直す。
  - `claude` と `codex` は、`garenne start` を呼んだ人の `PATH` から探す(使う人の版と設定で動かすため。Nix のパッケージはどちらも持たない)。本体のソケットは自分のユーザーにしか開かないので、同じユーザーのプログラムが好きなものを立てられるのは、持ち手と同じ。
  - Codex は、本体と同じ `CODEX_HOME` でしか立てない(声かけは本体の環境で `codex queue` を呼んで積むため)。

### シェルのペインで立てたエージェント

画面のシェルのペインで人が `claude` や `codex` と打っても、garenne につながる。画面はシェルを立てる前に `garenne shell-setup` を呼び、`claude`・`codex` のラッパー(`<データの置き場>/wrap/bin`)を `PATH` の先頭に置く。zsh では `ZDOTDIR` を差し替え、ユーザーの `.zshenv` を読んだうえで、最初のプロンプトの前にラッパーのフォルダを `PATH` の先頭に戻す(`.zshrc` などが `PATH` を並べ直しても、ラッパーが先に来るように)。

- ラッパー(`garenne wrap <claude|codex> <引数…>`)は、本体に届け出て、セッションの ID と状態の印をもらう。`garenne-pty` は、シェルのセッション(子に渡した `GARENNE_PTY_SESSION`)に印を付ける。ラッパーは本物を、garenne の mod(Claude Code)や hook(Codex)を付けて立て、`GARENNE_SESSION_ID`・`GARENNE_STATUS_TOKEN`・`GARENNE_AGENT` を渡す。`garenne sessions` と画面の一覧に、ほかのセッションと同じく出る。
- 本物が終わったら、ラッパーが本体に知らせ、シェルのセッションから印と状態を外す。終了コードは本物のものを返す。
- resume で立て直したとき(`claude --resume <ID>`・`claude -r <ID>`・`codex resume <ID>`)は、その会話を最後に持っていた、終わったセッションの ID を引き継ぐ。済んでいない知らせは ID ごとに記録にあるので、そのまま届く(mod や hook が、立ち上がったときに声をかけ直す)。エージェントが終わって外れた役も戻す(窓口は、いまほかに窓口が無いときだけ。人が外した・付け替えた役は戻さない)。引き継いだら、ラッパーが「garenne: 前の <ID> を引き継いだ、役 <役>」と出す。
  - 会話の ID は、Claude Code は mod が会話の始まるたびに(`classic.SessionStart`。`/clear` のあとも)`garenne conversation <ID>` で本体に送り、Codex は SessionStart の hook が届け出るスレッドを使う。
  - 選ぶ画面を開く形(`claude --resume` だけ、`claude --continue`、`codex resume --last`)は、どの会話か分からないので、新しい ID にする。動いているセッションの会話を、ほかのペインで resume したときも、新しい ID にする。
  - 引き継ぐのは、止まったものと、ラッパーがいなくなったシェルのペインのものだけ。本体が立てて(`garenne start`)自分で終わったものは、持ち手にセッションが残るので、`garenne stop` で止めてから resume する。
  - 立て直したエージェントは、前の割り込みの待ちを受け継がない。
- garenne のペインの外(`GARENNE_PTY_SESSION` が無い)では、本物をそのまま立てる。garenne が立てたエージェントの中(`GARENNE_AGENT` がある。Bash から呼ぶ `claude -p` など)では、ID をもらわず、外のエージェントの `GARENNE_SESSION_ID` と `GARENNE_STATUS_TOKEN` を外して本物に渡す。本体に届け出られなければ、知らせを出して本物をそのまま立てる。
- 人が端末で使うもの(標準入力と標準出力が端末で、その端末がシェルのペインのもの)だけをつなぐ。`garenne-pty` は子に、セッションの端末の名前(`GARENNE_PTY_TTY`)も渡す。tmux などで別の端末に移ったものはつながない。版や使い方を見る(`--version`・`--help`)、1回で終わる実行(`claude -p`・`codex exec`)、ログインや設定(`claude mcp`・`codex login` など)もつながない。Codex の設定(`config.toml`)にユーザー自身の hook があれば、つながない(garenne の hook を `-c` で渡すと、同じ出来事の hook と信頼の記録を置き換えてしまうので)。
- ラッパーの台本は、garenne が見つからなければ(更新で古い版を消した、など)、ラッパーのフォルダを `PATH` から外して本物を立てる。
- 終わったシェルのペインのエージェントは、画面の一覧に出さない(済んでいない知らせが残るものは出す)。`garenne sessions` は状態の印を出さない。
- 認証の変数は外さない(人が自分のシェルで立てるものなので)。
- 本体は、シェルのペインのエージェントを止めない(`garenne stop` は断る。止めるとシェルごと止まるので)。ペインで止める。`garenne attach` も断る(シェルの持ち手に二重につながないように)。画面の一覧で選ぶと、そのシェルのペインに移る。
- 1つのシェルのペインで garenne につながるエージェントは1つだけ(状態の印は持ち手のセッションに1つ)。動いているあいだに同じペインでもう1つ立てると、2つ目は知らせを出して、つながずに本物をそのまま立てる。終わったときは、自分の付けた印だけを外す。
- Codex は、本体と同じ `CODEX_HOME` のときだけつなぐ(声かけは本体の環境で `codex queue` を呼んで積むため)。
- 端末からのシグナル(Ctrl+C など)は本物が自分で受け、ラッパーは本物が終わるのを見届けるまで残る。ほかのプロセスがラッパーに送ったシグナル(SIGINT・SIGQUIT・SIGHUP・SIGTERM)は本物に回す。
- 本体と、本体が立てるエージェントには、ラッパーの印(`GARENNE_WRAP_DIR`・`GARENNE_PTY_SESSION`)を受け継がせず、`PATH` からラッパーのフォルダを外す(ペインで `garenne start` を呼んでも、本体の `codex queue` も、ラッパーを通らない)。
- 本体や持ち手が答えないときは待ち続けない(届け出は 10 秒、終わりの知らせは 3 秒まで)。ラッパーが殺されて(`kill -9` など)印が残っても、次に一覧を出すときか、同じペインの次の届け出で、ラッパーがもういないことを確かめて片付ける。
- 試作の限界:この版より前の `garenne-pty` が動いたままだと、シェルに `GARENNE_PTY_SESSION` が渡らないので、ラッパーはつながずに本物を立てる(持ち手を立て直すと、つながる)。ラッパーを通らずに立てたもの(絶対パスで呼んだもの)は見つけない。zsh のほかのシェルは、`PATH` の先頭に置くだけ(rc が並べ直すと、本物が先に来る)。

### エージェントの状態

hook が、エージェントの状態(動いている・承認や答えを待っている など)を `garenne status` で `garenne-pty` に送る。`garenne-pty` は最新の状態を持ち、`garenne sessions` と画面の一覧に出る。

```sh
garenne status working --msg "テストを流している"
garenne status blocked --kind permission --msg "rm -rf build を流したい"   # kind は permission・question・auth
garenne status idle | done | error | clear
```

- 状態の形は、ターミナルの Program Status(OSC 7501)にそろえる。`msg`・`title` は1行に詰め、200 文字で切る。
- 本体がセッションを立てるとき、`garenne-pty` が子に `GARENNE_PTY_SOCK`(`garenne-pty` のソケット)と `GARENNE_STATUS_TOKEN`(セッションごとの印)を渡す。`garenne status` は印を添えてソケットに送り、`garenne-pty` は印からセッションを引く。PTY には書かない(エージェントの TUI の出力と入り混じらないように)。
- garenne のセッションの外や、送れないときは、何もせずに 0 で終わる。引数が違っても 0 で終わる(hook の失敗でエージェントを止めないように)。
- 子が終わったら、終了コードで `done` か `error` にする(`garenne stop` で止めたものは `done`)。
- Claude Code は mod が送る:立ち上がりで `idle`、ターンの始まりで `working`、人に承認を問うとき(`classic.PermissionRequest`。auto モードの分類器が決めるものは来ない)で `blocked permission`(説明は「Bash: <コマンドの1行目>」など)、問いの道具(AskUserQuestion)で `blocked question`、問うた道具が全部動き終わったら `working`、ターンの終わりで `idle`。変わったときだけ送る。`tool.call`・`tool.run` の hook は使わない(道具に当たる hook があると、WebFetch や WebSearch が裏に回れなくなるので)。
- Codex は hook が送る(`garenne codex hook <出来事>`。SessionStart と同じく、セッションごとの `-c` と信頼の印で渡す):`UserPromptSubmit` で `working`、`PermissionRequest` で `blocked permission`、`PostToolUse` で `working`、`Stop` と `Interrupt`(人の割り込み)で `idle`。hook は何も出力しない(`PermissionRequest` の出力は、承認の答えとして読まれるので)。
- 試作の限界:
  - 承認されてから道具が動き終わるまでは、`blocked` のまま(承認の直後に当たる出来事が無いので)。
  - Claude Code の承認の問いは、道具ごとの数で見る(`classic.PermissionRequest` は呼び出しの ID を持たないので)。sandbox がネットワークの許可を問う画面は `PermissionRequest` に来ないので、`blocked` にならない。
  - Codex の hook は1回ずつ別のプロセスで、問いを数える場所を持たない。承認を待っているあいだに並べて動いていた別の道具が終わると、`working` に戻る。ほかの Stop の hook がターンを続けさせると、続きのあいだ `idle` と出る。ほかの `UserPromptSubmit` の hook がプロンプトを断ると、`working` が残る。Codex の sandbox(`workspace-write`)の中からは、声かけのとおり `garenne inbox` を呼ぶと、本体のソケットにつなぐのに承認が要る(承認の hook や自動の判断が許さない設定では、知らせを読むたびに人の承認が要る)。

### 画面用の口

画面は、CLI の口と別のソケットにつなぐ。

- 場所は、本体のソケットと同じフォルダで、名前の `.sock` の前に `-screen` を足したもの(既定の `core.sock` なら `core-screen.sock`)。`GARENNE_SCREEN_SOCK` で変えられる。
- 画面用の口で待てなくても(パスが長すぎる、など)、本体は CLI の口だけで動き続ける(理由は本体の記録に出る)。
- 中身は JSON の1行ずつ。型は `crates/garenne/src/screen.rs` の Rust の型で決め、そこから書き出した JSON Schema を `schema/screen.json` に置く。画面の Swift の型(`app/Sources/Garenne/ScreenProtocol.swift`)は、その Schema から書き出す(外の道具を使わず、この口の Schema に出てくる形だけを扱う小さな書き出し `crates/garenne/src/screen/swift.rs` で)。
  - 型を変えたら `GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema` で書き出し直す。書き出し忘れは試験で落ちる(`nix flake check` でも)。
- 1つのつなぎで、頼みを何度でも送れる。頼みには呼び手が番号(`id`)を付け、本体は同じ番号の `{"t":"reply",…}` で答える。答えの順は、頼みの順と限らない(立てるのは時間がかかるので)。
- 頼みは次のとおり。
  - `describe`:口の版の幅(`revision`・`min_revision`)と Schema を返す。`hello` の前でも答える。
  - `hello`:使う版を伝える。幅の外なら断る。ほかの頼みは、これが通ってから。
  - `subscribe`:一覧の全体を `{"t":"snapshot","sessions":[…]}` で流し始める。
    - 一覧の形は `garenne sessions --json` と同じで、済んでいない知らせの数は `status` に入る。
    - 最初の1つは今の一覧。あとは、持ち手での様子・エージェントの状態・役・知らせが変わるたびに流す(続けて変わったものは 20ms 待ってまとめる。前に流したものと同じなら流さない)。
    - 知らせが来ないものもある。ラッパーが殺されたシェルのペインのエージェントや、見張りを知らない前の版の持ち手のセッションのこと。これらのために、5 秒おきにも作り直す。
  - `start`・`stop`・`set_role`・`peek`:CLI の `start`・`stop`・`role`・`inbox --peek` と同じ。この口からの頼みは、人の頼みとして扱う。

### Codex のキュー

Codex のセッションに知らせが届くと、本体が `codex queue` で決まった文面の声かけを Codex 自身のキューに積む。Codex は空いてから取り出し、割り込みで終わったターンのあとは、人の次の1行まで取り出さない。積む先(Codex のスレッドの ID)は、Codex の SessionStart の hook が本体に届け出る。

```sh
# 引数は空白や引用符を含むので、1行ずつ配列に読んで渡す(bash の例)
export GARENNE_SESSION_ID=impl-a   # 先に決める(garenne codex args がこの ID も渡す)
out=$(garenne codex args) || exit 1        # 失敗したら、hook の無いまま立てない
mapfile -t args <<< "$out"
codex "${args[@]}" "最初のプロンプト"
```

- `garenne codex args` は、Codex に渡す引数を1行に1つずつ出す(`-c` で SessionStart の hook と、その信頼の印 `hooks.state`)。hook はセッションごとの設定だけで渡し、全体の設定には入れない。Codex 0.172.0 は信頼の登録の無い hook を動かさないので、garenne の hook の印だけを渡す(`--dangerously-bypass-hook-trust` のような、全部の hook を信頼する道は使わない)。
- hook(`garenne codex session-start`)は、`GARENNE_SESSION_ID` が無ければ何もしない。失敗しても Codex を止めないよう、いつも 0 で終わる。
- SessionStart は、Codex が立ち上がったときではなく、最初のターンが始まるときに走る。最初のプロンプトを渡さずに立てたセッションは、人が1行送るまで届け出ない(それまでの知らせは記録にあり、届け出たときに積む)。
- resume で立て直したときも hook が届け出直し、済んでいない知らせがあれば積み直す。
- 窓口(役が `desk` のセッション)には、声かけを積まない(打ち込んだ文は、LLM には人の言葉として届くので)。代わりに、人が送ったときの `UserPromptSubmit` の hook が、本体が作った要約(Claude Code の mod と同じもの。本文は入れない)を `additionalContext` で添える。添えるのは、前に添えたあと新しく届いた知らせがあるときだけで、どこまで添えたかは本体が持つ(hook が要約を出せたあとで本体に返す。出す前に期限が切れたら、次の送信で添え直す。本体を立て直すと、もう一度添える)。窓口から外れたとき(ほかのセッションに窓口が移ったときも)に済んでいない知らせがあれば、すぐ積む。積むのをやり直す前にも窓口かを確かめ、窓口になっていれば積まない。
- 声かけを積むのは、読まれていない知らせが無い状態から届いたときと、届け出たときだけ(まとめて届いた知らせは、1回の `garenne inbox` で読める)。
- 本体は、自分の環境で `codex` を探して呼ぶ(`GARENNE_CODEX_BIN`、無ければ本体の `PATH`。npm 版の Codex なら `node` も本体の `PATH` に要る)。`CODEX_HOME` も本体の環境のまま。hook が届け出るのはスレッドの ID だけ(頼みの中身で、本体が好きなプログラムを起動しないように)。本体と Codex は、同じ環境から立てる。garenne の Nix のパッケージは `codex` を持たない(使う人の Codex の版と設定で動かすため)。
- Codex への声かけの文面には、本体が決めたセッションの ID と、この本体のソケットとデータの置き場、本体の `garenne` の絶対パスを入れる(``GARENNE_SESSION_ID=impl-a GARENNE_CORE_SOCK=… GARENNE_DATA_DIR=… '/…/garenne' inbox``)。Codex がシェルの環境を `include_only` などで絞っても、ログインシェルで `PATH` を作り直しても、声かけを出した本体の知らせを読めるように。
- 積むのに失敗したら(`codex queue` の失敗や期限切れ)、間を置いて3回までやり直し、それでも駄目なら次の知らせで積み直す。
- `garenne codex args` は、`GARENNE_SESSION_ID` があれば `-c shell_environment_policy.set.GARENNE_SESSION_ID=…` も出す(Codex がシェルの環境を絞っても、`garenne inbox` が自分の ID で呼べるように)。
- 試作の限界:resume で届け出直したときに積み直すのは1件だけ。そのターンが割り込みで終わると、知らせは記録に残るだけになる(画面に出す道は、画面をつなぐ PR で足す)。届け出たスレッドは、セッションが終わっても消さない(本体がセッションの始まりと終わりを持つようになってから片付ける)。同じセッションの ID を別のエージェントで使い回さない。

### Claude Code の mod(`mods/garenne-claude`)

garenne のセッションの Claude Code に `--plugin-dir` で入れる。`garenne inbox --follow` で知らせが届いたことを知り、次のどれにも当たらないときに1回だけ、決まった文面の声かけ(「本体から知らせが届いた。`garenne inbox` で読む。」)を渡す。知らせの本文は渡さない。

- ターンが動いている(主のループだけを見る)
- 人が割り込んだ(Esc、承認を断る)あとで、人の次の1行がまだ来ていない(この待ちは本体が持つ)
- 入力欄に人の下書きがある(3 秒おきに読み直す)

```sh
GARENNE_SESSION_ID=lead claude --plugin-dir ~/git/garenne/mods/garenne-claude
```

窓口(役が `desk` のセッション)には、声かけを渡さない。打ち込んだ文は LLM には人の言葉として届き、ほかのセッションの報告を人の承認と取り違えるおそれがあるため。代わりに、人が次に送ったときに、本体が作った要約を、人の送信の横に添える(モデルだけが読み、人の送信の文は変えない)。

- 要約は `garenne inbox --summary` が出す。送り手・種類・件数だけで、本文は入れない(例:「済んでいない知らせが 3 件ある(impl-a から report 2 件、lead から question 1 件)。本文は `garenne inbox` で読む。」)。送り手の ID と種類は使える字が決まっているので、ほかのセッションが文を差し込めない。済んだことにはしない。
- 添えるのは、前に添えたあと新しく届いた知らせがあるときだけ(同じ要約を毎回は添えない。`/clear` のあとは添え直す)。スラッシュコマンドには添えない。
- 窓口かどうかは、声をかける直前と、人が送ったときに本体に聞く(窓口から外れたあとは、済んでいない知らせに声をかける。窓口のあいだに、空いていて声かけを見送った知らせには、次に届くまで声をかけない)。
- `--summary` を知らない前の版の本体では、窓口にも前のとおり声をかける。ほかの理由で聞けないときは、窓口に打ち込まないよう、声をかけずに 10 秒おいて聞き直す。
- 窓口に最初の知らせが届いた直後に人が送ると、mod が届いたことを知る前で、要約がその次の送信に回ることがある。
- Codex の窓口も同じ(下の Codex の節)。

- `GARENNE_SESSION_ID` が無ければ何もしない(全体に入ってしまっても動かない)。`garenne` は `PATH` から探す(`GARENNE_BIN` で変えられる)。エージェントが `garenne inbox` を呼べるよう、セッションの `PATH` にも入れておく。
- 立ち上がったとき、`/clear` のあと、`inbox --follow` を立て直したとき、割り込みの待ちが解けたときは、まだ読まれていない知らせに声をかけ直す(同じ知らせに重ねてかけることがある。そのターンは inbox に読むものが無いと分かって終わる)。
- 試作の限界:主のターンの最中に mod を読み込み直すと、そのターンの最中かどうかが分からないまま声かけを積むことがある(`$.prompt.submit` はセッションが空いてから入るので、ターンには割り込まない)。
- 割り込みの待ちを解くのは、このセッションへの人の送信(入力欄の Enter、スマホやウェブからの送信)だけ。巻き戻し(rewind)は割り込みに数えない。
- 声かけをほかの plugin に捨てられたら、10 秒おいて試し直す。本体への `turn` の知らせが届かなかったら、`inbox --follow` を立て直したときに知らせ直す。
- 試験は `claude plugin test mods/garenne-claude`。Claude Code の版(2.1.337)の試験の道具で流すので、Nix の検査には入れていない(nixpkgs の Claude Code の版が mod の API の版と合うとは限らないため)。

## 画面(試作)

`app/` は SwiftUI の画面。左に、ワークスペースと、本体が立てたセッションを並べる。右は、分割で区切ったペインで、ペインごとにターミナルを1枚出す(libghostty)。

- **ペイン:** ⌘D で右に、⌘⇧D で下に分け、新しい側にシェルを開く。間のすき間を引くと比率が変わる。⌘W でペインを閉じる(シェルは止まり、セッションは本体の中で動き続ける)。シェルが終われば(Ctrl+D など)、そのペインはすぐ閉じる(持ち手の一覧で、そのシェルが終わったと確かめられたときだけ。持ち手が止まった・つなげないときは、案内を読めるよう閉じずに待つ。Ghostty はコマンドを login 越しに立てるので、子の終了コードでは見分けない)。ワークスペースの最後のペインが閉じたら、ワークスペースごと閉じる(最後のワークスペースなら、新しいシェルを開く)。⌘] / ⌘[ で次・前のペインへ移る。ペインにタブと見出しは無い。ペインは角の丸い枠で囲み、すき間を取って並べる(2枚以上あるときは、手前のペインを枠の色で示す)。窓の角に面したペインの角は、窓の角と同心に丸める(窓の丸みは、macOS 26 の窓を撮って測った 28 点。フル画面でも丸いまま)。枠の内側には、ターミナルの背景の色で 4 点の余白を取る(さらに内側の余白は、Ghostty の設定の `window-padding-x`・`window-padding-y` で決まる)。
- **ワークスペース:** ペインの並べ方の組に名前を付けて持ち、左の上の段か ⌘1〜⌘9 で切り替える(⌘N で新しく作る。右クリックで名前を変える・閉じる)。裏のワークスペースのターミナルも、つないだまま残る。並べ方は `$XDG_STATE_HOME/garenne/screen/layout.json` に保ち、開き直すと戻す。
- **開く:** 一覧でセッションを選ぶと、手前がセッションのペインなら中身を入れ替え、シェルのペインなら、シェルを残して右に分けて開く。どこかのペインにもう開いていれば、そのワークスペースとペインへ移る(同じセッションを2枚のターミナルでつながない)。
- **画面のシェル:** PTY の持ち手のセッション(`garenne-pty open --id-file $XDG_STATE_HOME/garenne/screen/terminal.id -- $SHELL -l`。2つ目からは `terminal-<キー>.id`)。画面を閉じても生き残り、開き直すと同じセッションにつなぎ直す。
- **本体が立てたセッション:** 本体の画面用の口につなぎ、一覧を押し出しで受け取る(CLI を1秒おきに呼ばない)。様子(running・exited など)、エージェントの状態(動いている・承認を待っている など。説明も行に出す)、済んでいない知らせの数、割り込みのあとの待ちを出す。選ぶと `garenne attach <ID>` でつなぐ。選び替えてもセッションは生き残る。
  - 口の場所は `garenne screen-socket` で聞く(本体が止まっていれば、ここで立つ)。
  - 型は、口の Schema から書き出した `app/Sources/Garenne/ScreenProtocol.swift`(手で直さない。書き出し直し方は「画面用の口」)。
  - 本体につなげないあいだは、前の一覧を残し、`garenne-pty list` を2秒おきに呼んで、動いているかとエージェントの状態だけを直す(知らせは出さない)。つなぎ直しは1秒から10秒まで間を延ばしながら続ける。
- **知らせ:** ペインに開いたセッションに済んでいない知らせがあれば、ターミナルの上に出す(口の `peek`。知らせの状態が変わったときだけ読み直す。見せるだけで、済んだことにはしない。済ませるのはエージェント)。声かけが届かずに残っている知らせに、人が気づけるようにするため。
- **立てる・止める:** ツールバーの「+」で Claude Code か Codex をホームのフォルダで立てる。一覧の右クリックで止める。
- `garenne` は `GARENNE_BIN`、無ければ `PATH`、無ければリポジトリの `result/bin` から探す(`garenne-pty` も同じく `GARENNE_PTY`)。
- 字や色は Ghostty の設定(`~/.config/ghostty/config`)をそのまま読む。
- 最小の幅は、分割ビューの全体ではなく右の列に付ける(全体に付けると、サイドバーの出し入れが引っかかる)。
- 選んだときに動いていないセッションにはつながず、知らせだけを見せる。つないだあとは、セッションが終わっても出力を残し(終わった理由を読めるように)、キーを押すとペインを閉じる。止めたのに知らせが残るものは、右クリックで画面の一覧から外せる(記録は残る)。
- 画面は `GARENNE_SESSION_ID` を外して動く(エージェントのシェルから立てても、その ID で本体に頼まない)。
- 試作の限界:立てるときのフォルダとモデルは選べない(CLI の `garenne start` を使う)。

画面は Xcode(macOS 26 の SDK)でビルドするので、Nix の純粋なビルドにはしていない。

```sh
xcodebuild -downloadComponent MetalToolchain   # 初めてのときだけ(libghostty のシェーダーに要る)
scripts/ghosttykit.sh                          # 固定した版の Ghostty から GhosttyKit を作り、app/Frameworks に置く
nix build .#garenne                            # 本体と持ち手(result/bin/garenne・garenne-pty)
cd app && swift run
```

- 持ち手は、`GARENNE_PTY` で指した場所、無ければ `PATH`、無ければこのリポジトリの `result/bin/garenne-pty` から探す。見つからなければ、ターミナルに案内を出す。
- テーマ・シェルの統合・terminfo は、libghostty と同じ固定した版のビルドのリソースを使う(`scripts/ghosttykit.sh` が `$XDG_DATA_HOME/garenne/ghostty/v1.4.0/share` に置く。`GHOSTTY_RESOURCES_DIR` で変えられる)。Ghostty の設定の `initial-command` は効かない(いつも持ち手につなぐ)。
- 持ち手との口の版が変わったあとは、前の版の持ち手を止めてから起動する(`pkill -f "garenne-pty serve"`。中のセッションも終わる)。つなげないときは、エラーをウィンドウに出し、キーを押すまで閉じない。
- 試作の限界:覚えたセッションが、つなぐ直前に終わったときは、新しく立てずにすぐ終わる(開き直せば新しく立つ)。画面を2つ起動すると、同じセッションに2つつなぐ。ウィンドウは1枚だけ。設定の再読み込み・クリップボードの確かめの画面はまだ無い。Ghostty が確かめを求める貼り付け(複数行など)は、中身を見せて確かめる。プログラムからの読み取り(OSC 52 など)は、利用者の設定にかかわらず断る。クリップボードは text/plain だけ。IME で組み立て中に、確定と移動を兼ねるキー(韓国語の IME の右矢印など)を押したときの確定の扱いは、Ghostty ほど細かくない。

## PTY の持ち手(試作)

`garenne-pty` は、エージェントの PTY を、画面や本体とは別の長く生きるプロセスで持つ。画面を閉じても、セッションは死なない。

```sh
nix run github:shiroinock/garenne#garenne-pty -- spawn -- htop   # 立てて ID を出す(例:mfx2k1q8-1)
garenne-pty list                       # セッションの一覧(JSON)
garenne-pty watch                      # 一覧を見張り、変わるたびに全体を JSON の1行で出す
garenne-pty attach mfx2k1q8-1          # ID でつなぐ
garenne-pty kill mfx2k1q8-1            # 止める。止まったものは一覧から外す
garenne-pty open --id-file ~/.local/state/my.id -- zsh   # ファイルの ID が生きていればつなぎ、無ければ立てて ID を書く
```

- `watch` は、最初に今の一覧を、そのあとはセッションが増えた・終わった・外れた・状態や印が変わった・つなぐ数が変わったときに、一覧の全体を流す(差分ではないので、取りこぼしても次の1行で揃う)。続けて変わったものは 20 ミリ秒待って1行にまとめる。各行の `generation` は、持ち手の中で一覧が変わった回数。`spawn`・`kill`・印の付け外し・`list` の答えにも、答えた時点の世代が付く(見張りの写しがその世代に追いついていれば、その頼みの結果が入っている)。本体と画面が、一覧を何度も引き直さずに済むようにするためのもの。前の版の持ち手は `watch` を知らずに断る(口の版は上げていない)。呼び手が送る側を閉じると、見張りも終わる。`garenne-pty watch | head -n 1` のように読み手が先に閉じても、CLI が気付くのは次に一覧が変わって書こうとしたとき。
- セッションに名前は無い。ID は「持ち手を立てた時刻-通し番号」で、持ち手を立て直しても使い回されない。どのセッションが何のものかは、ID を覚えた側(本体、試作では画面)が持つ。

- 持ち手が動いていなければ、`spawn` と `open` が別のセッション(`setsid`)で立てる。呼んだ端末を閉じても、持ち手は残る。
- ソケットは `$XDG_RUNTIME_DIR/garenne/pty.sock`(無ければ `$XDG_STATE_HOME/garenne/pty.sock`、`~/.local/state/garenne/pty.sock`)。`GARENNE_PTY_SOCK` で変えられる。持ち手の記録はソケットの名前に `.log` を足したもの(`pty.sock.log`)。
- つなぎ直すと、最近の出力(1 MiB まで)を流し直し、前のプロセスに SIGWINCH を送って描き直させる。
- 口には版がある。持ち手と呼び手の版が合わなければ、持ち手が断る。
- `attach`・`open` は、セッションの終了コードで終わる(シグナルで終わったら 128+シグナル)。持ち手を失ったときなど、garenne-pty 自身が失敗したら 125(`env`・`timeout` と同じ。セッションの終了コードと見分けられるように)、自分が SIGTERM・SIGHUP で止められたら 128+シグナルで終わる(セッションは生きている)。
- 試作の限界:子が終わったあとも PTY を開いたままの孫がいると、その孫が閉じるまで、持ち手の読み取りのスレッドが残る。`kill` は子と子の組に SIGHUP を送り、3 秒たっても子が回収されていなければ SIGKILL を送るが、子が終わったあとに残った SIGHUP を無視する孫までは止めない(回収済みの番号は使い回されうるので、送らない)。子が入力を読まず出力もしないまま、入力の待ち行列が満ちたところで呼び手が切れると、子が動き出すまで、その呼び手が `attached` に数えられたままになる。終わったセッションは、新しい 16 個だけ残す。
