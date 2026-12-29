# AGENTS.md

garenne で作業するエージェント(Claude Code・Codex など)への決まり。

## macOS(aarch64-darwin)の確かめ

CI(`.github/workflows/ci.yml`)は x86_64-linux と aarch64-linux だけを流す。GitHub の macOS の runner は Actions の無料枠の大半を使うので、aarch64-darwin は CI で流さない。代わりに、手元の Mac で確かめる。

- PR のマージできる状態を上げる前に、手元の Mac で、PR の head のコミットを未コミットの変更の無い状態にして、次を流す。

  ```sh
  nix flake check --print-build-logs
  nix build --print-build-logs
  ```

- `ios/`・`schema/phone.json`・`scripts/ios.sh` を変えた PR では、`scripts/ios.sh check` も流す(iOS の組み立ては Xcode が要り、CI にも `nix flake check` にも入っていない)。結果も報告に書く。
- マージできる状態の報告(束ね役・窓口への ask など)に、その結果を書く:確かめた head の SHA、それぞれのコマンドが通ったか、落ちたなら落ちた検査とその要旨。
- head が動いたら(レビューの直しなど)、動いたあとのコミットで流し直す。
- 落ちたら、Linux の CI が緑でもマージできる状態にしない。
- Renovate が CI の緑で自動マージする更新(minor・patch など)は、手元の Mac を通らずに main に入る。darwin だけで壊れる更新が入りうることは承知の上とし、手元で main が aarch64-darwin で落ちているのに気付いたら、ほかの作業より先に直す。

## 試しの画面を、人の画面に出さない

人が作業している Mac で動いていることを忘れない。試しのために、窓を出す・手前のアプリを替える・キーやクリップボードを取る・音を鳴らすことを、どれもしない。

- garenne の画面の試しは、`scripts/verify.sh app` だけで流す(裏で動き、出たら落ちる。[docs/verify/app.md](docs/verify/app.md))。
- 前に出して流すのは、人が目の前でよいと言ったときだけ。
