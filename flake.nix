{
  description = "garenne: 自分用の、コーディングエージェントの作業環境";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  # 部品(依存の crate)のビルドを、自分のコードと分けて使い回すため
  inputs.crane.url = "github:ipetkov/crane";
  # 端末の解析器(libghostty-vt)。画面(scripts/ghosttykit.sh)と同じ版(v1.4.0)にそろえる
  inputs.ghostty = {
    url = "github:ghostty-org/ghostty/83fb95624b0439ee660c2679b43b38c8b63769cd";
    flake = false;
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      ghostty,
    }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-linux"
        "aarch64-linux"
      ];
      libghostty-vt =
        pkgs:
        pkgs.callPackage "${ghostty}/nix/libghostty-vt.nix" {
          revision = "v1.4.0";
          optimize = "ReleaseFast";
        };
      # 部品だけを先にビルドしたもの。Cargo.toml と Cargo.lock が変わらなければ、作り直さない。2つのパッケージで同じものを使う
      rust =
        pkgs:
        let
          craneLib = crane.mkLib pkgs;
          common = {
            version = "0.1.0";
            strictDeps = true;
            buildInputs = [ (libghostty-vt pkgs) ];
            LIBGHOSTTY_VT_LIB = "${pkgs.lib.getLib (libghostty-vt pkgs)}/lib";
            # cc crate がいつも渡す --target への注意を止める
            NIX_CC_WRAPPER_SUPPRESS_TARGET_WARNING = "1";
            # 試験は、最適化しないプロファイルで組み立てる(本体を release でもう一度組み立てると、それだけで2分ほどかかる)
            cargoTestCommand = "cargo test --profile ci";
          };
        in
        {
          inherit craneLib;
          common = common // {
            cargoArtifacts = craneLib.buildDepsOnly (
              common
              // {
                pname = "garenne";
                src = craneLib.cleanCargoSource ./.;
                # clippy などは Nix では流さないので、cargo check の分は作らない
                cargoCheckCommand = "true";
              }
            );
          };
        };
      # garenne のビルドとテストに要るファイル
      garenneSrc =
        pkgs:
        pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./schema
            # 手で作る設定の手順は一覧から書き出したもので、書き出し忘れを試験で見る
            (pkgs.lib.fileset.maybeMissing ./docs/setup)
            # 画面の Swift の型は Schema から書き出したもので、書き出し忘れを試験で見る
            ./app/Sources/Garenne/ScreenProtocol.swift
            ./ios/Kit/Sources/GarenneKit/PhoneProtocol.swift
            # 自分の方針ファイルが読めることを、試験で見る
            ./.garenne
            # 検査とリリースが呼ぶものが、全部、守りのファイルに入っているかを、試験で見る
            ./.github/workflows
            ./flake.nix
            ./licenses
            ./scripts
            ./spec/check.sh
            ./mods/garenne-claude/.claude-plugin
            ./mods/garenne-claude/.mcp.json
            ./mods/garenne-claude/hooks
            ./mods/skills
          ];
        };
      # 設計のモデルの検査に使うものだけ。説明(README.md)を直しただけで、検査をやり直さないように
      specSrc =
        pkgs:
        pkgs.lib.fileset.toSource {
          root = ./spec;
          fileset = pkgs.lib.fileset.fileFilter (f: f.hasExt "qnt" || f.hasExt "als") ./spec;
        };
      # 配るものに入れる、部品のライセンスの一覧と、その検査
      licenses =
        pkgs:
        import ./licenses {
          inherit pkgs;
          inherit ((rust pkgs).common.cargoArtifacts) cargoVendorDir;
          ghosttyRev = ghostty.rev;
        };
      # MCP のツールの形の検査。`garenne` は、ビルドしたもの
      acceptMcp =
        pkgs: garenne:
        pkgs.runCommand "garenne-accept-mcp" { } ''
          ${pkgs.python3}/bin/python3 ${./scripts/accept-mcp.py} ${garenne}/bin/garenne
          touch "$out"
        '';
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      # GitHub のリリースで配る本体(macOS だけ):Nix の無い Mac でも、どこに置いても動く。要る部品は、macOS のものか、隣(lib)に
      # 置いたもの。git と gh は入れない(人の PATH のものを使う)
      portable =
        pkgs:
        let
          packages = self.packages.${pkgs.stdenv.hostPlatform.system};
          vt = "${pkgs.lib.getLib (libghostty-vt pkgs)}/lib";
        in
        pkgs.runCommand "garenne-portable"
          {
            nativeBuildInputs = [
              pkgs.darwin.cctools
              pkgs.darwin.sigtool
            ];
            # Nix の部品を1つでも指していれば、組み立てが落ちる
            allowedReferences = [ ];
            meta = packages.garenne.meta // {
              description = "garenne の本体(Nix の無い Mac でも動く形)";
            };
          }
          ''
            mkdir -p $out/bin $out/lib
            cp ${packages.garenne-unversioned}/bin/{garenne,garenne-pty,garenne-vt} $out/bin/
            cp -r ${packages.garenne}/share $out/share
            chmod -R u+w $out
            cp ${./LICENSE} $out/share/garenne/LICENSE
            for f in $out/bin/*; do
              otool -L "$f" | awk '/^\t\/nix\/store\// { print $1 }' | while read -r lib; do
                name="''${lib##*/}"
                case "$name" in
                # macOS に同じものがある
                libiconv.2.dylib) install_name_tool -change "$lib" /usr/lib/libiconv.2.dylib "$f" ;;
                libghostty-vt.*.dylib)
                  [ -e "$out/lib/$name" ] || cp -L "${vt}/$name" "$out/lib/$name"
                  chmod u+w "$out/lib/$name"
                  install_name_tool -change "$lib" "@loader_path/../lib/$name" "$f"
                  ;;
                *)
                  echo "配る本体に入れ方の決まっていない部品: $lib($f)" >&2
                  exit 1
                  ;;
                esac
              done
            done
            for f in $out/lib/*; do install_name_tool -id "@rpath/''${f##*/}" "$f"; done
            # 中を書き換えると、署名が合わなくなる
            for f in $out/lib/* $out/bin/*; do codesign -f -s - "$f"; done
            if otool -L $out/bin/* $out/lib/* | grep $'^\t/nix/store/'; then exit 1; fi
            # 動くか(人の設定にもネットワークにも触らないもの)
            HOME=$TMPDIR $out/bin/garenne --version
            HOME=$TMPDIR $out/bin/garenne-pty --help > /dev/null
          '';
    in
    {
      # 今は設計のモデルの検査(default)と、PTY の持ち手(garenne-pty)と、本体(garenne)を出す
      packages = forAllSystems (pkgs: {
        # 本体に、版(コミットの日とコミット)を添えたもの。版だけが変わったときに、本体の組み立てと試験をやり直さないよう、
        # 版は組み立てに渡さず、できたものの隣のファイル(share/garenne/version)に書く。日は日本の時刻で数える
        garenne =
          let
            built = self.packages.${pkgs.stdenv.hostPlatform.system}.garenne-unversioned;
            rev = self.shortRev or self.dirtyShortRev or "コミット不明";
          in
          pkgs.runCommand "garenne"
            {
              nativeBuildInputs = [ pkgs.makeWrapper ];
              inherit (built) meta;
            }
            ''
              mkdir -p $out/bin
              cp -r ${built}/share $out/share
              cp ${built}/bin/* $out/bin/
              chmod -R u+w $out
              at() { TZ=JST-9 date -d @${toString (self.lastModified or 0)} "$1"; }
              echo "$(at +%Y.%m.%d) (${rev})" > $out/share/garenne/version
              # アプリの CFBundleVersion(数字とピリオドだけ)。同じ日のコミットも、時刻で見分ける
              at +%Y%m%d.%-H%M%S > $out/share/garenne/build
              cp ${(licenses pkgs).list} $out/share/garenne/third-party-licenses.txt
              # 人の git と gh(設定や認証の手助けを含む)を先に使い、無ければ Nix のものを使う
              wrapProgram $out/bin/garenne --suffix PATH : ${
                pkgs.lib.makeBinPath [
                  pkgs.git
                  pkgs.gh
                  # iPhone への通知を送る
                  pkgs.curl
                ]
              }
            '';

        # macOS のほかでは、名前ごと無い
        ${if pkgs.stdenv.hostPlatform.isDarwin then "garenne-portable" else null} = portable pkgs;

        # GhosttyKit(scripts/ghosttykit.sh)の組み立てに要る、外のソース。zig に取らせると、置いてあるサイトの不調で止まるので、
        # Ghostty が Nix のために用意している一覧(中身のハッシュ付き)から取る
        ghostty-deps = pkgs.callPackage "${ghostty}/build.zig.zon.nix" { };

        # licenses/ghostty.txt のもと。Ghostty の版を上げたときに、作り直して置く
        ghostty-licenses = import ./licenses/ghostty.nix {
          inherit pkgs ghostty;
          deps = self.packages.${pkgs.stdenv.hostPlatform.system}.ghostty-deps;
        };

        # 本体は、セッションを立てるのに持ち手と Claude Code の mod を使うので、どちらも同梱する
        garenne-unversioned = (rust pkgs).craneLib.buildPackage (
          (rust pkgs).common
          // {
            pname = "garenne";
            src = garenneSrc pkgs;
            # 本体はタスクの worktree を作るのに git を使う(試験でも使う)
            nativeCheckInputs = [
              pkgs.git
              pkgs.unixtools.ps
            ];
            cargoExtraArgs = "--locked -p garenne -p garenne-pty -p garenne-vt";
            # garenne-pty と garenne-vt の試験は、garenne-pty のほうで流す
            # 持ち手は、上で組み立てた配る物のほうを使う
            checkPhaseCargoCommand = ''
              # テストは、サーバーや子のプロセスの応答を待つ時間が長い。既定(CPU の数)だと、
              # CPU の少ない CI の機械で遅いので、少なくとも8つ並べる
              threads=$(( NIX_BUILD_CORES > 8 ? NIX_BUILD_CORES : 8 ))
              GARENNE_PTY_BIN="$PWD/target/release/garenne-pty" cargo test --profile ci --locked -p garenne -- --test-threads="$threads"
            '';
            postCheck = "sh ${./scripts/left-procs.sh}";
            postInstall = ''
              mkdir -p $out/share/garenne/mods
              cp -r mods/garenne-claude $out/share/garenne/mods/
              # 渡すロールが書いていないものや、知らないロールがあれば、ここで失敗する
              $out/bin/garenne skill build mods/skills $out/share/garenne/presets
              rm -f $out/share/garenne/mods/garenne-claude/hooks/*.test.ts
            '';
            meta = {
              description = "garenne の本体と CLI";
              mainProgram = "garenne";
            };
          }
        );

        garenne-pty = (rust pkgs).craneLib.buildPackage (
          (rust pkgs).common
          // {
            pname = "garenne-pty";
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./crates
              ];
            };
            # 端末の状態を覚える子(garenne-vt)も、隣に置く
            cargoExtraArgs = "--locked -p garenne-pty -p garenne-vt";
            nativeCheckInputs = [ pkgs.unixtools.ps ];
            postCheck = "sh ${./scripts/left-procs.sh}";
            meta = {
              description = "garenne の PTY の持ち手";
              mainProgram = "garenne-pty";
            };
          }
        );

        # テスト用のプロファイルでビルドした garenne・garenne-pty・garenne-vt と、その全部のテスト。release ではビルドしない
        garenne-tested = (rust pkgs).craneLib.mkCargoDerivation (
          (rust pkgs).common
          // {
            pname = "garenne-tested";
            src = garenneSrc pkgs;
            nativeBuildInputs = [
              pkgs.git
              pkgs.unixtools.ps
            ];
            buildPhaseCargoCommand = ''
              # 先に全部を1度にビルドする(コマンドを分けると、順番にしかビルドしない)。結合テストがあるので、バイナリもできる
              cargo test --profile ci --locked -p garenne -p garenne-pty -p garenne-vt --no-run
              threads=$(( NIX_BUILD_CORES > 8 ? NIX_BUILD_CORES : 8 ))
              cargo test --profile ci --locked -p garenne-pty -p garenne-vt
              GARENNE_PTY_BIN="$PWD/target/ci/garenne-pty" cargo test --profile ci --locked -p garenne -- --test-threads="$threads"
              sh ${./scripts/left-procs.sh}
            '';
            doInstallCargoArtifacts = false;
            installPhaseCommand = ''
              mkdir -p $out/bin
              cp target/ci/{garenne,garenne-pty,garenne-vt} $out/bin/
              # 渡すロールが書いていないものや、知らないロールがあれば、ここで失敗する
              $out/bin/garenne skill build mods/skills "$TMPDIR/presets"
            '';
            meta.description = "テスト用にビルドした garenne と、そのテスト";
          }
        );

        # マージの前に確かめるもの(.github/workflows/ci.yml)。時間のかかる release のビルドと、それを使う検査は入れない。
        # それは、main に入ったあとに `nix flake check` で確かめる
        before-merge =
          let
            system = pkgs.stdenv.hostPlatform.system;
            checks = self.checks.${system};
          in
          pkgs.linkFarm "garenne-before-merge" {
            garenne = self.packages.${system}.garenne-tested;
            accept-mcp = acceptMcp pkgs self.packages.${system}.garenne-tested;
            # spec は、変わったときだけ、別に動かす(scripts/ci-spec-changed.sh)
            inherit (checks) third-party-licenses test-trust;
          };

        # CI のキャッシュに入れるもの:自分のコードを含まない、外の部品だけ(.github/workflows/cache.yml)。場所を書いただけのファイルで、
        # これを組み立てると、下に書いたものが全部そろう
        ci-deps =
          let
            vt = libghostty-vt pkgs;
            inherit ((rust pkgs).common) cargoArtifacts;
          in
          pkgs.writeText "garenne-ci-deps" (
            pkgs.lib.concatLines (
              map (o: "${vt.${o}}") vt.outputs
              ++ [
                "${cargoArtifacts}"
                "${cargoArtifacts.cargoVendorDir}"
              ]
            )
          );

        default = pkgs.writeShellApplication {
          name = "garenne-spec-check";
          runtimeInputs = [
            pkgs.quint
            pkgs.alloy6
            pkgs.jq
            pkgs.gnugrep
            pkgs.coreutils
          ];
          # 引数を省いたときは、この版のモデルを検査する(チェックアウトの外から nix run しても動く)
          text = ''
            : "''${GARENNE_SPEC_DIR:=${specSrc pkgs}}"
            export GARENNE_SPEC_DIR
          ''
          + builtins.readFile ./spec/check.sh;
        };
      });

      apps = forAllSystems (pkgs: {
        garenne = {
          type = "app";
          meta.description = "garenne の本体と CLI";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.garenne}/bin/garenne";
        };
        garenne-pty = {
          type = "app";
          meta.description = "garenne の PTY の持ち手";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.garenne-pty}/bin/garenne-pty";
        };
        default = {
          type = "app";
          meta.description = "garenne の設計のモデルを検査する";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/garenne-spec-check";
        };
      });

      checks = forAllSystems (pkgs: {
        # 持ち手のビルドと試験(cargo test はビルドの中で流れる)
        garenne-pty = self.packages.${pkgs.stdenv.hostPlatform.system}.garenne-pty;
        garenne = self.packages.${pkgs.stdenv.hostPlatform.system}.garenne;
        ${if pkgs.stdenv.hostPlatform.isDarwin then "garenne-portable" else null} = portable pkgs;
        # 配るバイナリに入る部品が、全部、ライセンスの一覧にあるか
        third-party-licenses = (licenses pkgs).check;
        accept-mcp = acceptMcp pkgs self.packages.${pkgs.stdenv.hostPlatform.system}.garenne;
        # テストを信頼できるかを数で出す道具(scripts/test-trust.py)の、判定の試験
        test-trust = pkgs.runCommand "garenne-test-trust" { } ''
          cp ${./scripts/test-trust.py} test-trust.py
          cp ${./scripts/test-trust-test.py} test-trust-test.py
          ${pkgs.python3}/bin/python3 test-trust-test.py
          touch "$out"
        '';
        spec =
          pkgs.runCommand "garenne-spec"
            {
              nativeBuildInputs = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
            }
            ''
              export HOME="$TMPDIR"
              cp -r ${specSrc pkgs} "$TMPDIR/spec"
              chmod -R u+w "$TMPDIR/spec"
              cd "$TMPDIR"
              garenne-spec-check spec
              touch "$out"
            '';
      });

      devShells = forAllSystems (
        pkgs:
        let
          shell =
            packages:
            pkgs.mkShell {
              buildInputs = [ (libghostty-vt pkgs) ];
              LIBGHOSTTY_VT_LIB = "${pkgs.lib.getLib (libghostty-vt pkgs)}/lib";
              # cc crate がいつも渡す --target への注意を止める
              NIX_CC_WRAPPER_SUPPRESS_TARGET_WARNING = "1";
              packages = [
                pkgs.cargo
                pkgs.rustc
              ]
              ++ packages;
            };
        in
        {
          default = shell [
            pkgs.clippy
            pkgs.rustfmt
            pkgs.quint
            pkgs.tlaplus
            pkgs.alloy6
          ];
          # 守りの試験が間違いに気付くかを測る(scripts/mutants.sh)
          mutants = shell [
            pkgs.cargo-mutants
            pkgs.git
          ];
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
