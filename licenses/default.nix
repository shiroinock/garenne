# 配るもの(Garenne.app とリリースの tar.gz)に入れる、第三者の部品のライセンスの一覧。
#
# - Rust の部品:Cargo.lock から、組み立てのたびに cargo-about で作る。ソースは crane が取っておいたものを使い、ネットワークへ出ない
# - Rust の標準ライブラリ:同じ版の rustc のソースから、同じように作る
# - Ghostty(GhosttyKit・libghostty-vt)とその中のもの:ソースを全部取るのに時間がかかるので、licenses/ghostty.nix で作ったものを
#   licenses/ghostty.txt に置いておく。Ghostty の版が変わったのに作り直していなければ、check が落ちる
{
  pkgs,
  cargoVendorDir,
  ghosttyRev,
}:
let
  # 自分のコードが変わっても作り直さないよう、Cargo.toml と Cargo.lock だけを使う
  src = pkgs.lib.fileset.toSource {
    root = ../.;
    fileset = pkgs.lib.fileset.unions [
      ../Cargo.lock
      (pkgs.lib.fileset.fileFilter (f: f.name == "Cargo.toml") ../.)
    ];
  };
  setup = ''
    export CARGO_HOME="$TMPDIR/cargo"
    mkdir -p "$CARGO_HOME"
    cp ${cargoVendorDir}/config.toml "$CARGO_HOME/config.toml"
    cp -r ${src} "$TMPDIR/src"
    chmod -R u+w "$TMPDIR/src"
    cd "$TMPDIR/src"
    # cargo は、コードのファイルが無いと Cargo.toml を読まない
    for c in crates/*; do mkdir "$c/src" && touch "$c/src/lib.rs"; done
  '';
  # 標準ライブラリのソースを、cargo で読めるように置く
  std = ''
    std=${pkgs.rustPlatform.rustLibSrc}
    cp -r "$std" "$TMPDIR/std"
    chmod -R u+w "$TMPDIR/std"
    mkdir "$TMPDIR/std-cargo"
    printf '[source.crates-io]\nreplace-with = "vendor"\n[source.vendor]\ndirectory = "%s/vendor"\n' "$std" > "$TMPDIR/std-cargo/config.toml"
  '';
in
rec {
  list =
    pkgs.runCommand "garenne-third-party-licenses.txt"
      {
        nativeBuildInputs = [
          pkgs.cargo
          pkgs.rustc
          pkgs.cargo-about
          pkgs.jq
        ];
        # 組み立てた場所のパスが入ったら、ここで落ちる
        allowedReferences = [ ];
      }
      ''
        ${setup}
        cargo-about generate --workspace --frozen --fail --format json -c ${./rust.toml} -o "$TMPDIR/rust.json"

        ${std}
        # sysroot など、license の欄を持たない部品があるので、--fail は付けない(Rust のプロジェクトのもので、下に文を添える)
        CARGO_HOME="$TMPDIR/std-cargo" RUSTC_BOOTSTRAP=1 cargo-about generate --offline --features backtrace,panic-unwind \
          --format json -m "$TMPDIR/std/sysroot/Cargo.toml" -c ${./rust-std.toml} -o "$TMPDIR/std.json"

        {
          cat ${./head.txt}
          printf '\n\n######## 1. Rust の部品 ########\n\n'
          jq -r --argjson std false -f ${./render.jq} "$TMPDIR/rust.json"
          printf '\n######## 2. Rust の標準ライブラリ(%s) ########\n\n' "$(rustc --version | cut -d' ' -f1,2)"
          echo 'Copyright (c) The Rust Project Contributors(下の、著作権者の欄が空いている文は、これで読む)'
          echo
          jq -r --argjson std true -f ${./render.jq} "$TMPDIR/std.json"
          for f in compiler-builtins/LICENSE.txt compiler-builtins/libm/LICENSE.txt backtrace/LICENSE-MIT \
            stdarch/LICENSE-MIT portable-simd/LICENSE-MIT; do
            printf '%s\n%s\n\n' "$(printf '=%.0s' {1..80})" "library/$f:"
            cat "$std/$f"
            echo
          done
          printf '\n######## 3. Ghostty と、その中の部品 ########\n\n'
          cat ${./ghostty.txt}
        } > "$out"
      '';

  # 一覧に、配るものに入る部品が全部あり、どれにも文があるか。わざと1つ抜いて落ちるかも、組み立てのたびに見る
  check =
    pkgs.runCommand "third-party-licenses"
      {
        nativeBuildInputs = [
          pkgs.cargo
          pkgs.rustc
          pkgs.python3
        ];
      }
      ''
        ${setup}
        # cargo-about とは別に、cargo tree で数える。1行は「名前 v版」で、garenne 自身のものは後ろに場所が付く
        for target in aarch64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
          cargo tree --frozen --workspace -e normal --target "$target" --prefix none --format '{p}'
        done > "$TMPDIR/tree"
        awk 'NF && $3 !~ /^\(\// { sub(/^v/, "", $2); print $1, $2 }' "$TMPDIR/tree" | sort -u > "$TMPDIR/rust"
        # 標準ライブラリは、中の部品(core・std など。場所が付く)も数える
        ${std}
        (cd "$TMPDIR/std/sysroot" && CARGO_HOME="$TMPDIR/std-cargo" RUSTC_BOOTSTRAP=1 cargo tree --offline --features backtrace,panic-unwind \
          -e normal --target aarch64-apple-darwin --prefix none --format '{p}') \
          | awk 'NF { sub(/^v/, "", $2); print $1, $2 }' | sort -u > "$TMPDIR/std-parts"
        python3 ${./check.py} ${list} "$TMPDIR/rust" "$TMPDIR/std-parts" ${./ghostty.nix} ${ghosttyRev}
        touch "$out"
      '';
}
