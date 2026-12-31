import AppKit
import GarenneLogic
import SwiftUI
import UniformTypeIdentifiers

// 文に書かれた画像(手元のファイルの場所)を、その場に縮めて並べる。質問の説明・知らせ・報告・看板で使う。押すと選び、
// ダブルクリックで、横のペインのビューワーで開く。URL の画像は取りに行かない。

/// 文に書かれた画像
struct Picture: Identifiable {
    /// 書いてあった場所(`~` だけを開いたもの)
    let path: String
    /// 人に見せる名前(同じ名前のものが並ぶときは、見分けの付くところまでフォルダも付ける)
    let name: String
    /// まだ読んでいなければ nil(場所だけを取っておく)
    let thumbnail: CGImage?
    /// 元の画像の、縦横の画素の数。並べた画像を同じ率で縮めるのに使う(縮めて読んだものの数では、率がずれる)
    var pixels: CGSize?
    var id: String { path }

    /// 元の画像の、見せる向きでの画素の数
    static func pixels(_ path: String) -> CGSize? {
        guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
              let p = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let w = p[kCGImagePropertyPixelWidth] as? CGFloat, let h = p[kCGImagePropertyPixelHeight] as? CGFloat else { return nil }
        // 5〜8 は、横倒しで入っている
        return (p[kCGImagePropertyOrientation] as? Int ?? 1) >= 5 ? CGSize(width: h, height: w) : CGSize(width: w, height: h)
    }

    /// `side` は、長い辺の画素の数。読めなければ nil(主スレッドの外で呼ぶ)
    static func thumbnail(_ path: String, side: Int = 800) -> CGImage? {
        guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil) else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(src, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true, kCGImageSourceThumbnailMaxPixelSize: side,
        ] as CFDictionary)
    }
}

/// 画像を挟んだ文
struct PicturedText {
    enum Piece {
        case text(String)
        /// 続けて書いてあった画像
        case pictures([Picture])
    }
    let pieces: [Piece]
    /// 文の中の場所と、代わりに見せる名前
    let names: [String: String]

    /// 1つの文で読む数
    private static let limit = 40
    /// 日本語や空白の入った場所(リンクは ASCII の範囲だけを拾うので)。どこまでが場所かは決めきれないので、読めたものだけを使う。
    /// 重なるものも全部拾えるように、先読みで書く。`~/.local/` のようなフォルダの名前を、拡張子と取り違えない
    private static let loose = try! NSRegularExpression(pattern: "(?<![A-Za-z0-9/._~@-])(?=((?:~/|/)(?!/)[^\\n`\"「」]+?\\.[A-Za-z]{3,5}(?![A-Za-z0-9/])))")

    private static func isImage(_ t: String) -> Bool {
        (t.hasPrefix("/") || t.hasPrefix("~/")) && UTType(filenameExtension: (t as NSString).pathExtension)?.conforms(to: .image) ?? false
    }

    /// 絶対の場所か `~/` で書かれた画像を、書いてある順に。`all` なら、場所かどうかがはっきりしないものも
    private static func paths(_ text: String, all: Bool) -> [String] {
        var out = NoticeText.found(text).map { ($0.0.location, $0.1) }
        if all {
            let s = text as NSString
            out += loose.matches(in: text, range: NSRange(location: 0, length: s.length)).map { ($0.range(at: 1).location, s.substring(with: $0.range(at: 1))) }
        }
        return out.filter { isImage($0.1) }.sorted { $0.0 < $1.0 }.map(\.1)
    }

    /// 読む前の形。画像の場所だけを取っておき、読めたあとに下の札やボタンがずれないようにする(ファイルは見ない)
    static func draft(_ body: String) -> PicturedText? {
        make(body, all: false, read: Dictionary(paths(body, all: false).prefix(limit).map { ($0, (real: $0, image: nil)) }, uniquingKeysWith: { a, _ in a }))
    }

