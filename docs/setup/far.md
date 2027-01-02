<!-- crates/garenne/src/ の一覧から書き出したもの。直に書き換えない(GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema) -->

# 別の Mac での検査の用意と片付け

## 用意

1. 向こうの Mac に、検査専用の、管理者でない利用者を用意する。手で作るなら、名前は `check` にし(下の設定の例と同じ名前)、ログインシェルは `/bin/sh` にする(標準の zsh は、受けるコマンドより先に、送ったコードが書き換えられる `~/.zshenv` を読む)。シークレットもログインの情報も置かない(送ったコードが、その利用者としてそのまま動くため)。

   向こうの Mac でする用意は、[scripts/far-mac.sh](../../scripts/far-mac.sh) でまとめてする(利用者・SSH の設定・コマンドラインツールと Nix・眠らせない・garenne と鍵のファイル)。**スクリプトを使うなら、利用者を先に作らない。下の 2〜5 は、次に「手ですること」として挙げたものだけをする。** 先に SSH の鍵を作り、`.pub` のファイルとスクリプトを向こうの Mac に置いて、管理者の利用者で次を流す。変えるものの一覧を出して聞いてから進み、変える前の値と、戻すスクリプト(`undo.sh`)を `~/garenne-far-setup` に残す。

   リモートログインが入っていれば、先に切っておく(済んでから入れる)。スクリプトのほかに、手ですることは次だけ:SSH の鍵を作る・リモートログインを入れる・終わりに出る指紋と照らし合わせて、向こうのホストの鍵を、この Mac の `~/.ssh/known_hosts` に足す(検査のときは聞かずに断るので、先に1度つないでおく)・`/etc/nix/nix.conf` に `min-free` と `max-free` があれば消す(終わりに出る)・要るなら Xcode を入れる(手順 3)・Tailscale・この Mac の `places.toml`。スクリプトの作る利用者の名前は `check` なので、`places.toml` の `host` は `check@<向こうの Mac の名前>` になる。

   ```sh
   bash far-mac.sh garenne-check.pub                              # 空きが足りなくても、何も消さない
   bash far-mac.sh garenne-check.pub --clean-slots --clean-nix    # 足りないときに、作業場所と Nix の使っていないものを消す。検査が終わったときに 20 GB を超えた作業場所は、空きがあっても消す
   ```
2. 向こうの Mac で、リモートログインを入れ、検査の利用者だけに許す。`/etc/ssh/sshd_config.d/000-garenne.conf` に、パスワードでは入れない設定を書く。

   ```text
   PasswordAuthentication no
   KbdInteractiveAuthentication no
   AllowUsers check
   AuthenticationMethods publickey
   AuthorizedKeysFile /etc/ssh/garenne-check.keys
   ```
3. 向こうの Mac に Nix を入れ、`/etc/nix/nix.conf` で flakes を有効にする。空きが減ると自分で片付け始める設定(`min-free` と `max-free`)は入れない(検査の途中で動くと、ほかの検査が使っている `nix develop` の中のものが消えることがあるため)。

   Xcode は、Mac の `swift build`・`swift test` と `scripts/ios.sh check` も送るときだけ入れる(iOS と Metal の部品も)。ディスクを多く使うので、Nix と cargo の検査だけを送るなら、入れなくてよい。cargo は向こうに入れないので、`nix develop -c cargo test` のように、Nix の開発環境の中で動かすものだけが送られる。入れなければ、コマンドラインツールだけを入れておく(git が要る)。`swift` と iOS の検査は、Xcode の無い Mac へは自動では送られず、この Mac で動く(iOS の検査には、この Mac に Xcode 26 以上が要る。`places.toml` で、この Mac でのビルドを止めていれば、どちらも始まらずに待つ)。入れたら `sudo xcode-select -s /Applications/Xcode.app` で、コマンドラインツールから切り替える(選んでいなければ、無いとみなす)。
