#!/usr/bin/env bash
# 画面を release でビルドし、Garenne.app に包む(Finder や Dock から立ち上げられるように)。
#
# 画面は Xcode と macOS の SDK でビルドするので、Nix の純粋なビルドにはしない(scripts/ghosttykit.sh と同じ)。
# 本体と持ち手は、nix build .#garenne の結果を app/build/garenne-result に置き、その場所を
# Info.plist の独自のキー(GarenneGARENNE_BIN・GarenneGARENNE_PTY)に書く。画面だけが読み、環境変数にはしない
# (ペインのシェルに受け継がれないように)。新しい本体を使うには、包み直す。そこに無ければ、画面は PATH から探す。
# 署名はアドホック(この Mac で動かすだけのため)。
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

# 本体と持ち手は、このスクリプトだけが書くリンクに置く(リポジトリの result は、ただの nix build で別のものを指すので)
mkdir -p "$root/app/build"
link="$root/app/build/garenne-result"
(cd "$root" && nix build .#garenne -o "$link")
for p in garenne garenne-pty; do
  if [ ! -x "$link/bin/$p" ]; then
    echo "$link/bin/$p が無い" >&2
    exit 1
  fi
done

(cd "$root/app" && swift build -c release)
bin="$(cd "$root/app" && swift build -c release --show-bin-path)/Garenne"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/crates/garenne/Cargo.toml" | head -n 1)"
xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }

# 一時の場所に組み立ててから置き換える(途中で止まっても、前のアプリを壊さない)
tmp="$dest.tmp"
rm -rf "$tmp"
mkdir -p "$tmp/Contents/MacOS"
cp "$bin" "$tmp/Contents/MacOS/Garenne"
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
  <key>CFBundleShortVersionString</key><string>$(xml "${version:-0.0.0}")</string>
  <key>CFBundleVersion</key><string>$(xml "${version:-0.0.0}")</string>
  <key>LSMinimumSystemVersion</key><string>26.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>GarenneGARENNE_BIN</key><string>$(xml "$link/bin/garenne")</string>
  <key>GarenneGARENNE_PTY</key><string>$(xml "$link/bin/garenne-pty")</string>
</dict>
</plist>
PLIST
codesign --force --sign - --timestamp=none "$tmp"
rm -rf "$dest"
mv "$tmp" "$dest"
# LaunchServices に、書き換えた Info.plist を読み直させる。lsregister は PATH に無く、macOS のこの場所にしか無い
# (Nix のビルドではない、この Mac で包むだけのスクリプトなので、決まった場所で呼ぶ)
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$dest" || true
echo "$dest"
