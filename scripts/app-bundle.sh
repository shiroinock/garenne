#!/usr/bin/env bash
# 組み立てた画面を .app に包む(scripts/app.sh と scripts/release.sh が使う)。
#
# 使い方: scripts/app-bundle.sh <画面の実行ファイル> <できる .app> <版> <CFBundleVersion> --licenses <一覧> [--core <本体のフォルダ>] [--links] [--ghostty <share>]
#   --licenses  第三者の部品のライセンスの一覧(本体の share/garenne/third-party-licenses.txt)を、中に入れる。無いか空なら落ちる
#   --core   本体と持ち手の場所(その bin/garenne と bin/garenne-pty)を Info.plist に書く。無ければ書かない(リリースは、入れる
#            場所を知らずに作るので)
#   --links  garenne:// のリンクを受ける
#   --ghostty  scripts/ghosttykit.sh が置いたテーマ・シェルの統合・terminfo を、中に入れる(それを流していない Mac でも動くように)
# 署名はアドホック。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
[ $# -ge 4 ] || { echo "使い方: app-bundle.sh <実行ファイル> <.app> <版> <CFBundleVersion> --licenses <一覧> [--core <フォルダ>] [--links]" >&2; exit 2; }
bin="$1" app="$2" version="$3" build="$4"
shift 4
core='' urls='' ghostty='' licenses=''
while [ $# -gt 0 ]; do
  case "$1" in
    --core) core="$2"; shift 2 ;;
    --licenses) licenses="$2"; shift 2 ;;
    --ghostty) ghostty="$2"; shift 2 ;;
    --links)
      urls='<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>io.github.shiroinock.garenne.quote</string><key>CFBundleURLSchemes</key><array><string>garenne</string></array></dict></array>'
      shift
      ;;
    *) echo "知らない指定: $1" >&2; exit 2 ;;
  esac
done
case "$app" in *.app | *.app.tmp) ;; *) echo ".app を渡す: $app" >&2; exit 2 ;; esac
[ -s "$licenses" ] || { echo "部品のライセンスの一覧が無いか、空: $licenses" >&2; exit 1; }
[ ! -e "$app" ] || { echo "もうある: $app" >&2; exit 1; }

# 無いと、アプリが立てた子のどれかが落ちたときに、アプリも終わる(わけは app/Package.swift)
if ! nm "$bin" | grep ' T _catch_exception_raise$' > /dev/null; then
  echo "catch_exception_raise が $bin に無い(app/Package.swift の -u を確かめる)" >&2
  exit 1
fi
xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
places=
[ -z "$core" ] || places="<key>GarenneGARENNE_BIN</key><string>$(xml "$core/bin/garenne")</string>
  <key>GarenneGARENNE_PTY</key><string>$(xml "$core/bin/garenne-pty")</string>"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/Garenne"
cp "$licenses" "$app/Contents/Resources/third-party-licenses.txt"
if [ -n "$ghostty" ]; then
  # terminfo は、Ghostty が share/ghostty の隣に探す
  mkdir -p "$app/Contents/Resources/ghostty/share"
  # シェルの統合は入れない。画面は使わず(GhosttyRuntime.swift の shell-integration = none)、GPL のファイルがある
  tar -C "$ghostty" --exclude 'ghostty/shell-integration' -cf - ghostty terminfo | tar -C "$app/Contents/Resources/ghostty/share" -xf -
  cp "$root/app/ThirdParty/ghostty/LICENSE" "$app/Contents/Resources/ghostty/LICENSE"
fi
# アイコン:app/Icon/AppIcon.png(角を丸めて影を付けた 1024px)から、macOS の sips と iconutil で .icns を作る
# (元の絵は app/Icon/artwork.png。Codex の画像生成で作った)
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
iconset="$work/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/app/Icon/AppIcon.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$root/app/Icon/AppIcon.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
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
  <!-- 画面の並びが読めなくても、立っているシェルを止めない(scripts/app-swap.sh が、この印の無い版に戻すときに気を付ける) -->
  <key>GarenneKeepsShells</key><true/>
  $urls
  $places
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
