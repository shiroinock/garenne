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
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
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

        # GhosttyKit(scripts/ghosttykit.sh)の組み立てに要る、外のソース。zig に取らせると、置いてあるサイトの不調で止まるので、
        # Ghostty が Nix のために用意している一覧(中身のハッシュ付き)から取る
        ghostty-deps = pkgs.callPackage "${ghostty}/build.zig.zon.nix" { };

        # 本体は、セッションを立てるのに持ち手と Claude Code の mod を使うので、どちらも同梱する
        garenne-unversioned = (rust pkgs).craneLib.buildPackage (
          (rust pkgs).common
          // {
            pname = "garenne";
            src = pkgs.lib.fileset.toSource {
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
                ./mods/garenne-claude/.claude-plugin
                ./mods/garenne-claude/hooks
              ];
            };
            # 本体はタスクの worktree を作るのに git を使う(試験でも使う)
            nativeCheckInputs = [ pkgs.git ];
            cargoExtraArgs = "--locked -p garenne -p garenne-pty -p garenne-vt";
            # garenne-pty と garenne-vt の試験は、garenne-pty のほうで流す
            # 持ち手は、上で組み立てた配る物のほうを使う
            checkPhaseCargoCommand = ''
              GARENNE_PTY_BIN="$PWD/target/release/garenne-pty" cargo test --profile ci --locked -p garenne
            '';
            postInstall = ''
              mkdir -p $out/share/garenne/mods
              cp -r mods/garenne-claude $out/share/garenne/mods/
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
            meta = {
              description = "garenne の PTY の持ち手";
              mainProgram = "garenne-pty";
            };
          }
        );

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
            : "''${GARENNE_SPEC_DIR:=${./spec}}"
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
        spec =
          pkgs.runCommand "garenne-spec"
            {
              nativeBuildInputs = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
            }
            ''
              export HOME="$TMPDIR"
              cp -r ${./spec} "$TMPDIR/spec"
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
