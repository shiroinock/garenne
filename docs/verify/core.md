# 本体・持ち手・CLI を動かして確かめる

`crates/` を変えたときの手順。人が使っている garenne に触らないよう、別の置き場に本体を立てて確かめる。用意と後始末は `scripts/verify.sh` がする。

## 1. 用意する

```sh
nix develop -c cargo build
scripts/verify.sh new        # 置き場を作り、場所を出す(garenne の管理下。/tmp には作らない)
```

置き場の `env.sh` を読むと、garenne の CLI・本体・持ち手が、どれもこのチェックアウトの `target/debug` のものになり、データもソケットも置き場の中に入る。`claude` と `codex` は、待つだけの偽物になる。

環境変数はシェルが変わると消えるので、**コマンドを流すたびに、最初に `. <置き場>/env.sh` を読む**。garenne の中のシェルには人の garenne を指す変数が初めから入っているので、読まずに流すと人の本体に頼んでしまう。`garenne` は `$GARENNE_BIN`、持ち手は `$GARENNE_PTY` と書いて呼ぶ(`PATH` の `garenne` は、人のもの)。

## 2. 確かめる

どの変更でも、次を見る。

1. `$GARENNE_BIN sessions` で本体が立ち、一覧が空で終わる。人のセッションが出たら、`env.sh` を読んでいない。何も頼まずにやり直す。
2. `$GARENNE_BIN asks`・`$GARENNE_BIN workflow check`・`$GARENNE_BIN policy check` が、エラー無しで終わる。
3. 偽物のセッションを立てると一覧に出て、知らせが届く。

   ```sh
   a=$($GARENNE_BIN start claude --role desk --cwd "$G/work" hi)
   $GARENNE_BIN notify --to "$a" "メモ"
   $GARENNE_BIN sessions
   $GARENNE_BIN inbox --peek --session "$a"
   ```

4. 本体だけを止めて立て直しても、同じセッションと知らせが残っている。

   ```sh
   kill $(lsof -t "$G/core.sock"); sleep 1
   $GARENNE_BIN sessions
   $GARENNE_BIN inbox --peek --session <3 で立てた ID>
   ```

5. マージに関わる変更なら、試しの GitHub(`crates/garenne/tests/core/flows.rs` の `fake_github` と同じ形の偽の `gh`)で、人がよいと言わないままマージされる道が無いかを、答え方・操作・順を変えて探す。
   - **本物のリポジトリの設定を書き換えない。** 設定(送り先など)は、どの worktree でも共用なので、1つの間違いが全員に効く。台本の頭で `set -eu` とし、`cd "$G"` で作業フォルダの外に出てから流す。場所の変数は `git -C "${slot:?}"` のように書き、空なら止める(空の `git -C ""` は、いまいるフォルダに効く)。`remote set-url`・`git config`・`commit`・`push` の前に、`git -C "${slot:?}" rev-parse --show-toplevel` が `$G` の中なのを確かめる。
   - 任せる範囲の表と `merge.toml` をどう決めても、メインエージェントとタスクリードだけでは決められない。

**変更に関わるものだけを答えに入れる**(ほかに気付いたことは `noticed` で入れる)。「確かめられなかった」が1つでもあると、段は止まる。下で確かめられないとしているものも、変更に関わらなければ答えに入れない。

加えて、変更に関わるコマンドを、ふつうの場合と断られる場合の両方で動かし、出る文と終了コードを見る。変更の目的に書いてあることが、実際にそうなるかを見る。`cargo test` は流さない(検査の段と CI が流すので。変更前後で流すと、何分も延びる)。

目的に書いていないことが期待と違い、変更の前からの動きかを差分で決められないときは、変更前のものを別の場所でビルドして比べる(30 秒ほど)。

```sh
b="$G/base"; mkdir "$b"      # env.sh を読んだうえで流す
git archive <比べる元の commit> | tar -x -C "$b"
nix develop -c cargo build --manifest-path "$b/Cargo.toml" --target-dir "$b/target"
```

できた `$b/target/debug/garenne` を、`env.sh` を読んだうえで流す。本体も変更前のものが要るときだけ、置き場をもう1つ作る(`$b/scripts/verify.sh new`)。ビルドは置き場の中なので、消さなくてよい。

