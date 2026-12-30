# licenses/ghostty.txt(Ghostty と、その中の部品のライセンス)を、固定した版のソースから作る。
#
# Ghostty の版を上げたら、src/build/SharedDeps.zig などで入る部品の増減を見て下の表を直し、作り直す:
#   nix build .#ghostty-licenses && cp result licenses/ghostty.txt
# 外のソースを全部取るので数分かかる。毎回の組み立てでは作らず、版が合っているかだけを確かめる(licenses/default.nix の check)。
{
  pkgs,
  ghostty,
  # Ghostty が使う外のソース(名前は build.zig.zon のハッシュ)
  deps,
}:
let
  raw =
    path: hash:
    pkgs.fetchurl {
      url = "https://raw.githubusercontent.com/${path}";
      inherit hash;
    };
  # ソースに文が入っていないものだけ、元のリポジトリから、版を決めて取る
  themes = raw "mbadolato/iTerm2-Color-Schemes/release-20261019-151001-86a776d/LICENSE" "sha256-I3MWhhS1J0lN/5nrOTAkYIIW23n2h9WLrUIPbB4K0ZI=";
  chromium = raw "chromium/chromium/140.0.7339.0/LICENSE" "sha256-NozKEQa+mdOezTKjjYMFWF2AKkde/7ZjgLkf/JvPcJs=";
  simdutf = raw "simdutf/simdutf/v9.0.0/LICENSE-MIT" "sha256-/I28BOA61O/AimR//n+ZW4EalbwEwOhaVtUnfGWT+l8=";
  # ImGui のソースには、著作権者と「MIT」としか書いていない。本文は、作者のリポジトリのもの
  proggy = raw "bluescan/proggyfonts/139ec08a38096161291792313ef5803fc4f0e37b/LICENSE" "sha256-/mHQad8wPGl+BCAPX4IywssJ3TVy9DV7MjRp99WS0UI=";
  uucode = "jacobsandlund/uucode/ea62149739404a73c202b48a33bf6dd2af4bd9b0/licenses";
  hoehrmann = raw "${uucode}/LICENSE_Bjoern_Hoehrmann" "sha256-3iGc7OkyqtWoF792M5PY0UnTeKFdKtUyDjMx6sB2Jt0=";
  unicode = raw "${uucode}/LICENSE_unicode" "sha256-HtpaOwJocMc3si6LzUlUM4YSx5DbaIJC4AP0Gk+pUXU=";
