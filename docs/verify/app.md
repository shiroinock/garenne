# 画面を動かして確かめる

`app/` を変えたときの手順(macOS だけ)。本体は、[本体の手順](core.md)の 1(ビルドする)と 2(別の置き場を用意する)のとおりに用意する。人が使っている Garenne.app には触らない。

## 1. ビルドする

```sh
[ -e app/Frameworks/GhosttyKit.xcframework ] || {
  mkdir -p app/Frameworks
  ln -s "$(git worktree list --porcelain | sed -n '1s/^worktree //p')/app/Frameworks/GhosttyKit.xcframework" app/Frameworks/
}
swift build --package-path app
```

GhosttyKit は、元のチェックアウトにあるものを使う(git は無視する)。そこにも無ければ作らず、確かめられなかったとする(作るのに長くかかる)。

## 2. 試しの手順を流す

デバッグのビルドには、自分で操作して窓を撮る試しの手順が入っている。`open` は使わず、直に立てる(段の終わりに本体が止められるように)。人が Mac を使っていれば、短いあいだ窓が前に出る。

```sh
. <置き場>/env.sh
mkdir -p "$G/shots"
"$GARENNE_BIN" sessions
SHELL=/bin/sh GARENNE_SELFTEST=switcher GARENNE_SELFTEST_SHOTS="$G/shots" app/.build/debug/Garenne > "$G/app.log" 2>&1 & A=$!
for i in $(seq 1 30); do sleep 1; grep -q 'SELFTEST done' "$G/app.log" && break; done
kill "$A"
grep SELFTEST "$G/app.log"
```

| `GARENNE_SELFTEST` | 見るもの | 終わり |
|---|---|---|
| `switcher` | 切り替えの画面(⌘P):開く・絞り込む・選ぶ・⌘0・esc。窓を撮る | `SELFTEST done`(18 秒ほど) |
| `1` | ペインを分け、シェルを終わらせて閉じる・ワークスペース | `SELFTEST space2-gone`(15 秒ほど) |
| `detach` | デタッチして戻す | `app/Sources/Garenne/Panes.swift` の `detach()` を見る |
| `asks` | 答え待ちの一覧。先に、人が決める質問を本体に作っておく。窓を撮る | 同じファイルの `asks()` を見る |

## 3. 確かめる

1. どの変更でも `switcher` を流し、`SELFTEST done` まで進むこと、`SELFTEST BAD` が無いこと、撮った窓が崩れていないこと(文字が欠けていない、重なっていない)を見る。画像は必ず開いて見る。
2. 変えたところに当たるものを、上の表から選んで流す。
3. 変えたところが試しの手順に無ければ、`GARENNE_SELFTEST=window` で立て、ログに出た窓の番号を `screencapture -x -o -l <番号> <ファイル>` で撮る。画面の全体は撮らない(人の画面が写るため)。キーやマウスの操作が要り、試しの手順で動かせないものは、確かめられなかったとし、足りない試しの手順を note に書く。

日本語の IME は、試しの手順では確かめられない。IME に関わる変更なら、確かめられなかったとして人に回す。

窓を立てられない・撮れない(画面の無いところや sandbox の中で動いている、画面収録の許可が無い)ときも、確かめられなかったとする。

## 4. 証拠を残す

撮った画像と、`$G/app.log` の `SELFTEST` の行を証拠にする。

## 5. 止める

画面(`$A`)を止めてから、[本体の手順](core.md)の 5 のとおりに、本体と持ち手を止める。
