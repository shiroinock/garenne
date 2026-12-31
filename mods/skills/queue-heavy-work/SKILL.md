---
name: queue-heavy-work
description: ビルド・テストの全部・画面テストなど、Mac に重い処理を実行する前に、順番待ちのキューに入れる。cargo・nix・swift・xcodebuild を実行するとき、キューで長く待っているときに使う。
roles: [all]
---
# 重い処理を順番待ちに入れる

1. 要る分だけに絞る。直した所のテストだけで足りるなら、全部は実行しない。
2. 重さと急ぎを決める:

   | 実行するもの | 付けるもの |
   |---|---|
   | ビルド、テストの全部 | 何も付けない |
   | もうビルドしてある作業フォルダで、テストを1つ2つ | `--weight light` |
   | マージ前のテスト | `--priority merge` |
   | 動作確認 | `--priority trial` |
   | 長さを測るとき | `--alone` |

3. バックグラウンドで実行する。例:

   ```sh
   garenne queue run --weight light -- nix develop --max-jobs 1 -c cargo test -p garenne --lib duties
   ```

4. 続けて実行するものは、1つの `sh -c` にまとめる。待つのが1回で済む。
5. 待つあいだは、作業フォルダのファイルを変えない仕事をする。実行が始まるときの中身が使われる。
6. 様子は `garenne queue` で見る。長く動かないなら、`garenne load` で何が重いかを見る。

## 終わりの形

終了コードと、失敗したテストの名前を見た。自分が起動したテスト用のプロセスが残っていない。
