import AppKit
import SwiftUI
import UniformTypeIdentifiers

// 画像を選んで、引用と同じキー(⌘⇧C)でエージェントの入力欄に入れる。質問の説明・知らせ・看板に並ぶ画像で使う(ビューワーで開いて
// いる画像は、選ばなくても、そのまま入る)。渡すのはファイルの場所で、Claude Code も Codex も、貼られた場所を画像として読む
// (2026-12-30 に、本物の両方で、空白と日本語の入った場所を2枚続けて貼って確かめた)。

/// 画像について見せる言葉
enum PickText {
    static let put = "プロンプトに入れる", open = "ビューワーで開く"
    static let help = "押すと選び、⌘⇧C でプロンプトに入れる。⌘ を押しながら押すと、続けて選べる。ダブルクリックで、ビューワーで開く"
    static func hidden(_ n: Int) -> String { "画面に出ていない画像 \(n) 枚は、入れていない" }
    static let older = "画像より前に選んであった文は、入れていない。文も入れるなら、選び直して ⌘⇧C"
    static func unreadable(_ name: String) -> String { "画像を読めないか、何ページもある(\(name))" }
}

/// 選んでいる画像
@MainActor
final class PicturePick: ObservableObject {
    static let shared = PicturePick()

    /// 選んだ順の、ファイルの場所
    @Published private(set) var items: [String] = []
    /// 画像を選んだときに、もう選んであった文(そのあとに選んだ文だけを、画像と一緒に入れる)
    private(set) var before: Set<String> = []
    /// 並べている画像の印(弱く持つ)
    private let marks = NSHashTable<PictureMark.Mark>.weakObjects()

    func add(_ m: PictureMark.Mark) { marks.add(m) }

    /// 選んだもののうち、いま画面に並んでいるもの。たたんだ・閉じた・別のものに替わったところの画像は、入れない
    var shown: [String] {
        let layer: PictureLayer = AnswerState.shared.isOpen ? .answer : KanbanState.shared.isOpen ? .kanban : .base
        let live = marks.allObjects.filter { m in
            // 閉じたサイドバーは、窓の右の外に置いたままになる。送って見えなくなっただけのものは、並んでいるとみなす
            guard m.face == layer, !m.isHiddenOrHasHiddenAncestor, let w = m.window?.contentView else { return false }
            let r = m.convert(m.bounds, to: nil), all = w.convert(w.bounds, to: nil)
            return r.midX > all.minX && r.midX < all.maxX
        }.reduce(into: Set<String>()) { $0.formUnion($1.paths) }
        return items.filter(live.contains)
    }

    /// 押した。⌘ か ⇧ を押していれば、足すか外す
    func press(_ path: String, adding: Bool = !NSEvent.modifierFlags.isDisjoint(with: [.command, .shift])) {
        // 続けて選ぶあいだに選んだ文は、一緒に入れる
        if !adding || items.isEmpty { mark() }
        if !adding { items = [path] } else if let at = items.firstIndex(of: path) { items.remove(at: at) } else { items.append(path) }
    }

    /// いま選んである文は、もう済んだものとみなす
    func mark() { before = Quote.shared.standing }

    /// 入れ終えたものを外す
    func used(_ path: String) { items.removeAll { $0 == path } }

    func clear() { if !items.isEmpty { items = [] } }
}

/// 画像が並んでいる面。重ねた画面の後ろに隠れたものを見分ける
enum PictureLayer { case base, kanban, answer }

extension EnvironmentValues {
    @Entry var pictureLayer = PictureLayer.base
    /// 並べた画像を知らせる先(送ると片付けられる一覧が、並んでいる画像を覚えておくため)
    @Entry var pictured: ((Set<String>) -> Void)?
}

/// 画像の並びが画面にあることの印(何も描かない)。並びの全体の後ろに1つ置く(送って見えなくなった1枚ずつの view は、片付けられるので)
struct PictureMark: NSViewRepresentable {
    let paths: Set<String>

