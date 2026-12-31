<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# 方針の判定の用意と片付け

## 用意

1. [README の観点と上限](../../README.md#方針の判定)を参考に、設定フォルダに `judge.toml` を作る。今は手元の集計だけで、キーは要らない。
2. 実際に送る段階で、この判定専用の OpenAI project のキーを 1Password に保存し、`op run` で `OPENAI_API_KEY` に渡す。送った文は既定で最大 30 日残り、学習には使われない。

## 片付け

設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep judge "<わけ>"` で、残すと書いておく。

1. `garenne setup remove judge` で、この Mac から消すもの(`judge.toml`・`judge.jsonl`・`judge.lock`)を見て、`--yes` を付けて消す。
2. **専用の API キー**(OpenAI の project):発行した場合はキーを無効にする 済んだら `garenne setup done judge project`。
3. **判定用のアイテム**(1Password):作った場合はアイテムを削除する 済んだら `garenne setup done judge item`。
