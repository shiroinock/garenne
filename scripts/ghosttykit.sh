#!/usr/bin/env bash
# libghostty(GhosttyKit.xcframework)を、固定した版の Ghostty のソースからビルドし、
# app/Frameworks/GhosttyKit.xcframework に置く。
#
# 画面(SwiftUI)は Xcode と macOS の SDK でビルドするので、Nix の純粋なビルドにはしない
# (設計の文書の「4. 構成」の Nix)。zig だけは nixpkgs のものを使う。
# ソースとビルドの置き場は $XDG_CACHE_HOME/garenne/ghostty(版ごと)。
# 同じビルドのリソース(テーマ・シェルの統合・terminfo)は $XDG_DATA_HOME/garenne/ghostty/<版>/share に置き、
# 画面はそこを GHOSTTY_RESOURCES_DIR にする(入っている Ghostty.app の版に頼らない)。
#
# scripts/ghosttykit.sh headers は、組み立てずに、ヘッダーと空のライブラリだけを置く。型を見るのに使う
# (swift build --package-path app -Xlinker -undefined -Xlinker dynamic_lookup)。中身が無いので、できたアプリは動かない。
#
# GitHub の画面のテストで、ビルドしたものを使い回すための口(.github/workflows/cache.yml と app-trial.yml だけが使う。配るものには使わない):
#   ghosttykit.sh key            いまの作り方を表す名前。1つでも変われば別の名前になる
#   ghosttykit.sh pack <ファイル>  置いてあるものを、名前と一緒に1つのファイルにまとめる
#   ghosttykit.sh take <ファイル>  main の cache.yml が署名したものかと、名前が同じかを確かめてから、置く
#
# 要るもの: Xcode(macOS 26 の SDK)と Metal Toolchain(xcodebuild -downloadComponent MetalToolchain)
set -euo pipefail

# Ghostty の版と、そのコミット(タグが動いても同じものを使うように、コミットで確かめる)
# 上げるときは、flake.nix の入力 ghostty(持ち手の端末の解析器)も同じコミットにする(ずれると、開き直したときの折り返しや
# 文字の幅が画面と合わなくなる)
GHOSTTY_TAG="v1.4.0"
GHOSTTY_COMMIT="83fb95624b0439ee660c2679b43b38c8b63769cd"