4. 向こうの Mac を眠らせない。`pmset -g custom` で、電源ごとの**いまの値を控えてから**、`sudo pmset -a sleep 0` を流す。
5. この Mac で、検査のためだけの SSH の鍵を作る。向こうの `/etc/ssh/garenne-check.keys` に、この口だけを許す形で書く(送ったコードは向こうの利用者として動くので、その利用者が書き換えられる `~/.ssh` には置かない)。シェルは開けず、転送もできない。garenne も、先に管理者で `sudo -H nix profile add --profile /nix/var/nix/profiles/garenne github:shiroinock/garenne#garenne` として入れておき、その場所(`/nix/var/nix/profiles/garenne/bin/garenne`)を書く。

   ```text
   restrict,from="100.64.0.0/10,fd7a:115c:a1e0::/48",command="<garenne の場所> far serve" ssh-ed25519 …
   ```

   ディスクの空きが 60 GB より少ないとき、このままなら何も消さず、検査を始めない。`far serve` のあとに次を足すと、自動で消す。

   - `--clean-slots`:garenne が作った作業場所。始めるときに空きが足りなければ、全部を消す。終わったときに 20 GB を超えているか、空きが足りなければ、その検査の作業場所を消す。
   - `--clean-nix /nix/var/nix/profiles/default/bin/nix`:Nix の、どこからも使われていないもの。空きが足りないときだけ。
6. Tailscale の決まりを、この Mac から向こうの Mac へはつなげて、向こうの Mac からほかの端末へはつなぎ始められない形にする(送ったコードが、向こうからほかの端末に入れないように)。**変える前の中身を全部控えてから**変え、向こうの Mac に札(tag)を付ける。
7. この Mac の `~/.config/garenne/places.toml` に、実行先を足す。

   ```toml
   [place.studio]
   connect = "ssh"
   host = "check@studio"
   key = "<SSH の鍵のファイル>"
   data = "private" # 検査は、いつも非公開のものとして送る。書かないと、送る先に選ばれない
   ```

## 片付け

設定を外すと、片付け終わるまで、残りが `garenne doctor` に出続け、3日続いたら、メインエージェントにも1回だけ知らせる。勝手には消さない。止めているだけで、のちに使うなら、`garenne setup keep far "<わけ>"` で、残すと書いておく。

1. `places.toml` から、`connect = "ssh"` の `[place.…]` の節と、`order` の中のその名前を、手で消す(この Mac の設定も入っているので、ファイルは消さない)。
2. **検査専用の利用者**(向こうの Mac の「システム設定」→「ユーザとグループ」):`scripts/far-mac.sh` で用意したなら、先に向こうの Mac で `~/garenne-far-setup/undo.sh` を流す(この一覧のうち、向こうの Mac のものは、手ですることとして出たもののほかは済む)。手で用意したなら、ログアウトさせてから、ホームフォルダごと消す(置き場の `~/garenne-far` も一緒に消える)。 済んだら `garenne setup done far user`。
3. **この Mac の SSH の鍵**(設定に `key` で書いた場所(無ければ `~/.ssh`)):検査のためだけに作ったものなら、鍵と `.pub`、`~/.ssh/known_hosts` の向こうの Mac の行を消す。ほかでも使っているなら、そのままでよい。 済んだら `garenne setup done far ssh-key`。
4. **リモートログイン**(向こうの Mac の「システム設定」→「一般」→「共有」):切る。ほかの人が使っているなら、許す相手から検査の利用者を外すだけにする。 済んだら `garenne setup done far login`。
5. **SSH を鍵だけにする設定**(向こうの Mac の `/etc/ssh/sshd_config.d/000-garenne.conf` と `/etc/ssh/garenne-check.keys`):`sudo rm` で両方消す(パスワードでも入れるように戻る)。鍵だけのままがよければ、設定のファイルは残し、`AllowUsers` と `AuthorizedKeysFile` の行だけを消す(残すと、ほかの人が SSH で入れない)。 済んだら `garenne setup done far sshd`。
6. **眠らせない設定**(向こうの Mac の `pmset`):`sudo pmset -c sleep <控えた値>` で、前の値に戻す(バッテリーのある Mac なら、`-b` でバッテリーのときの値も)。 済んだら `garenne setup done far sleep`。
7. **Nix と、`/etc/nix/nix.conf` に足した行**(向こうの Mac):ほかで使わないなら、公式の手順で Nix を消す。使うなら、足した行と、`/nix/var/nix/profiles/garenne`(後ろに番号の付いたものも)だけを消す。 済んだら `garenne setup done far nix`。
8. **Xcode と Metal の部品**(向こうの Mac):ほかで使わないなら、アプリを消す。 済んだら `garenne setup done far xcode`。
9. **Tailscale の決まりと、向こうの Mac の札**(Tailscale の管理画面の Access controls と Machines):札を外し、控えておいた中身と見比べて、このために変えたところだけを戻す(そのあとに足した決まりは残す)。 済んだら `garenne setup done far tailscale`。
