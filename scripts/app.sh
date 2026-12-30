#!/usr/bin/env bash
# 画面を release でビルドし、Garenne.app に包む(Finder や Dock から立ち上げられるように)。
#
# 画面は Xcode と macOS の SDK でビルドするので、Nix の純粋なビルドにはしない(scripts/ghosttykit.sh と同じ)。
# 本体と持ち手は、nix build .#garenne の結果の store の場所を、Info.plist の独自のキー
# (GarenneGARENNE_BIN・GarenneGARENNE_PTY)に書く。画面だけが読み、環境変数にはしない(ペインのシェルに受け継がれない
# ように)。新しい本体を使うには、包み直す。そこに無ければ、画面は PATH から探す。
# 署名はアドホック(この Mac で動かすだけのため)。
#
# 置き場が ~/Applications か /Applications の下なら、使うアプリとみなす:替える前に、前の版に戻せるかを出し、前のアプリを
# 残してから置く(scripts/app-swap.sh)。失うものがあるか、分からなければ、GARENNE_NO_WAY_BACK=1 を付けない限り、置かずに終わる
# (終了コード 4 か 3)。戻すのは `<データの置き場>/apps/back`。
#
# 使い方: scripts/app.sh [置き場](既定は app/build/Garenne.app)
# 要るもの: scripts/ghosttykit.sh で作った app/Frameworks/GhosttyKit.xcframework
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dest="${1:-$root/app/build/Garenne.app}"
case "$dest" in
  *.app) ;;
  *) echo "置き場は .app で終わる名前にする: $dest" >&2; exit 2 ;;
esac

if [ ! -d "$root/app/Frameworks/GhosttyKit.xcframework" ]; then
  echo "GhosttyKit が無い。先に scripts/ghosttykit.sh を流す" >&2
  exit 1
fi

# 本体と持ち手は、nix build .#garenne の結果の store の場所を Info.plist に書く(リンクの場所を書くと、あとで
# 流したときに、前に包んだアプリの本体まで差し替わるので)。store から消されないように、置き場ごとに GC root の
# リンクを app/build/roots/ に置く(包み終えてから差し替える)
mkdir -p "$root/app/build/roots"
gcroot="$root/app/build/roots/$(printf '%s' "$dest" | shasum -a 256 | cut -c1-16)"
# 包み終えるまでのあいだ(swift build に時間がかかる)も store から消されないように、まず仮の GC root を置く
store="$(cd "$root" && nix build .#garenne -o "$gcroot.new" --print-out-paths)"
for p in garenne garenne-pty garenne-vt; do
  if [ ! -x "$store/bin/$p" ]; then
    echo "$store/bin/$p が無い" >&2
    exit 1
  fi
done

used=
case "$dest" in "$HOME/Applications/"* | /Applications/*) used=1 ;; esac
# 組み立てる前に言う(アプリの組み立ては長いので)
if [ -n "$used" ]; then
  code=0
  "$root/scripts/app-swap.sh" check "$store/bin/garenne" "$dest" >&2 || code=$?
  if [ "$code" != 0 ] && [ -z "${GARENNE_NO_WAY_BACK:-}" ]; then
    echo "置かずに終わる。分かったうえで替えるなら、GARENNE_NO_WAY_BACK=1 を付けて流し直す" >&2
    rm -f "$gcroot.new"
    exit "$code"
  fi
fi

(cd "$root/app" && swift build -c release)
bin="$(cd "$root/app" && swift build -c release --show-bin-path)/Garenne"
# 無いと、アプリが立てた子のどれかが落ちたときに、アプリも終わる(わけは app/Package.swift)
if ! nm "$bin" | grep ' T _catch_exception_raise$' > /dev/null; then
  echo "catch_exception_raise が $bin に無い(app/Package.swift の -u を確かめる)" >&2
  exit 1
fi

# 版は、本体と同じもの(コミットの日とコミット。例:2026.12.29 (f02611e))
version="$(cat "$store/share/garenne/version")"
build="$(cat "$store/share/garenne/build")"
# git に足していないファイルは、Nix からは見えないが、swift build には入る。あれば、未コミットの印を付ける
if [ -n "$(git -C "$root" status --porcelain)" ]; then
  case "$version" in *-dirty\)) ;; *) version="${version%)}-dirty)" ;; esac
fi
xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

# 一時の場所に組み立ててから置き換える(途中で止まっても、前のアプリを壊さない)
tmp="$dest.tmp"
rm -rf "$tmp"
mkdir -p "$tmp/Contents/MacOS"
cp "$bin" "$tmp/Contents/MacOS/Garenne"
# アイコン:app/Icon/AppIcon.png(角を丸めて影を付けた 1024px)から、macOS の sips と iconutil で .icns を作る
# (元の絵は app/Icon/artwork.png。Codex の画像生成で作った)
mkdir -p "$tmp/Contents/Resources"
iconset="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/app/Icon/AppIcon.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$root/app/Icon/AppIcon.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$tmp/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"
# garenne:// のリンクは、アプリの置き場に包んだものだけが受ける(作業場所で包んだものにも付けると、macOS がそちらを開きうる)
urls=
case "$used" in
  1)
    urls='<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>io.github.shiroinock.garenne.quote</string><key>CFBundleURLSchemes</key><array><string>garenne</string></array></dict></array>'
    ;;
esac
cat > "$tmp/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>Garenne</string>
  <key>CFBundleIdentifier</key><string>io.github.shiroinock.garenne</string>
  <key>CFBundleName</key><string>Garenne</string>
  <key>CFBundleDisplayName</key><string>Garenne</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$(xml "${version%% *}")</string>
  <key>CFBundleVersion</key><string>$(xml "$build")</string>
  <key>GarenneVersion</key><string>$(xml "$version")</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>26.0</string>
  <key>NSHighResolutionCapable</key><true/>
  $urls
  <key>GarenneGARENNE_BIN</key><string>$(xml "$store/bin/garenne")</string>
  <key>GarenneGARENNE_PTY</key><string>$(xml "$store/bin/garenne-pty")</string>
</dict>
</plist>
PLIST
codesign --force --sign - --timestamp=none "$tmp"
if [ -n "$used" ]; then
  "$root/scripts/app-swap.sh" install "$tmp" "$dest"
  rm -rf "$tmp"
else
  rm -rf "$dest"
  mv "$tmp" "$dest"
fi
# このアプリが使う本体を、store から消されないようにする(置き場ごとの GC root)
(cd "$root" && nix build "$store" -o "$gcroot")
rm -f "$gcroot.new"
printf '%s\n' "$dest" > "$gcroot.dest"
# LaunchServices に、書き換えた Info.plist を読み直させる。lsregister は PATH に無く、macOS のこの場所にしか無い
# (Nix のビルドではない、この Mac で包むだけのスクリプトなので、決まった場所で呼ぶ)
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$dest" || true
echo "$dest"