- タスクやワークフローに関わるなら、`$G/repo` に小さな git のリポジトリを作って使う(下の「止まったワークフローを作る」)。このリポジトリや、人のリポジトリではタスクを立てない。
- `review` と `verify` の段は、偽物では失敗する。答えが要るなら、`$G/bin/claude` を、決まった答えを返すものに書き換える(書き方の例は `crates/garenne/tests/core/flows.rs` の `answer_review` と `answer_verify`)。本物の `claude`・`codex` でしか見られないことは、確かめられなかったとする。
- GitHub に書くもの(PR を作る・マージする)は動かさない。確かめられなかったとする。
- origin の要るリポジトリを作るときは、手元に `git init --bare` したものを origin にする。置き場の git は、人の認証とキーチェーンを使わず、手元のリポジトリとしかやり取りしない(`https` や `ssh` の origin は断る)。`env.sh` を外したり、この設定を上書きしたりしない(人の画面に、キーチェーンのダイアログが出る)。GitHub の URL が要るときは、`git config url.<手元のリポジトリ>.insteadOf <URL>` で手元に向ける。`gh` も、いつも失敗する偽物になっている。

### 仕事の振り分け(プロファイル・枠)

エージェントの選び方を変えたときは、`crates/garenne/profiles/pace.toml` を置き場の `profiles.toml` に写し、次を見る。どれに渡したかと、わけは `garenne task show` に出る。枠の数字は記録(`usage.jsonl`)からも読むので、場面ごとに新しい置き場を作る(前の場面の数字が残ると、週の途中で枠が戻されたと見て、替わらない)。

見本はモデルを系列の名前で書いてあり、Codex の分は、Codex が書く一覧から決まる。人の一覧を読まないように、サーバーを立てる前に、置き場に一覧を作り、`env.sh` で指す(コマンドを流すたびに読むので、別のシェルでも同じになる)。

```sh
mkdir -p "$G/codex"
printf '{"models": [{"slug": "gpt-6.3-astra", "visibility": "list"}, {"slug": "gpt-6.2-sol", "visibility": "list"}, {"slug": "gpt-6-luna", "visibility": "list"}]}' > "$G/codex/models_cache.json"
echo "export CODEX_HOME='$G/codex'" >> "$G/env.sh"; . "$G/env.sh"
```

- 枠の差で替わるとき・替わらないとき(差が小さい・数字が古い・選ぶ先が、週が始まったばかりなのにもう 10% 以上使った・95% 以上使った)。週が戻ったばかりで 10% も使っていなければ、替わる。
- レビューの指摘を受けて直し、別の commit になったあとの最後のレビューが、実装と別のほうになる。
- レビューの途中で本体を落として立て直すと、最初から流し直し、選び直したものが記録に残る。
- 役を指したとき(`review`・`lead`・`desk`)と、メインエージェントがいなくて自動でメインエージェントになるときは、替わらない。

### 止まったワークフローを作る

人が決める質問(やり直す・このまま進める・やめる)が1つできる。

```sh
mkdir -p "$G/repo" "$G/config/garenne/workflows"
git -C "$G/repo" init -q -b main
git -C "$G/repo" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m x
printf 'description = "必ず落ちる"\n[[step]]\nid = "bad"\nkind = "script"\nrun = ["false"]\n' > "$G/config/garenne/workflows/bad.toml"
t=$($GARENNE_BIN task new --cwd "$G/repo" 試しのタスク)
$GARENNE_BIN task flow start bad --task "$t"; sleep 1
# 上限まで落ちたものは、はじめは人に出ない。文を書いて上げると出る
$GARENNE_BIN task word "$t/flow-1" 試しを続けてよいですか? 自動の検査に通りませんでした。
$GARENNE_BIN task raise "$t/flow-1" 手元では直せない
$GARENNE_BIN asks
```

### スマホの口

`scripts/verify.sh phone "$G"` で、tailscaled の振りを立てる(置き場の本体は、人の tailscaled には聞かない)。この Mac の curl が、`$G/peer` に書いた相手(`phone`・`mac`・`other`。無ければ `phone`)からのつなぎとして扱われる。

入れるのと番号を出すのは、画面用の口(`$G/screen.sock`)に1行ずつ頼む:`{"id":1,"op":"hello","revision":20}`・`{"id":2,"op":"phone_switch","on":true}`・`{"id":3,"op":"phone_pair"}`。どの頼みにも `x-garenne: 1` を付ける(`Origin` は付けない)。`/api/pair` に `{"code":"<番号>"}` を送ると `token` が返るので、`authorization: Bearer <token>` を付けて `/api/state` などを見る。

本物の tailscaled とスマホからのつなぎは、確かめられなかったとする。

## 3. 証拠を残す

流したコマンド・出力・終了コードを、確かめたことごとに1つのファイルに書く。本体の記録(`$G/core.sock.log`)も証拠に入れる。

## 4. 止める

```sh
scripts/verify.sh stop <置き場>
```

「止まった」と出れば、済んでいる。それ以外で終わったら、残っているものを note に書く。名前で探して止めない(`pkill garenne` などは、人の本体とセッションまで止める)。