    @Environment(\.pictureLayer) private var layer

    func makeNSView(context: Context) -> Mark {
        let m = Mark()
        PicturePick.shared.add(m)
        return m
    }

    func updateNSView(_ m: Mark, context: Context) { (m.paths, m.face) = (paths, layer) }

    final class Mark: NSView {
        var paths: Set<String> = []
        var face = PictureLayer.base
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}

/// 選べる画像。`path` が無ければ(まだ読めていないか、動画)、押すと開く
struct Pickable: ViewModifier {
    let path: String?
    let open: () -> Void
    @ObservedObject private var pick = PicturePick.shared

    func body(content: Content) -> some View {
        let item = path, on = path.map(pick.items.contains) ?? false
        // ボタンにする(窓が手前に無くても、1回のクリックで効くように)
        Button {
            if let item, NSApp.currentEvent.map({ $0.type == .leftMouseUp && $0.clickCount == 2 && $0.modifierFlags.isDisjoint(with: [.command, .shift]) }) != true { pick.press(item) } else {
                // 開くために押した分は、選んだことにしない
                pick.clear()
                open()
            }
        } label: {
            content
                .contentShape(Rectangle())
                .overlay { if on { RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(.tint, lineWidth: 3).padding(-3).allowsHitTesting(false) } }
        }
            .buttonStyle(.plain)
            .contextMenu {
                if let item {
                    // 選んでいるものの上で押したら、選んでいる全部
                    Button(PickText.put) { Quote.shared.run(images: on ? pick.shown : [item]) }
                }
                Button(PickText.open, action: open)
            }
            .accessibilityAddTraits(on ? .isSelected : [])
            .accessibilityAction(named: PickText.open, open)
    }
}

/// 画像を、エージェントが読める形のファイルにする
enum PictureFile {
    /// Claude Code と Codex が、そのまま画像として読むもの
    private static let known: Set<String> = ["png", "jpg", "jpeg", "gif", "webp"]

    /// 渡すファイルの場所。そのまま読めない形(HEIC・TIFF など)は PNG にし、名前に制御文字などがあるものは写して、一時の置き場に
    /// 書く。SVG は文字なので、場所のまま渡す。読めなければ nil(主スレッドの外で呼ぶ)
    static func ready(_ path: String) -> String? {
        let from = URL(fileURLWithPath: path).resolvingSymlinksInPath(), kind = from.pathExtension.lowercased()
        guard (try? from.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile ?? false,
              FileManager.default.isReadableFile(atPath: from.path) else { return nil }
        // 名前と中身の種類が違うもの(名前だけ .jpg にした HEIC など)は、変換する
        let real = CGImageSourceCreateWithURL(from as CFURL, nil).flatMap(CGImageSourceGetType).flatMap { UTType($0 as String) }
        let asIs = kind == "svg" || (known.contains(kind) && [.png, .jpeg, .gif, .webP].contains(real))
        if asIs, !TerminalNSView.hasControl(from.path) { return from.path }
        // 何ページもあるものは、見ているページが分からないので渡さない
        if real == .tiff, let src = CGImageSourceCreateWithURL(from as CFURL, nil), CGImageSourceGetCount(src) > 1 { return nil }
        guard let dir = TerminalNSView.dropDir() else { return nil }
        if asIs {
            let to = dir.appendingPathComponent("image.\(kind)")
            return (try? FileManager.default.copyItem(at: from, to: to)) != nil ? to.path : nil
        }
        let to = dir.appendingPathComponent("image.png")
        guard // ビューワーと同じ絵(アイコンなら、いちばん大きいもの)を選ぶ
              let image = ImageFile.load(from.path, wanted: { true })?.shrunk,
              let out = CGImageDestinationCreateWithURL(to as CFURL, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(out, image, nil)
        return CGImageDestinationFinalize(out) ? to.path : nil
    }
}