    /// 読める画像が無ければ nil(ファイルを読むので、主スレッドの外で呼ぶ)
    static func make(_ body: String) -> PicturedText? {
        var read: [String: (real: String, image: CGImage?)] = [:]
        for t in paths(body, all: true) where read[t] == nil && read.count < limit {
            let real = ((t as NSString).expandingTildeInPath as NSString).resolvingSymlinksInPath
            // 名前付きパイプなどを開いて止まらないように、ふつうのファイルだけを読む
            guard (try? URL(fileURLWithPath: real).resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile ?? false,
                  let image = Picture.thumbnail(real) else { continue }
            read[t] = (real, image)
        }
        guard let made = make(body, all: true, read: read) else { return nil }
        // 大きく出しても文字が読めるように読み直す
        var large: [String: CGImage] = [:]
        return PicturedText(pieces: made.pieces.map { p in
            guard case .pictures(let row) = p else { return p }
            // 並べる枚数が増えるほど1枚は小さく出るので、読む大きさも減らす
            return .pictures(row.map { one in
                let key = "\(row.count > 1) \(one.path)"
                let image = large[key] ?? Picture.thumbnail(one.path, side: row.count > 1 ? 1600 : 2400)
                large[key] = image
                return Picture(path: one.path, name: one.name, thumbnail: image ?? one.thumbnail, pixels: Picture.pixels(one.path))
            })
        }, names: made.names)
    }

    /// 見分けの付くところまで、上のフォルダを付けた名前
    private static func names(_ paths: Set<String>) -> [String: String] {
        let parts = Dictionary(uniqueKeysWithValues: paths.map { ($0, ($0 as NSString).pathComponents) })
        var out: [String: String] = [:]
        for (p, c) in parts {
            var n = 1
            while n < c.count, parts.contains(where: { $0.key != p && $0.value.suffix(n) == c.suffix(n) }) { n += 1 }
            out[p] = NSString.path(withComponents: Array(c.suffix(n)))
        }
        return out
    }

    /// `read` は、書いてあった場所ごとの、実際の場所と画像
    private static func make(_ body: String, all: Bool, read: [String: (real: String, image: CGImage?)]) -> PicturedText? {
        guard !read.isEmpty else { return nil }
        let full = read.keys.reduce(into: [String: String]()) { $0[$1] = ($1 as NSString).expandingTildeInPath }
        let unique = names(Set(full.values)), names = full.mapValues { unique[$0] ?? $0 }

        // 画像のある行が続くあいだは(空の行を挟んでも)ためて、その後ろに並べる。``` の中では切らない
        var pieces: [Piece] = [], lines: [String] = [], row: [Picture] = [], seen: Set<String> = [], code = false
        func flush() {
            guard !row.isEmpty else { return }
            var blank: [String] = []
            while let l = lines.last, l.allSatisfy(\.isWhitespace) { blank.append(lines.removeLast()) }
            pieces += [.text(lines.joined(separator: "\n")), .pictures(row)]
            (lines, row, seen) = ([], [], [])
        }
        for raw in body.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = String(raw), here = paths(line, all: all).filter { read[$0] != nil }
            if !code, here.isEmpty, !line.allSatisfy(\.isWhitespace) { flush() }
            // 並べた画像のすぐ後ろの空の行は、すき間があるので要らない
            if lines.isEmpty, !pieces.isEmpty, line.allSatisfy(\.isWhitespace) { continue }
            if line.drop(while: \.isWhitespace).hasPrefix("```") { code.toggle() }
            lines.append(line)
            for t in here {
                guard let r = read[t], seen.insert(r.real).inserted else { continue }
                row.append(Picture(path: full[t] ?? t, name: names[t] ?? t, thumbnail: r.image))
            }
        }
        flush()
        if lines.contains(where: { !$0.allSatisfy(\.isWhitespace) }) { pieces.append(.text(lines.joined(separator: "\n"))) }
        return PicturedText(pieces: pieces, names: names)
    }
}

extension EnvironmentValues {
    /// 1枚だけの画像の、高さの上限。質問の画面は、画面の高さに合わせて広げる
    @Entry var pictureCap: CGFloat = 360
}

/// 続けて書いてあった画像。1枚なら横幅いっぱいに、2枚以上なら、同じ率で縮めて並べる
struct PictureRow: View {
    let pictures: [Picture]
    @Environment(\.pictured) private var pictured
    @Environment(\.pictureCap) private var cap

