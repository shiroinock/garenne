# AGENTS.md

garenne で作業するエージェント(Claude Code・Codex など)への決まり。

## 設計と、決めたことの置き場

garenne の設計と、人が決めたこと(わけ・やめた案つき)は、このリポジトリでなく、非公開の `shiroinock/garenne-private` の `docs/design.md` にある(先頭の「0. 決めたこと」が一覧)。このリポジトリにあるのは、コード・CI・コードの構造の事実(`docs/design.md`・`docs/architecture.md`)。

- 作りを変える・新しい仕組みを足す・いまの作りのわけを知りたいときは、先に読む。この Mac では `~/git/garenne-private`(無ければ `gh repo clone shiroinock/garenne-private`)。
- 読めない環境(クラウドのセッションなど)では、頼まれた文に書かれた要点に従う。設計のわけが要るのに書かれていなければ、推し量って進めず、報告に「設計の文書を読めなかった。知りたいこと:…」と書く。
- 中身を、このリポジトリ(コード・コメント・PR・Issue)に写さない。参照するときは「設計の文書(非公開)の『節の名前』」と書く。
- 人が設計に関わることを決めたら、メインエージェントが、`garenne-private` の `docs/design.md` に PR で足す。

## 検査の分け方

重い検査を何度も流さないように、いつ・どこで・何を流すかを分ける(2026-12-30 に人が決めた)。

| いつ | どこで | 何を |
|---|---|---|
| 書いている途中 | 手元 | 書式・型の検査・直した所の小さな試験だけ |
| PR に送るたび(下書き) | GitHub | 全部の試験を、x86_64-linux だけで |
| レビューの直しが済み、入れる直前に1回(下書きを外す) | GitHub | aarch64-linux・aarch64-darwin・アプリの組み立て(`apps(mac, iphone)`)も含めた全部 |
| 入れる直前に1回 | 手元 | 画面の試し・実機チェック |

- PR は下書きで出す(`gh pr create --draft`)。
- レビューの直しは、まとめて1回で push する。
- レビューの直しが済み、下書きの検査が緑で終わってから、下書きを外す(`gh pr ready <番号>`)。同じ head で全部の検査が流れる。push のすぐあとに外すと、全部の検査が始まらないことがある(GitHub が、下書きを外したイベントを落とす。#238 で起きた)。始まらなければ、下書きに戻して、もう一度外す。外したあとに直すことになったら、下書きに戻してから直す(`gh pr ready --undo <番号>`)。
- 下書きのあいだの緑は、x86_64-linux だけのもの。マージできる状態と言うのは、下書きを外した head で全部が緑になってから。
- 手元で、全部の試験を流し直さない。

## macOS(aarch64-darwin)の確かめ

CI(`.github/workflows/ci.yml`)は、x86_64-linux・aarch64-linux・aarch64-darwin で、PR では `nix build .#before-merge`(テスト用のビルドと、全部のテスト)と、`spec/` やそのツールが main から変わっていれば `checks.spec`(設計のモデルの検査)を、main に入ったあとは `nix flake check` と `nix build`(release のビルドと、配る形の `garenne-portable` も)を流す。PR の CI が緑でも、release のビルドと `garenne-portable` は確かめていない。公開リポジトリでは、GitHub の標準の macOS の runner も無料で使える(2026-12-30 に、手元の Mac だけで確かめる形から変えた)。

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