root="$(cd "$(dirname "$0")/.." && pwd)"
# XDG の値が空か相対パスなら使わない(画面の側と同じ決まり)
xdg() { case "${1:-}" in /*) echo "$1" ;; *) echo "$2" ;; esac; }
cache="$(xdg "${XDG_CACHE_HOME:-}" "$HOME/.cache")/garenne/ghostty/$GHOSTTY_TAG"
src="$cache/src"
dest="$root/app/Frameworks/GhosttyKit.xcframework"
share="$(xdg "${XDG_DATA_HOME:-}" "$HOME/.local/share")/garenne/ghostty/$GHOSTTY_TAG/share"

# 取ってくるだけのものを、通信の失敗に備えて、少し待って3回までやり直す(中身が違うときも落ちるので、結果は変わらない)
fetch() {
  local wait
  for wait in 10 30 60; do
    "$@" && return
    echo "取れなかったので、$wait 秒待ってやり直す: $1" >&2
    sleep "$wait"
  done
  "$@"
}

headers() {
  # 本物が置いてあれば、壊さない
  [ ! -e "$dest" ] || { echo "もうある: $dest" >&2; exit 1; }
  local tmp lib f
  tmp="$(mktemp -d)"
  lib="$tmp/kit/macos-arm64"
  mkdir -p "$lib/Headers"
  for f in ghostty.h module.modulemap; do
    curl -sfL --retry 3 --retry-all-errors "https://raw.githubusercontent.com/ghostty-org/ghostty/$GHOSTTY_COMMIT/include/$f" -o "$lib/Headers/$f"
  done
  # Package.swift が、いつもリンクに要ると指定しているもの。これだけは、無いままにできない
  echo 'int catch_exception_raise(void) { return 0; }' > "$tmp/empty.c"
  xcrun clang -target arm64-apple-macos26.0 -c "$tmp/empty.c" -o "$tmp/empty.o"
  xcrun ar rcs "$lib/libghostty-internal.a" "$tmp/empty.o"
  cat > "$tmp/kit/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AvailableLibraries</key>
	<array>
		<dict>
			<key>BinaryPath</key>
			<string>libghostty-internal.a</string>
			<key>HeadersPath</key>
			<string>Headers</string>
			<key>LibraryIdentifier</key>
			<string>macos-arm64</string>
			<key>LibraryPath</key>
			<string>libghostty-internal.a</string>
			<key>SupportedArchitectures</key>
			<array>
				<string>arm64</string>
			</array>
			<key>SupportedPlatform</key>
			<string>macos</string>
		</dict>
	</array>
	<key>CFBundlePackageType</key>
	<string>XFWK</string>
	<key>XCFrameworkFormatVersion</key>
	<string>1.0</string>
</dict>
</plist>
PLIST
  mkdir -p "$(dirname "$dest")"
  mv "$tmp/kit" "$dest"
  rm -rf "$tmp"
  echo "ヘッダーだけを置いた(できたアプリは動かない): $dest"
}

# 版・ビルドの仕方・zig と外のソース(flake.lock と、flake.nix の ghostty-deps の行)・Xcode。Xcode は、使う場所の名前(…/Xcode_27.3.app/…)で見る
key() {
  case "${DEVELOPER_DIR:-}" in */Xcode_*.app/*) ;; *) echo "DEVELOPER_DIR に、版の付いた Xcode の場所が要る" >&2; exit 1 ;; esac
  (
    cd "$root"
    { cat scripts/ghosttykit.sh flake.lock; grep -F "ghostty-deps = " flake.nix; echo "$DEVELOPER_DIR"; } | shasum -a 256 | cut -c1-40
  ) | sed 's/^/garenne-ghostty-v1-/'
}

pack() {
  local tmp
  [ -d "$dest" ] && [ -d "$share/ghostty/themes" ] || { echo "まとめるものが無い。先にビルドする" >&2; exit 1; }
  tmp="$(mktemp -d)"
  mkdir -p "$tmp/kit" "$(dirname "$1")"
  key > "$tmp/kit/key"
  cp -R "$dest" "$tmp/kit/GhosttyKit.xcframework"
  cp -R "$share" "$tmp/kit/share"
  COPYFILE_DISABLE=1 tar -C "$tmp" --no-xattrs -czf "$1" kit
  rm -rf "$tmp"
}

take() {
  local tmp
  [ ! -e "$dest" ] || { echo "もうある: $dest" >&2; exit 1; }
  # 広げる前に確かめる。合わなければ、使わずに落とす
  gh attestation verify "$1" --repo shiroinock/garenne --signer-workflow shiroinock/garenne/.github/workflows/cache.yml \
    --source-ref refs/heads/main --deny-self-hosted-runners || { echo "main で作ったものと確かめられない: $1" >&2; exit 1; }
  tmp="$(mktemp -d)"
  tar -C "$tmp" -xzf "$1"
  [ "$(cat "$tmp/kit/key")" = "$(key)" ] || { echo "作り方の違うもの: $(cat "$tmp/kit/key")" >&2; exit 1; }
  mkdir -p "$(dirname "$dest")" "$(dirname "$share")"
  rm -rf "$share"
  mv "$tmp/kit/GhosttyKit.xcframework" "$dest"
  mv "$tmp/kit/share" "$share"
  rm -rf "$tmp"
  echo "置いた(main でビルドしたもの): $dest"
}

case "${1:-}" in
  "") ;;
  headers | key) [ $# = 1 ] || { echo "$1 には、何も渡さない" >&2; exit 1; }; "$1"; exit ;;
  pack | take) [ $# = 2 ] || { echo "$1 には、ファイルを1つ渡す" >&2; exit 1; }; "$@"; exit ;;
  *) echo "使い方: ghosttykit.sh [headers | key | pack <ファイル> | take <ファイル>]" >&2; exit 1 ;;
esac

if [ ! -d "$src/.git" ]; then
  # 前の取得が途中で止まって残ったものは消してから、一時の場所に取って置き換える
  rm -rf "$src" "$src.tmp"
  mkdir -p "$cache"
  # git clone は、失敗すると、作りかけのフォルダを自分で片付ける
  fetch git clone --quiet --depth 1 --branch "$GHOSTTY_TAG" https://github.com/ghostty-org/ghostty.git "$src.tmp"
  mv "$src.tmp" "$src"
fi
actual="$(git -C "$src" rev-parse HEAD)"
if [ "$actual" != "$GHOSTTY_COMMIT" ]; then
  echo "Ghostty のコミットが合わない(期待 $GHOSTTY_COMMIT、実際 $actual): $src" >&2
  exit 1
fi

if ! xcrun -sdk macosx metal --version >/dev/null 2>&1; then
  echo "Metal Toolchain が無い。xcodebuild -downloadComponent MetalToolchain で入れる" >&2
  exit 1
fi

# zig はこの版の Ghostty が求める版(0.17)に合っているかを、先に確かめる
want_zig="$(sed -n 's/.*minimum_zig_version = "\([0-9]*\.[0-9]*\)\..*/\1/p' "$src/build.zig.zon")"
have_zig="$(nix shell --inputs-from "$root" nixpkgs#zig -c zig version)"
case "$have_zig" in
  "$want_zig".*) ;;
  *)
    echo "zig の版が合わない(Ghostty $GHOSTTY_TAG は $want_zig、nixpkgs は $have_zig)。flake.lock を戻すか、版を合わせる" >&2
    exit 1
    ;;
esac

# 外のソースは、Ghostty が Nix のために用意している一覧から先に取って置く(flake.nix の ghostty-deps)。取ったものが、一覧と
# build.zig.zon に書いてあるハッシュのどちらかと合わなければ、ここで落ちる。zig に取らせると、置いてあるサイトの不調で止まる
deps="$(fetch nix build "$root#ghostty-deps" --no-link --print-out-paths)"
mkdir -p "$src/zig-pkg"
# 前の写しが途中で止まっていると、Nix の置き場の、書けない権限のまま残っている
chmod -R u+w "$src/zig-pkg"
# 前に取ったものが残っていても、確かめたもので上書きする
cp -Rf "$deps/." "$src/zig-pkg/"
chmod -R u+w "$src/zig-pkg"

# 手元の CPU 向けだけをビルドする(試作なので universal にしない)。翻訳は使わない
(
  cd "$src"
  # zig はこのリポジトリの flake.lock の nixpkgs から取る(手元のレジストリで版が変わらないように)
  # zig は、置いてあるものの中身を確かめ直さないので、足りないものを自分で取りに行かせず、落とす
  nix shell --inputs-from "$root" nixpkgs#zig -c env http_proxy=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 \
    zig build \
    -Dapp-runtime=none \
    -Demit-xcframework=true \
    -Dxcframework-target=native \
    -Demit-macos-app=false \
    -Doptimize=ReleaseFast \
    -Di18n=false
)

rm -rf "$dest"
mkdir -p "$(dirname "$dest")"
cp -R "$src/macos/GhosttyKit.xcframework" "$dest"
echo "置いた: $dest"

rm -rf "$share"
mkdir -p "$(dirname "$share")"
cp -R "$src/zig-out/share" "$share"
echo "置いた: $share"
