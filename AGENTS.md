# AGENTS.md

garenne で作業するエージェント(Claude Code・Codex など)への決まり。

## 検査の分け方

重い検査を何度も流さないように、いつ・どこで・何を流すかを分ける(2026-12-30 に人が決めた)。

| いつ | どこで | 何を |
|---|---|---|
| 書いている途中 | 手元 | 書式・型の検査・直した所の小さな試験だけ |
| PR に送るたび(下書き) | GitHub | 全部の試験を、x86_64-linux だけで |
| レビューの直しが済み、入れる直前に1回(下書きを外す) | GitHub | aarch64-linux・aarch64-darwin・アプリの組み立て(`apple`)も含めた全部 |
| 入れる直前に1回 | 手元 | 画面の試し・実機チェック |

- PR は下書きで出す(`gh pr create --draft`)。
- レビューの直しは、まとめて1回で push する。
- レビューの直しが済み、下書きの検査が緑で終わってから、下書きを外す(`gh pr ready <番号>`)。同じ head で全部の検査が流れる。途中で外すと、流れている検査が取り消され、落ちたように見えたり、全部の検査のほうが取り消されたりすることがある(流れ直さなければ、下書きに戻して、もう一度外す)。外したあとに直すことになったら、下書きに戻してから直す(`gh pr ready --undo <番号>`)。
- 下書きのあいだの緑は、x86_64-linux だけのもの。マージできる状態と言うのは、下書きを外した head で全部が緑になってから。
- 手元で、全部の試験を流し直さない。

## macOS(aarch64-darwin)の確かめ

CI(`.github/workflows/ci.yml`)は、x86_64-linux・aarch64-linux・aarch64-darwin で `nix flake check` と `nix build` を流す。公開リポジトリでは、GitHub の標準の macOS の runner も無料で使える(2026-12-30 に、手元の Mac だけで確かめる形から変えた)。

- aarch64-darwin の CI が緑なら、手元の Mac で同じ検査を流し直さなくてよい。
- Mac のアプリの型の誤りと、iPhone のアプリの組み立て(`scripts/ios.sh check`)は、CI の `apple` が見る(まだ必須ではない)。緑なら、手元で組み立て直さなくてよい。
- `apple` が見ないもの(Ghostty とのリンク、画面の見え方)は、これまでどおり手元の Mac で確かめる。
- CI の aarch64-darwin が使えないとき(runner が空かない、など)は、PR の head のコミットを未コミットの変更の無い状態にして、手元の Mac で次を流す。

  ```sh
  nix flake check --print-build-logs
  nix build --print-build-logs
  ```

- `ios/`・`schema/phone.json`・`scripts/ios.sh` を変えた PR では、CI の `apple` の結果も報告に書く(`apple` が使えないときは、手元で `scripts/ios.sh check` を流す)。
- マージできる状態の報告(束ね役・窓口への ask など)に、その結果を書く:確かめた head の SHA、それぞれのコマンドが通ったか、落ちたなら落ちた検査とその要旨。
- head が動いたら(レビューの直しなど)、動いたあとのコミットの結果を見る。
- どの環境で落ちても、マージできる状態にしない。
- main が aarch64-darwin で落ちているのに気付いたら、ほかの作業より先に直す。

## 試しの画面を、人の画面に出さない

人が作業している Mac で動いていることを忘れない。試しのために、窓を出す・手前のアプリを替える・キーやクリップボードを取る・音を鳴らすことを、どれもしない。

- garenne の画面の試しは、`scripts/verify.sh app` だけで流す(裏で動き、出たら落ちる。[docs/verify/app.md](docs/verify/app.md))。
- 前に出して流すのは、人が目の前でよいと言ったときだけ。
