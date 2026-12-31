<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# 人への質問の、言葉の検査の用意と片付け

## 用意

1. 検査のコマンドを作る。リンクの場所は、消えないところなら、どこでもよい。

   ```sh
   nix build github:shiroinock/agent-plugins#term-check --out-link ~/.local/share/term-check
   ```
2. `~/.config/garenne/terms.toml` に、コマンドと、使わない言葉の一覧の場所を書く。一覧は `- 言葉 → 代わり` を並べた Markdown。次の質問から検査する。

   ```toml
   command = "~/.local/share/term-check/bin/term-check"
   list = "~/.claude/terms.md"
   ```

## 片付け

設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep terms "<わけ>"` で、残すと書いておく。

1. `garenne setup remove terms` で、この Mac から消すもの(`terms.toml`)を見て、`--yes` を付けて消す。
2. **term-check のコマンド**(設定に `command` で書いた場所):`nix build` の `--out-link` で作ったリンクなら、リンクを消す(中身は、次の Nix の掃除で消える)。言葉の一覧は、ほかでも使っているなら消さない。 済んだら `garenne setup done terms command`。
