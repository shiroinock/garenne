# AGENTS.md

garenne で作業するエージェント(Claude Code・Codex など)への決まり。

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

## 人が手で作る設定

- 人が外に作るもの(鍵・1Password のアイテム・設定のファイルなど)が要る機能を足すときは、片付け方の一覧を、その機能のコードの隣に書き、`crates/garenne/src/setup.rs` の `FEATURES` に並べる。用意の手順は `docs/setup/` に書き出されるので、直に書かない。
- 設定のフォルダから新しいファイルを読むと、一覧に入れるまで試験が落ちる(設定のファイルを使わずに外のものが要る機能は、見つけられない)。
- 機能を消すときは、先に人の Mac で `garenne setup` を流し、残った設定があれば片付けてもらう。