    var body: some View {
        PictureGrid {
            ForEach(pictures) { p in
                VStack(alignment: .leading, spacing: 4) {
                    sized(p)
                        .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(.quaternary))
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    Text(p.name).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
                .help("\(p.path)\n\(PickText.help)")
                .accessibilityLabel("画像 \(p.name)")
                .modifier(Pickable(path: p.path) { Self.open(p) })
            }
        }
        .background(PictureMark(paths: Set(pictures.map(\.path))))
        .onChange(of: Set(pictures.map(\.path)), initial: true) { _, p in pictured?(p) }
    }

    /// 読めるまでは、ウィンドウを撮ったものに近い形で場所を取っておく
    private func pixels(_ p: Picture) -> CGSize {
        p.pixels ?? p.thumbnail.map { CGSize(width: $0.width, height: $0.height) } ?? CGSize(width: 1600, height: 1000)
    }

    private func sized(_ p: Picture) -> some View {
        FittedPicture(pixels: pixels(p), cap: cap, around: PictureFit.around(pictures.map(pixels))) {
            if let t = p.thumbnail { Image(decorative: t, scale: 2).resizable() } else { Color.clear }
        }
    }

    static func open(_ p: Picture) {
        ViewerLog.write("open", to: "pictures.jsonl", [:])
        // ビューワーは手前のペインの右に開くので、一覧に隠れないように閉じる
        Overlays.yield(link: true)
        Workspace.shared.openLink(p.path, in: (p.path as NSString).deletingLastPathComponent)
    }
}

