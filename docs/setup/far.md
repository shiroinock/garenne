<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# 別の Mac での検査の用意と片付け

## 用意

1. この Mac で、検査のためだけの SSH の鍵を作る。
2. 向こうの Mac に、検査専用の、管理者でない利用者を作る。`~/.ssh/authorized_keys` に、この口だけを許す形で鍵を書く。シェルは開けず、転送もできない。シークレットもログインも置かない(送ったコードが、その利用者としてそのまま動くため)。

   ```text
   restrict,from="100.64.0.0/10",command="<garenne の場所> far serve" ssh-ed25519 …
   ```
3. この Mac の `~/.config/garenne/far.toml` に、相手と、要れば鍵の場所を書く。

   ```toml
   host = "garenne-ci@mini"
   key = "<SSH の鍵のファイル>"
   ```

## 片付け

使わなくなったら、`garenne doctor` に出続け、窓口にも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep far "<わけ>"` で、残すと書いておく。

1. `garenne setup remove far` で、この Mac から消すもの(`far.toml`)を見て、`--yes` を付けて消す。
2. **検査専用の利用者**(向こうの Mac の「システム設定」→「ユーザとグループ」):ホームフォルダごと消す(受け口の鍵の行と、置き場の `~/garenne-far` も一緒に消える)。 済んだら `garenne setup done far user`。
3. **この Mac の SSH の鍵**(設定に `key` で書いた場所(無ければ `~/.ssh`)):この検査のためだけに作ったものなら、鍵と `.pub` を消す。ほかでも使っているなら、そのままでよい。 済んだら `garenne setup done far ssh-key`。
