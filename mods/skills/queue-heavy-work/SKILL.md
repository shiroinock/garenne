---
name: queue-heavy-work
description: ビルド・テストや検査の全部・画面の試しなど、Mac に重い処理を実行する前に、順番待ちの列に入れる。cargo・nix・swift・xcodebuild を実行するとき、列で長く待っているときに使う。
title: 重い処理を順番待ちに入れる
about: ビルドやテストを実行する前に使う
roles: [all]
---
# 重い処理を順番待ちに入れる

1. 要る分だけに絞る。直した所のテストだけで足りるなら、全部は実行しない。
2. 重さと急ぎを決める:

   | 実行するもの | 付けるもの |
   |---|---|
   | ビルド、テストや検査の全部 | 何も付けない |
   | もうビルドしてある作業フォルダで、テストを1つ2つ | `--weight light` |
   | マージを待っている検査 | `--priority merge` |
   | 試しの確認 | `--priority trial` |
   | 長さを測るとき | `--alone` |

3. 裏で実行する。例:

   ```sh
   garenne queue run --weight light -- nix develop --max-jobs 1 -c cargo test -p garenne --lib duties
   ```

4. 続けて実行するものは、1つの `sh -c` にまとめる。列に並ぶのが1回で済む。
5. 待つあいだは、作業フォルダのファイルを変えない仕事をする。実行が始まるときの中身が使われる。
6. 様子は `garenne queue` で見る。長く動かないなら、`garenne load` で何が重いかを見る。

## 終わりの形

終了コードと、落ちたテストの名前を見た。立てた試しのプロセスが残っていない。