in
pkgs.runCommand "ghostty-licenses.txt" { allowedReferences = [ ]; } ''
  g=${ghostty}
  d=${deps}
  # part <名前> <どこに入るか・ライセンス・元の場所> <文のファイル>…
  part() {
    local name="$1" about="$2" f
    shift 2
    printf '%s\n%s\n  %s\n\n' "$(printf '=%.0s' {1..80})" "$name" "$about"
    for f in "$@"; do
      [ -s "$f" ] || { echo "ライセンスの文が無い: $name $f" >&2; exit 1; }
      tr -d '\r' < "$f"
      echo
    done
  }
  # ソースの中に書かれた文(はじめの行と終わりの行の目印で切り出す)
  cut_text() { sed -n "/$2/,/$3/p" "$1" > "$4"; [ -s "$4" ] || { echo "切り出せない: $1" >&2; exit 1; }; }
  t="$TMPDIR"
  cut_text "$g/src/stb/stb_image.h" 'ALTERNATIVE A - MIT' '^SOFTWARE\.' "$t/stb"
  cut_text "$g/src/lib/compat/README.md" 'The MIT License (Expat)' 'THE SOFTWARE\.$' "$t/zig"
  cut_text "$g/pkg/README.md" '^Copyright' 'SOFTWARE\.$' "$t/pkg"
  sentry="$d/N-V-__8AAPlZGwBEa-gxrcypGBZ2R8Bse4JYSfo_ul8i2jlG"
  cut_text "$sentry/vendor/mpack.c" 'The MIT License' ' SOFTWARE\.$' "$t/mpack"
  cut_text "$sentry/vendor/jsmn.h" 'MIT License' ' SOFTWARE\.$' "$t/jsmn"
  cut_text "$sentry/vendor/stb_sprintf.h" 'ALTERNATIVE A - MIT' '^SOFTWARE\.' "$t/stb_sprintf"
  imgui="$d/N-V-__8AAEbOfQBnvcFcCX2W5z7tDaN8vaNZGamEQtNOe0UI"
  # 著作権者が変わっていないか(変わっていれば、proggy の版を見直す)
  grep -qF 'Copyright (c) 2004, 2005 Tristan Grimmer' "$imgui/imgui_draw.cpp"
  grep -qF 'Copyright (c) 2004, 2005 Tristan Grimmer' ${proggy}
  cut_text "$g/src/shell-integration/zsh/ghostty-integration" 'Based on' 'along with this program' "$t/kitty"
  freetype="$d/N-V-__8AAKLKpwC4H27Ps_0iL3bPkQb-z6ZVSrB-x_3EEkub"
  gettext="$d/N-V-__8AADcZkgn4cMhTUpIz6mShCKyqqB-NBtf_S2bHaTC-"
  # FTL が、使っていることを書くよう求めている文(年は、2.13.2 のソースにあるもの)
  printf 'Portions of this software are copyright (c) 2023 The FreeType Project (www.freetype.org).  All rights reserved.\n' > "$t/freetype"
  tar -xOf ${pkgs.xorg-rgb.src} --wildcards '*/COPYING' > "$t/rgb"

  {
    echo "Ghostty のコミット:${ghostty.rev}"
    echo "ソース:https://github.com/ghostty-org/ghostty(外のソースの場所は、その build.zig.zon と pkg/*/build.zig.zon)"
    echo
    part Ghostty "アプリと本体・MIT" "$g/LICENSE"
    part "Ghostty の pkg/(部品をつなぐコード)" "アプリと本体・MIT" "$t/pkg"
    part "Zig の標準ライブラリと compiler-rt" "アプリと本体・MIT・https://ziglang.org" "$t/zig"
    part uucode "アプリと本体・MIT・https://github.com/jacobsandlund/uucode" "$d"/uucode-*/LICENSE.md ${unicode}
    part "UTF-8 の復号器(Bjoern Hoehrmann)" "アプリと本体・MIT・http://bjoern.hoehrmann.de/utf-8/decoder/dfa/" ${hoehrmann}
    part "X11 の色の名前(rgb.txt)" "アプリと本体・MIT/X11・https://gitlab.freedesktop.org/xorg/app/rgb" "$t/rgb"
    part simdutf "アプリと本体・MIT(Apache-2.0 も選べる)・https://github.com/simdutf/simdutf" ${simdutf}
    part Highway "アプリと本体・BSD-3-Clause(Apache-2.0 も選べる)・https://github.com/google/highway" "$d/N-V-__8AAGmZhABbsPJLfbqrh6JTHsXhY6qCaLAQyx25e0XE/LICENSE-BSD3"
    part Wuffs "アプリと本体・MIT(Apache-2.0 も選べる)・https://github.com/google/wuffs" "$d/N-V-__8AAP5JWgCGP_AD0teWpa4krRvE9VPZzvviGdbmN4jI/LICENSE-MIT"
    part "Chromium のキーの表" "アプリ・BSD-3-Clause・https://www.chromium.org" ${chromium}
    part libxev "アプリ・MIT・https://github.com/mitchellh/libxev" "$d"/libxev-*/LICENSE
    part libvaxis "アプリ・MIT・https://github.com/rockorager/libvaxis" "$d"/vaxis-*/LICENSE
    part zf "アプリ・MIT・https://github.com/natecraddock/zf" "$d"/zf-*/LICENSE
    part zig-objc "アプリ・MIT・https://github.com/mitchellh/zig-objc" "$d"/zig_objc-*/LICENSE
    part z2d "アプリ・MPL-2.0(手を加えていない)・ソース:https://github.com/vancluever/z2d の 40af3e84a4e15a9f31d126b3f281f23ce6a3dae5" "$d"/z2d-*/LICENSE
    part FreeType "アプリ・FreeType License(FTL)を選ぶ・https://freetype.org" "$t/freetype" "$freetype/LICENSE.TXT" "$freetype/docs/FTL.TXT" "$freetype/src/bdf/README" "$freetype/src/pcf/README"
    part HarfBuzz "アプリ・Old MIT・https://github.com/harfbuzz/harfbuzz" "$d/N-V-__8AAG02ugUcWec-Ndp-i7JTsJ0dgF8nnJRUInkGLG7G/COPYING"
    part libpng "アプリ・libpng-2.0・http://www.libpng.org" "$d/N-V-__8AAJrvXQCqAT8Mg9o_tk6m0yf5Fz-gCNEOKLyTSerD/LICENSE"
    part zlib "アプリ・Zlib・https://zlib.net" "$d/N-V-__8AAB0eQwD-0MdOEBmz7intriBReIsIDNlukNVoNu6o/LICENSE"
    part Oniguruma "アプリ・BSD-2-Clause・https://github.com/kkos/oniguruma" "$d/N-V-__8AAHjwMQDBXnLq3Q2QhaivE0kE2aD138vtX2Bq1g7c/COPYING"
    part glslang "アプリ・BSD-3-Clause ほか・https://github.com/KhronosGroup/glslang" "$d/N-V-__8AABzkUgISeKGgXAzgtutgJsZc0-kkeqBBscJgMkvy/LICENSE.txt"
    part SPIRV-Cross "アプリ・Apache-2.0・https://github.com/KhronosGroup/SPIRV-Cross" "$d/N-V-__8AANb6pwD7O1WG6L5nvD_rNMvnSc9Cpg1ijSlTYywv/LICENSE"
    part sentry-native "アプリ・MIT・https://github.com/getsentry/sentry-native" "$sentry/LICENSE"
    part "MPack(sentry-native の中)" "アプリ・MIT・https://github.com/ludocode/mpack" "$t/mpack"
    part "jsmn(sentry-native の中)" "アプリ・MIT・https://github.com/zserge/jsmn" "$t/jsmn"
    part "stb_sprintf(sentry-native の中)" "アプリ・MIT(パブリックドメインも選べる)・https://github.com/nothings/stb" "$t/stb_sprintf"
    part Breakpad "アプリ・BSD-3-Clause ほか・https://chromium.googlesource.com/breakpad/breakpad" "$d/N-V-__8AALw2uwF_03u4JRkZwRLc3Y9hakkYV7NKRR9-RIZJ/LICENSE"
    part "Dear ImGui と Dear Bindings" "アプリ・MIT・https://github.com/ocornut/imgui https://github.com/dearimgui/dear_bindings" "$imgui/LICENSE.txt"
    part "ProggyClean(Dear ImGui の中のフォント)" "アプリ・MIT・https://github.com/bluescan/proggyfonts" ${proggy}
    part "stb_image・stb_image_resize" "アプリ・MIT(パブリックドメインも選べる)・https://github.com/nothings/stb" "$t/stb"
    part "GNU libintl(gettext 0.24)" "アプリ・LGPL-2.1-or-later・ソース:https://deps.files.ghostty.org/gettext-0.24.tar.gz" "$gettext/gettext-runtime/intl/COPYING.LIB"
    part "LLVM の libc++" "アプリ(ヘッダーから入る分)・Apache-2.0 WITH LLVM-exception・https://libcxx.llvm.org" ${pkgs.zig_0_17}/lib/zig/libcxx/LICENSE.TXT
    part "JetBrains Mono" "アプリ・OFL-1.1・https://github.com/JetBrains/JetBrainsMono" "$d/N-V-__8AAIC5lwAVPJJzxnCAahSvZTIlG-HhtOvnM1uh-66x/OFL.txt"
    part "Nerd Fonts(Symbols Only)" "アプリ・MIT・https://github.com/ryanoasis/nerd-fonts" "$d/N-V-__8AAMVLTABmYkLqhZPLXnMl-KyN38R8UVYqGrxqO26s/LICENSE"
    part "iTerm2-Color-Schemes(テーマ)" "アプリの Resources/ghostty/share/ghostty/themes・MIT・https://github.com/mbadolato/iTerm2-Color-Schemes" ${themes}
    part "bash-preexec(シェルの統合)" "アプリの Resources/ghostty/share/ghostty/shell-integration/bash/bash-preexec.sh・MIT・https://github.com/rcaloras/bash-preexec" ${pkgs.bash-preexec.src}/LICENSE.md
    part "bash と zsh のシェルの統合(kitty をもとにしたもの)" "アプリの Resources/ghostty/share/ghostty/shell-integration の bash/ghostty.bash・zsh/.zshenv・zsh/ghostty-integration・GPL-3.0-or-later・https://github.com/kovidgoyal/kitty" "$t/kitty" "$gettext/COPYING"
  } > "$out"
''
