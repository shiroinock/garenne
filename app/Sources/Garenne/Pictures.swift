import AppKit
import SwiftUI

// 文に書かれた画像(手元のファイルの場所)を、その場に縮めて並べる。質問の説明・知らせ・報告・看板で使う。押すと、文字の
// リンクと同じく、横のペインのビューワーで開く。URL の画像は取りに行かない。

/// 読めた画像
struct Picture: Identifiable {
    let path: String
    /// 人に見せる名前(同じ名前のものが並ぶときは、フォルダも付ける)
    let name: String
    let thumbnail: CGImage
    var id: String { path }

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

    private static let kinds: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tiff"]
    /// 1つの文で読む数
    private static let limit = 40

    /// 絶対の場所か `~/` で書かれた画像
    private static func paths(_ line: String) -> [String] {
        NoticeText.found(line).map(\.1).filter {
            ($0.hasPrefix("/") || $0.hasPrefix("~/")) && kinds.contains(($0 as NSString).pathExtension.lowercased())
        }
    }

    /// 画像の場所が書いてあるか(ファイルは見ない)
    static func mayHave(_ body: String) -> Bool { !paths(body).isEmpty }

    /// 読める画像が無ければ nil(ファイルを読むので、主スレッドの外で呼ぶ)
    static func make(_ body: String) -> PicturedText? {
        var read: [String: (path: String, image: CGImage)] = [:]
        for t in paths(body) where read[t] == nil && read.count < limit {
            let path = ((t as NSString).expandingTildeInPath as NSString).resolvingSymlinksInPath
            // 名前付きパイプなどを開いて止まらないように、ふつうのファイルだけを読む
            guard (try? URL(fileURLWithPath: path).resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile ?? false,
                  let image = Picture.thumbnail(path) else { continue }
            read[t] = (path, image)
        }
        guard !read.isEmpty else { return nil }
        let last = Dictionary(grouping: Set(read.values.map(\.path)), by: { ($0 as NSString).lastPathComponent })
        let names = read.mapValues { r in
            let name = (r.path as NSString).lastPathComponent
            return last[name]?.count == 1 ? name : (((r.path as NSString).deletingLastPathComponent as NSString).lastPathComponent as NSString).appendingPathComponent(name)
        }

        // 画像のある行が続くあいだは(空の行を挟んでも)ためて、その後ろに並べる。``` の中では切らない
        var pieces: [Piece] = [], lines: [String] = [], row: [Picture] = [], code = false
        func flush() {
            guard !row.isEmpty else { return }
            var blank: [String] = []
            while let l = lines.last, l.allSatisfy(\.isWhitespace) { blank.append(lines.removeLast()) }
            pieces += [.text(lines.joined(separator: "\n")), .pictures(row)]
            (lines, row) = ([], [])
        }
        for raw in body.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let line = String(raw), here = paths(line).filter { read[$0] != nil }
            if !code, here.isEmpty, !line.allSatisfy(\.isWhitespace) { flush() }
            // 並べた画像のすぐ後ろの空の行は、すき間があるので要らない
            if lines.isEmpty, !pieces.isEmpty, line.allSatisfy(\.isWhitespace) { continue }
            if line.drop(while: \.isWhitespace).hasPrefix("```") { code.toggle() }
            lines.append(line)
            for t in here {
                guard let r = read[t], !row.contains(where: { $0.path == r.path }) else { continue }
                row.append(Picture(path: r.path, name: names[t] ?? t, thumbnail: r.image))
            }
        }
        flush()
        if lines.contains(where: { !$0.allSatisfy(\.isWhitespace) }) { pieces.append(.text(lines.joined(separator: "\n"))) }
        return PicturedText(pieces: pieces, names: names)
    }
}

/// 横に並べた画像。1枚なら大きめに出す
struct PictureRow: View {
    let pictures: [Picture]

    var body: some View {
        LazyVGrid(columns: pictures.count == 1 ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 130), spacing: 8, alignment: .top)],
                  alignment: .leading, spacing: 8) {
            ForEach(pictures) { p in
                Button { Self.open(p) } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Image(decorative: p.thumbnail, scale: 2).resizable().scaledToFit()
                            .frame(maxWidth: .infinity).frame(height: pictures.count == 1 ? 180 : 110)
                            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(.quaternary))
                            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                        Text(p.name).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("\(p.name) をビューワーで開く")
                .accessibilityLabel("画像 \(p.name) をビューワーで開く")
            }
        }
    }

    static func open(_ p: Picture) {
        ViewerLog.write("open", to: "pictures.jsonl", [:])
        // ビューワーは手前のペインの右に開くので、一覧に隠れないように閉じる
        SidebarState.shared.yield()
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
            guard let w else { return check("no-window-\(name)", false) }
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            p.arguments = ["-x", "-o", "-l", "\(w.windowNumber)", "\(shots)/\(name).png"]
            try? p.run()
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
        let named = NoticeText.make("前:\(a)、後:\(b)。", names: [a: "a/x.png", b: "b/x.png"])
        check("names", String(named.characters) == "前:a/x.png、後:b/x.png。" && named.runs.filter { $0.link != nil }.count == 2)
        try? FileManager.default.removeItem(atPath: dir)

        step(3) { NSApp.activate(); main()?.setFrame(NSRect(x: 80, y: 60, width: 1100, height: 800), display: true); SidebarState.shared.open(.waiting) }
        step(5) { shot(main(), "1-list") }
        step(6) {
            // 質問に書かれた、はじめの画像を押したのと同じこと
            let all = SessionsModel.shared.asks.compactMap(\.background).compactMap(PicturedText.make).flatMap(\.pieces)
            guard let p = all.lazy.compactMap({ p -> Picture? in if case .pictures(let row) = p { row.first } else { nil } }).first else { return check("no-picture", false) }
            PictureRow.open(p)
            step(2) {
                check("viewer", Workspace.shared.panes.contains { if case .viewer(let v) = $0.content { v.file == p.path } else { false } })
                check("error", SessionsModel.shared.error == nil)
                shot(main(), "2-viewer")
            }
        }
        step(9.5) { SelfTest.log("SELFTEST done") }
    }
}
#endif
