# 本体・持ち手・CLI を動かして確かめる

`crates/` を変えたときの手順。人が使っている garenne に触らないよう、別の置き場に本体を立てて確かめる。

## 1. ビルドする

```sh
nix develop -c cargo build
```

使うのは、いつもこの作業フォルダの `target/debug/garenne` と `target/debug/garenne-pty`。`PATH` の `garenne` は人が使っているものなので、呼ばない。

## 2. 別の置き場を用意する

```sh
G=$(mktemp -d /tmp/gv.XXXXXX)   # ソケットの場所の長さに上限があるので、短い場所にする
mkdir "$G/bin"                  # 本物の claude・codex を呼ばないよう、失敗するだけの偽物を先頭に置く
for c in claude codex; do printf '#!/bin/sh\necho "試しの偽物の %s" >&2\nexit 1\n' $c > "$G/bin/$c"; chmod +x "$G/bin/$c"; done
P=$(printf %s "$PATH" | tr : '\n' | grep -v '/garenne/wrap/' | paste -sd: -)   # 人のペインのラッパーを外す
cat > "$G/env.sh" <<EOF
G=$G
export GARENNE_CORE_SOCK=$G/core.sock GARENNE_SCREEN_SOCK=$G/screen.sock GARENNE_PTY_SOCK=$G/pty.sock
export GARENNE_DATA_DIR=$G/data GARENNE_WORKTREES=$G/wt XDG_CONFIG_HOME=$G/config XDG_STATE_HOME=$G/state
export PATH="$G/bin:$P"
export GARENNE_BIN="$PWD/target/debug/garenne" GARENNE_PTY="$PWD/target/debug/garenne-pty"
unset GARENNE_SESSION_ID GARENNE_TASK_ID GARENNE_AGENT GARENNE_STATUS_TOKEN GARENNE_PTY_SESSION GARENNE_PTY_TTY
unset GARENNE_WRAP_DIR GARENNE_CLI_DIR GARENNE_ZDOTDIR_ORIG
EOF
echo "$G"
```

環境変数はシェルが変わると消えるので、コマンドを流すたびに、最初に `. <出た場所>/env.sh` を読む。garenne の中のシェルには、人の `GARENNE_BIN` などが初めから入っているので、読み忘れたり途中で失敗したりすると、人の本体に頼んでしまう。読んだらエラーが出ていないことを見て、最初の1回は `echo $GARENNE_BIN $GARENNE_CORE_SOCK` が、この作業フォルダの `target/debug` と、出た場所を指すことを確かめる。

`$GARENNE_BIN sessions` を流すと、本体が立つ。`$G/core.sock` ができ、一覧が空なら、別の置き場で動いている。人のセッションが一覧に出たら、`env.sh` を読んでいないので、何も頼まずに読み直す。

## 3. 確かめる

どの変更でも、次を見る。

1. 本体が立ち、`$GARENNE_BIN` の `sessions`・`asks`・`workflow check`・`policy check` がエラー無しで終わる。
2. `$GARENNE_PTY open --id-file $G/id -- /bin/sh -c 'echo hi; sleep 1'` で `hi` が出て、`$GARENNE_PTY list` に載る。
3. 本体を止めて(下の「止める」)、もう一度 `$GARENNE_BIN sessions` を流すと、立ち直って記録を読める。

加えて、変更に関わるコマンドを、ふつうの場合と断られる場合の両方で動かし、出る文と終了コードを見る。変更の目的に書いてあることが、実際にそうなるかを見る。

- タスクやワークフローに関わるなら、`$G/repo` に小さな git のリポジトリを作って使う。このリポジトリや、人のリポジトリではタスクを立てない。
- エージェントを立てるところ(`garenne start`・`garenne task new`・`review` と `verify` の段)は、本物の `claude`・`codex` を呼ばない。要るなら、`$G/bin` の偽物を、決まった答えを返すものに書き換える(書き方の例は `crates/garenne/tests/core/harness.rs`)。`review` と `verify` の段は、頼んだシェルでなく本体の `PATH` で流れるので、`env.sh` を読まずに立てた本体では流さない。偽物で見られないことは、確かめられなかったとする。
- GitHub に書くもの(PR を作る・マージする)は動かさない。確かめられなかったとする。

## 4. 証拠を残す

流したコマンド・出力・終了コードを、確かめたことごとに1つのファイルに書く。本体の記録(`$G/core.sock.log`)も証拠に入れる。

## 5. 止める

立てたものだけを、ソケットの持ち主から見つけて止める。名前で探して止めない(`pkill garenne` などは、人の本体とセッションまで止める)。

```sh
for p in $(lsof -t "$G/core.sock" "$G/screen.sock" "$G/pty.sock" 2>/dev/null | sort -u); do kill "$p"; done
sleep 1; lsof -t "$G/core.sock" "$G/pty.sock" 2>/dev/null   # 何も出なければ、止まっている
```

置き場は、証拠を写し終えたら消す。変数で書いた `rm -rf` は Claude Code が断るので、出た場所をそのまま書く(例:`rm -rf /tmp/gv.AbC123`)。断られたら残してよい。