/// 画像を挟んだ文を、書いてある順に出す
struct PicturedBody: View {
    let text: PicturedText
    let cwd: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(text.pieces.enumerated()), id: \.offset) { _, p in
                switch p {
                case .text(let s):
                    Text(NoticeText.make(s, cwd: cwd, names: text.names)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                case .pictures(let p): PictureRow(pictures: p)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

#if DEBUG
/// 文の中の画像の試し(GARENNE_SELFTEST=pictures)。画像の場所を書いた質問は、先に用意しておく(docs/verify/app.md)
@MainActor
enum PicturesTest {
    static func run() {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] ?? "."
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func check(_ name: String, _ ok: Bool) { if !ok { SelfTest.log("SELFTEST BAD \(name)") } }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible } }
        func shot(_ w: NSWindow?, _ name: String) {
            SelfTest.shoot(w, "\(shots)/\(name).png")
        }
        // 分け方
        let dir = NSTemporaryDirectory() + "garenne-pictures-\(ProcessInfo.processInfo.processIdentifier)"
        for d in ["a", "b"] {
            try? FileManager.default.createDirectory(atPath: "\(dir)/\(d)", withIntermediateDirectories: true)
            let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 8, pixelsHigh: 8, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)
            try? r?.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: "\(dir)/\(d)/x.png"))
        }
        try? Data("絵でない".utf8).write(to: URL(fileURLWithPath: "\(dir)/bad.png"))
        func shape(_ s: String) -> [String] {
            PicturedText.make(s)?.pieces.map { p in switch p { case .text(let t): t; case .pictures(let p): "[" + p.map(\.name).joined(separator: ",") + "]" } } ?? []
        }
        let a = "\(dir)/a/x.png", b = "\(dir)/b/x.png"
        check("split", shape("頭\n- 前:\(a)\n\n- 後:\(b)\n\n終わり") == ["頭\n- 前:\(a)\n\n- 後:\(b)", "[a/x.png,b/x.png]", "終わり"])
        check("code", shape("```\n\(a)\nx\n```\n終わり") == ["```\n\(a)\nx\n```", "[x.png]", "終わり"])
        check("unreadable", shape("\(dir)/bad.png \(dir)/none.png https://example.com/a/x.png a/x.png").isEmpty)
        for (from, to) in [("a/x.png", "a/same/s.png"), ("b/x.png", "b/same/s.png"), ("a/x.png", "案 1.png"), ("a/x.png", ".local/案 2.png"), ("a/x.png", "y.tif")] {
            try? FileManager.default.createDirectory(atPath: ("\(dir)/\(to)" as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            try? FileManager.default.copyItem(atPath: "\(dir)/\(from)", toPath: "\(dir)/\(to)")
        }
        try? FileManager.default.createSymbolicLink(atPath: "\(dir)/link.png", withDestinationPath: a)
        check("parents", shape("\(dir)/a/same/s.png \(dir)/b/same/s.png").last == "[a/same/s.png,b/same/s.png]")
        check("loose", shape("見て:\(dir)/案 1.png と \(dir)/y.tif").last == "[案 1.png,y.tif]")
        check("dot-folder", shape("見て:\(dir)/.local/案 2.png").last == "[案 2.png]")
        check("symlink", shape("\(dir)/link.png").last == "[link.png]")
        let kept = String(NoticeText.make("`cp \(a) \(b)`\n```\ncp \(a) z\n```\n`\(a)`", names: [a: "a/x.png", b: "b/x.png"]).characters)
        check("command", kept == "cp \(a) \(b)\n```\ncp \(a) z\n```\na/x.png")
        check("draft", PicturedText.draft("前:\(a)\n後:\(b)")?.pieces.count == 2)
        let named = NoticeText.make("前:\(a)、後:\(b)。", names: [a: "a/x.png", b: "b/x.png"])
        check("names", String(named.characters) == "前:a/x.png、後:b/x.png。" && named.runs.filter { $0.link != nil }.count == 2)
        // エージェントに渡す形
        func save(_ pages: Int, _ type: String, _ name: String) {
            guard let image = Picture.thumbnail(a), let out = CGImageDestinationCreateWithURL(URL(fileURLWithPath: "\(dir)/\(name)") as CFURL, type as CFString, pages, nil) else { return check("save-\(name)", false) }
            for _ in 0..<pages { CGImageDestinationAddImage(out, image, nil) }
            check("saved-\(name)", CGImageDestinationFinalize(out))
        }
        save(1, "public.tiff", "one.tiff")
        save(1, "public.tiff", "named.png")
        save(3, "public.tiff", "three.tiff")
        save(1, "public.heic", "photo.heic")
        func real(_ n: String) -> String { URL(fileURLWithPath: "\(dir)/\(n)").resolvingSymlinksInPath().path }
        check("as-is", PictureFile.ready("\(dir)/案 1.png") == real("案 1.png"))
        check("link", PictureFile.ready("\(dir)/link.png") == real("a/x.png"))
        for n in ["one.tiff", "named.png", "photo.heic"] {
            let to = PictureFile.ready("\(dir)/\(n)")
            check("png-\(n)", to != nil && to != real(n) && to?.hasSuffix(".png") == true && to.flatMap { Picture.thumbnail($0)?.width } == 8)
        }
        check("pages", PictureFile.ready("\(dir)/three.tiff") == nil)
        check("missing", PictureFile.ready("\(dir)/none.png") == nil)
        try? FileManager.default.removeItem(atPath: dir)

        step(3) { SelfTest.front(); main()?.setFrame(NSRect(x: 80, y: 60, width: 1100, height: 800), display: true); AnswerState.shared.toggle() }
        step(5) { shot(main(), "1-list") }
        step(6) {
            // 質問に書かれた、はじめの画像を押したのと同じこと
            let all = SessionsModel.shared.asks.compactMap(\.background).compactMap(PicturedText.make).flatMap(\.pieces)
            guard let p = all.lazy.compactMap({ p -> Picture? in if case .pictures(let row) = p { row.first } else { nil } }).first else { return check("no-picture", false) }
            PictureRow.open(p)
            step(2) {
                check("viewer", Workspace.shared.panes.contains { if case .viewer(let v) = $0.content { v.file == p.path } else { false } })
                check("error", SessionsModel.shared.error == nil)
                check("viewed", Quote.shared.viewedImage == p.path)
                shot(main(), "2-viewer")
            }
        }
        step(9.5) { SelfTest.log("SELFTEST done") }
    }
}
#endif
