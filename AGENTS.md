# AGENTS.md

garenne で作業するエージェント(Claude Code・Codex など)への決まり。

## 検査の分け方

重い検査を何度も実行しないように、いつ・どこで・何を実行するかを分ける(2026-12-30 に人が決めた。2027-01-01 に、下書きを外したときに x86_64-linux を実行し直さない形に変えた)。

PR は下書きで出す(`gh pr create --draft`)。レビューの修正を何度か push する間は、下書きのままにする。

| いつ | どこで | 何を |
|---|---|---|
| 書いている途中 | この Mac | 書式・型の検査と、変更箇所の小さなテスト |
| 下書きの PR を作る・開き直す・push する | GitHub | x86_64-linux だけ |
| レビューの修正が済み、下書きを外す(`gh pr ready <番号>`) | GitHub | aarch64-linux・aarch64-darwin・`apps(mac, iphone)` |
| ready の PR を作る・開き直す・push する | GitHub | 3 環境の nix と `apps(mac, iphone)` |
| マージの直前に1回 | この Mac | 画面の確認・動作確認 |

- 下書きを外しても、同じ head の x86_64-linux は実行し直さない。実行中ならそのまま続く。
- push のすぐあとに下書きを外すと、残りの検査が始まらないことがある(GitHub が、下書きを外したイベントを落とす。#238 で起きた)。始まらなければ、下書きに戻して、もう一度外す。
- ready の PR に push すると、全部の検査が1回動く。修正のために下書きに戻す必要はない。
- マージの前に、今の head で下書きのときの結果も含めて全部の検査が成功したことを確かめる。この Mac で全部のテストを実行し直さない。

## macOS(aarch64-darwin)の確かめ

CI(`.github/workflows/ci.yml`)は、x86_64-linux・aarch64-linux・aarch64-darwin で `nix flake check` と `nix build` を流す。公開リポジトリでは、GitHub の標準の macOS の runner も無料で使える(2026-12-30 に、手元の Mac だけで確かめる形から変えた)。

- aarch64-darwin の CI が緑なら、手元の Mac で同じ検査を流し直さなくてよい。
- Mac のアプリの型の誤りとテスト(`swift test --package-path app`)、iPhone のアプリの組み立て(`scripts/ios.sh check`)は、CI の `apps(mac, iphone)` が見る(まだ必須ではない)。緑なら、手元で組み立て直さなくてよい。
- `apps(mac, iphone)` が見ないもの(Ghostty とのリンク、画面の見え方)は、これまでどおり手元の Mac で確かめる。
- CI の aarch64-darwin が使えないとき(runner が空かない、など)は、PR の head のコミットを未コミットの変更の無い状態にして、手元の Mac で次を流す。

  ```sh
  nix flake check --print-build-logs
  nix build --print-build-logs
  ```

- `ios/`・`schema/phone.json`・`scripts/ios.sh` を変えた PR では、CI の `apps(mac, iphone)` の結果も報告に書く(`apps(mac, iphone)` が使えないときは、手元で `scripts/ios.sh check` を流す)。
- マージできる状態の報告(束ね役・メインエージェントへの ask など)に、その結果を書く:確かめた head の SHA、それぞれのコマンドが通ったか、落ちたなら落ちた検査とその要旨。
- head が動いたら(レビューの直しなど)、動いたあとのコミットの結果を見る。
- どの環境で落ちても、マージできる状態にしない。
- main が aarch64-darwin で落ちているのに気付いたら、ほかの作業より先に直す。

## 試しの画面を、人の画面に出さない

人が作業している Mac で動いていることを忘れない。試しのために、窓を出す・手前のアプリを替える・キーやクリップボードを取る・音を鳴らすことを、どれもしない。

- garenne の画面の試しは、`scripts/verify.sh app` だけで流す(裏で動き、出たら落ちる。[docs/verify/app.md](docs/verify/app.md))。
- 前に出して流すのは、人が目の前でよいと言ったときだけ。

## 人が手で作る設定

- 人が外に作るもの(鍵・1Password のアイテム・設定のファイルなど)が要る機能を足すときは、片付け方の一覧を、その機能のコードの隣に書き、`crates/garenne/src/setup.rs` の `FEATURES` に並べる。用意の手順は `docs/setup/` に書き出されるので、直に書かない。
- 設定のフォルダから新しいファイルを読むと、一覧に入れるまで試験が落ちる(設定のファイルを使わずに外のものが要る機能は、見つけられない)。
- 機能を消すときは、先に人の Mac で `garenne setup` を流し、残った設定があれば片付けてもらう。
